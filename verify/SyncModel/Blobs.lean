import SyncModel.Store
import Mathlib.Tactic

/-!
# Files: when may a copy of an original be dropped (F1, F2)

A model of the blob layer of `sync/src/machine.rs` for **one item** (every
rule there is per item id; only queue caps couple items, and they matter for
progress, not safety). Devices `D`, file keys `K`.

Per device: its role, its copy of the original (`Copy`: none, partial,
present under key `k`, intact or damaged), the file key its merged record
names (`view`, `none`: address-only here, or the record has not arrived),
whether it can open the record (`opened`: a locked folder not opened ⇒ the
host's check says `Unknown`), the persisted `SyncState.acked ∋ id`
(`acked`) and `unverified ∋ id` (`unver`), and the web host's
`L.localOnly ∋ id` (`mine`, "a picture added here"). `pend a b`: a verified
`blob_have` from `a` to `b` in flight, sent while `a` was an archive (the
receiver judges the sender's role by its last hello, which precedes the
have on the ordered session). Ghost: `added d` (d made the original here).

AES-GCM is abstract (`Aead`): `opens c k` with the two hypotheses `sound`
(a damaged or other-key copy never opens, H1) and `complete` (an intact copy
opens with its own key). They are structure fields taken as hypotheses,
not axioms.

Events (`Ev`), mapped to the code:
- `add d k`: a picture added here, or an address-only item filled here
  (`addLocalFile`, `fetch_for_peer`, the desktop fill) with file key `k`.
- `learn d k`: a merged record now names key `k` here (delta, re-merge).
- `setOpen d b`: a locked folder opened / closed here.
- `recv a b corrupt`: `b` stored `a`'s copy (`FinishBlob` → `BlobStored`),
  maybe damaged on its way to disk. Verdict `Good`: kept, `blob_have
  {verified}` to every peer, `acked` if it came from an archive
  (`blob_stored`). `Bad`: not kept. `Unknown`: kept, unverified.
- `check d tell`: `VerifyBlob` → `BlobChecked` (an archive offered the id,
  `Recheck`, the desktop's `check_blobs` after a re-key): `Good` tells
  `tell`, `Bad` drops the copy (`DropBlob`, `heal_blob`).
- `deliver a b` / `drop a b`: the have arrives (`acked` on `b`) / is lost
  with the session (link down, crash).
- `forget d`: `acked` loses the id (item dead here: `recompute_local_only`;
  or the last `SaveState` was older when the device crashed).
- `evict d`: the machine's contract: a `cache` drops its copy when
  `may_evict` (`acked`).
- web host: `unmark d` (`mayEvict` → `removeLocal`), `delMark d`
  (`deleteItems` → `removeLocal`), `evictWeb d` (housekeeping LRU: any
  original not in `L.localOnly`, `web/js/1a-store.js` `evict`).
- environment: `rot d` (damage at rest), `switch d r` (role change),
  `lose d` (device lost, or cut from the library), `lie a b` (a member
  sends a verified have it should not).

Crashes need no event of their own: copies are durable once stored
(`FinishBlob` fsyncs before `BlobStored`), what is in flight is `drop`, the
unsaved part of `SyncState` is `forget` (for `acked`) or irrelevant
(`unverified` only decides what `Recheck` looks at).
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Blobs

inductive Role | cache | archive
  deriving DecidableEq, Repr

inductive Copy (K : Type) where
  | none
  | part
  | full (k : K) (intact : Bool)
  deriving DecidableEq, Repr

def Copy.isFull {K : Type} : Copy K → Bool
  | .full _ _ => true
  | _ => false

def Copy.damage {K : Type} : Copy K → Copy K
  | .full k _ => .full k false
  | c => c

/-- AES-GCM over a whole file, abstractly (H1). -/
structure Aead (K : Type) where
  opens : Copy K → K → Bool
  /-- A damaged copy, or one sealed under another key, never opens. -/
  sound : ∀ c k, opens c k = true → c = .full k true
  /-- An intact copy opens under its own key. -/
  complete : ∀ k, opens (.full k true) k = true

inductive Verdict | good | bad | unknown
  deriving DecidableEq

structure St (D K : Type) where
  role : D → Role
  copy : D → Copy K
  view : D → Option K
  opened : D → Bool
  acked : D → Bool
  unver : D → Bool
  pend : D → D → Bool
  added : D → Bool
  mine : D → Bool

inductive Ev (D K : Type) where
  | add (d : D) (k : K)
  | learn (d : D) (k : K)
  | setOpen (d : D) (b : Bool)
  | recv (a b : D) (corrupt : Bool)
  | check (d : D) (tell : D → Bool)
  | deliver (a b : D)
  | drop (a b : D)
  | forget (d : D)
  | evict (d : D)
  | unmark (d : D)
  | delMark (d : D)
  | evictWeb (d : D)
  | rot (d : D)
  | switch (d : D) (r : Role)
  | lose (d : D)
  | lie (a b : D)

variable {D K : Type} [DecidableEq D] [DecidableEq K]

def upd {α : Type} (f : D → α) (d : D) (v : α) : D → α := fun x => if x = d then v else f x

@[simp] theorem upd_same {α : Type} (f : D → α) (d : D) (v : α) : upd f d v d = v := by simp [upd]
@[simp] theorem upd_other {α : Type} (f : D → α) {d x : D} (v : α) (h : x ≠ d) : upd f d v x = f x := by
  simp [upd, h]

/-- The host's check (`verify` in `src/sync.rs`, `Verdict`). -/
def verdict (A : Aead K) (s : St D K) (d : D) (c : Copy K) : Verdict :=
  match s.view d with
  | none => .unknown
  | some k => if s.opened d then (if A.opens c k then .good else .bad) else .unknown

/-- Verified haves `a` sends now (to `tell`), counted only if `a` is an archive. -/
def haves (s : St D K) (a : D) (tell : D → Bool) : D → D → Bool :=
  fun x y => s.pend x y || (decide (x = a) && s.role a == .archive && tell y && !decide (y = a))

/-- When an event can happen. -/
def ok (s : St D K) : Ev D K → Bool
  | .add d _ => !(s.copy d).isFull
  | .recv a b _ => !decide (a = b) && (s.copy a).isFull && !(s.copy b).isFull
  | .check d _ => (s.copy d).isFull
  | .deliver a b => s.pend a b
  | .evict d => s.role d == .cache && s.acked d && (s.copy d).isFull
  | .unmark d => s.acked d
  | .evictWeb d => !s.mine d && (s.copy d).isFull
  | _ => true

def step (A : Aead K) (s : St D K) : Ev D K → St D K
  | .add d k =>
    { s with
      copy := upd s.copy d (.full k true)
      view := upd s.view d (some k)
      added := upd s.added d true
      mine := upd s.mine d true }
  | .learn d k => { s with view := upd s.view d (some k) }
  | .setOpen d b => { s with opened := upd s.opened d b }
  | .recv a b corrupt =>
      let c := if corrupt then (s.copy a).damage else s.copy a
      match verdict A s b c with
      | .good =>
        { s with
          copy := upd s.copy b c
          unver := upd s.unver b false
          acked := upd s.acked b (s.acked b || s.role a == .archive)
          pend := haves s b (fun _ => true) }
      | .bad => { s with copy := upd s.copy b .none }
      | .unknown =>
        { s with
          copy := upd s.copy b c
          unver := upd s.unver b true }
  | .check d tell =>
      match verdict A s d (s.copy d) with
      | .good =>
        { s with
          unver := upd s.unver d false
          pend := haves s d tell }
      | .bad =>
        { s with
          copy := upd s.copy d .none
          unver := upd s.unver d false }
      | .unknown => { s with unver := upd s.unver d true }
  | .deliver a b =>
    { s with
      pend := fun x y => if x = a ∧ y = b then false else s.pend x y
      acked := upd s.acked b true }
  | .drop a b => { s with pend := fun x y => if x = a ∧ y = b then false else s.pend x y }
  | .forget d => { s with acked := upd s.acked d false }
  | .evict d => { s with copy := upd s.copy d .none }
  | .unmark d => { s with mine := upd s.mine d false }
  | .delMark d => { s with mine := upd s.mine d false }
  | .evictWeb d => { s with copy := upd s.copy d .none }
  | .rot d => { s with copy := upd s.copy d (s.copy d).damage }
  | .switch d r => { s with role := upd s.role d r }
  | .lose d => { s with copy := upd s.copy d .none }
  | .lie a b => { s with pend := fun x y => if x = a ∧ y = b then true else s.pend x y }

/-- No copies, no acknowledgements; roles and opened folders as given. -/
def start (role : D → Role) (opened : D → Bool) : St D K :=
  ⟨role, fun _ => .none, fun _ => none, opened, fun _ => false, fun _ => false,
   fun _ _ => false, fun _ => false, fun _ => false⟩

/-- Executions from `s0` whose events all satisfy `P`. -/
inductive Reach (A : Aead K) (P : Ev D K → Prop) (s0 : St D K) : St D K → Prop
  | init : Reach A P s0 s0
  | step {s : St D K} {e : Ev D K} : Reach A P s0 s → ok s e = true → P e → Reach A P s0 (step A s e)

/-- What F1 assumes: one file key `k0` (no concurrent fill with another key),
no damage at rest, no role change, no device lost, no lying member; the
machine's eviction contract (`evict`), not the web housekeeping. -/
def Benign (k0 : K) : Ev D K → Prop
  | .add _ k => k = k0
  | .learn _ k => k = k0
  | .evictWeb _ => False
  | .rot _ => False
  | .switch _ _ => False
  | .lose _ => False
  | .lie _ _ => False
  | _ => True

/-- An archive other than `d` holds an intact copy. -/
def Safe (s : St D K) (k0 : K) (d : D) : Prop :=
  ∃ a, a ≠ d ∧ s.role a = .archive ∧ s.copy a = .full k0 true

/-- The F1 invariant. -/
structure Inv (s : St D K) (k0 : K) : Prop where
  keys : ∀ d k, s.view d = some k → k = k0
  copies : ∀ d k i, s.copy d = .full k i → k = k0
  pend : ∀ a b, s.pend a b = true → a ≠ b ∧ s.role a = .archive ∧ s.copy a = .full k0 true
  acked : ∀ b, s.acked b = true → Safe s k0 b
  added : ∀ d, s.added d = true → s.copy d = .full k0 true ∨ Safe s k0 d

theorem inv_init (role : D → Role) (opened : D → Bool) (k0 : K) :
    Inv (start role opened : St D K) k0 where
  keys := by simp [start]
  copies := by simp [start]
  pend := by simp [start]
  acked := by simp [start]
  added := by simp [start]

/-- The check of an intact copy under the one key never says `Bad`. -/
theorem verdict_intact_ne_bad (A : Aead K) {s : St D K} {k0 : K} (hk : ∀ d k, s.view d = some k → k = k0)
    (d : D) : verdict A s d (.full k0 true) ≠ .bad := by
  unfold verdict
  cases hv : s.view d with
  | none => simp
  | some k =>
    obtain rfl := hk d k hv
    simp only
    split <;> simp [A.complete]

/-- A copy that checks `Good` at `d` is intact under the key `d` sees. -/
theorem verdict_good (A : Aead K) {s : St D K} {d : D} {c : Copy K} (h : verdict A s d c = .good) :
    ∃ k, s.view d = some k ∧ c = .full k true := by
  unfold verdict at h
  cases hv : s.view d with
  | none => simp [hv] at h
  | some k =>
    simp only [hv] at h
    refine ⟨k, rfl, ?_⟩
    split at h
    · split at h
      · exact A.sound c k (by assumption)
      · simp at h
    · simp at h

/-- Under benign events an archive's intact copy stays (and it stays an archive). -/
theorem arch_keep (A : Aead K) {s : St D K} {k0 : K} {e : Ev D K} (hs : Inv s k0)
    (hok : ok s e = true) (hb : Benign k0 e) {a : D} (hr : s.role a = .archive)
    (hc : s.copy a = .full k0 true) :
    (step A s e).role a = .archive ∧ (step A s e).copy a = .full k0 true := by
  cases e with
  | add d k =>
    refine ⟨hr, ?_⟩
    simp only [ok, Bool.not_eq_true'] at hok
    by_cases h : a = d
    · subst h; simp [hc, Copy.isFull] at hok
    · simp [step, h, hc]
  | recv x y corrupt =>
    simp only [ok, Bool.and_eq_true, Bool.not_eq_true', decide_eq_false_iff_not] at hok
    have hya : y ≠ a := by rintro rfl; simp [hc, Copy.isFull] at hok
    simp only [step]
    split <;> simp [hr, upd_other _ _ (Ne.symm hya), hc]
  | check d tell =>
    simp only [step]
    have := verdict_intact_ne_bad A hs.keys a
    split
    · simp [hr, hc]
    · rename_i hv
      by_cases h : a = d
      · subst h; rw [hc] at hv; exact absurd hv this
      · simp [hr, hc, h]
    · simp [hr, hc]
  | evict d =>
    simp only [ok, Bool.and_eq_true, beq_iff_eq] at hok
    have : a ≠ d := by rintro rfl; rw [hr] at hok; exact absurd hok.1.1 (by decide)
    simp [step, this, hr, hc]
  | evictWeb d => exact hb.elim
  | rot d => exact hb.elim
  | switch d r => exact hb.elim
  | lose d => exact hb.elim
  | lie x y => exact hb.elim
  | learn d k => exact ⟨hr, hc⟩
  | setOpen d b => exact ⟨hr, hc⟩
  | deliver x y => exact ⟨hr, hc⟩
  | drop x y => exact ⟨hr, hc⟩
  | forget d => exact ⟨hr, hc⟩
  | unmark d => exact ⟨hr, hc⟩
  | delMark d => exact ⟨hr, hc⟩

theorem safe_keep (A : Aead K) {s : St D K} {k0 : K} {e : Ev D K} (hs : Inv s k0)
    (hok : ok s e = true) (hb : Benign k0 e) {d : D} (h : Safe s k0 d) : Safe (step A s e) k0 d := by
  obtain ⟨a, had, hr, hc⟩ := h
  exact ⟨a, had, arch_keep A hs hok hb hr hc⟩

/-- The new haves keep `pend` sound when the sender holds an intact copy. -/
theorem haves_ok {s : St D K} {k0 : K} {a : D} {tell : D → Bool}
    (hp : ∀ x y, s.pend x y = true → x ≠ y ∧ s.role x = .archive ∧ s.copy x = .full k0 true)
    (hc : s.copy a = .full k0 true) (x y : D) (h : haves s a tell x y = true) :
    x ≠ y ∧ s.role x = .archive ∧ s.copy x = .full k0 true := by
  simp only [haves, Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq,
    Bool.not_eq_true', decide_eq_false_iff_not] at h
  rcases h with h | ⟨⟨⟨rfl, hr⟩, _⟩, hy⟩
  · exact hp x y h
  · exact ⟨Ne.symm hy, hr, hc⟩

theorem damage_ne_intact {c : Copy K} (k : K) : c.damage ≠ .full k true := by
  cases c <;> simp [Copy.damage]

/-- What arrived (`a`'s copy, maybe damaged on the way) has `a`'s key. -/
theorem src_of_arrived {s : St D K} {a : D} {corrupt : Bool} {k : K} {i : Bool}
    (h : (if corrupt then (s.copy a).damage else s.copy a) = .full k i) :
    ∃ i', s.copy a = .full k i' := by
  cases corrupt
  · exact ⟨i, by simpa using h⟩
  · simp only [if_true] at h
    cases hc : s.copy a with
    | none => simp [hc, Copy.damage] at h
    | part => simp [hc, Copy.damage] at h
    | full k' i' => simp [hc, Copy.damage] at h; exact ⟨i', by rw [h.1]⟩

/-- What a `recv` changes. -/
theorem recv_frame (A : Aead K) (s : St D K) (a b : D) (corrupt : Bool) :
    (step A s (.recv a b corrupt)).role = s.role ∧ (step A s (.recv a b corrupt)).view = s.view ∧
    (step A s (.recv a b corrupt)).added = s.added ∧
    (∀ x, x ≠ b → (step A s (.recv a b corrupt)).copy x = s.copy x) ∧
    ((step A s (.recv a b corrupt)).copy b = (if corrupt then (s.copy a).damage else s.copy a) ∨
      (step A s (.recv a b corrupt)).copy b = .none) ∧
    (((step A s (.recv a b corrupt)).pend = s.pend ∧ (step A s (.recv a b corrupt)).acked = s.acked) ∨
     (verdict A s b (if corrupt then (s.copy a).damage else s.copy a) = .good ∧
      (step A s (.recv a b corrupt)).copy b = (if corrupt then (s.copy a).damage else s.copy a) ∧
      (step A s (.recv a b corrupt)).pend = haves s b (fun _ => true) ∧
      (step A s (.recv a b corrupt)).acked = upd s.acked b (s.acked b || s.role a == .archive))) := by
  simp only [step]
  split
  · rename_i hv
    exact ⟨rfl, rfl, rfl, fun x hx => upd_other _ _ hx, Or.inl (upd_same _ _ _),
      Or.inr ⟨hv, upd_same _ _ _, rfl, rfl⟩⟩
  · exact ⟨rfl, rfl, rfl, fun x hx => upd_other _ _ hx, Or.inr (upd_same _ _ _), Or.inl ⟨rfl, rfl⟩⟩
  · exact ⟨rfl, rfl, rfl, fun x hx => upd_other _ _ hx, Or.inl (upd_same _ _ _), Or.inl ⟨rfl, rfl⟩⟩

theorem inv_step (A : Aead K) {s : St D K} {k0 : K} {e : Ev D K} (hs : Inv s k0)
    (hok : ok s e = true) (hb : Benign k0 e) : Inv (step A s e) k0 := by
  have hsafe : ∀ d, Safe s k0 d → Safe (step A s e) k0 d := fun d h => safe_keep A hs hok hb h
  have hkeepA : ∀ a, s.role a = .archive → s.copy a = .full k0 true →
      (step A s e).role a = .archive ∧ (step A s e).copy a = .full k0 true :=
    fun a hr hc => arch_keep A hs hok hb hr hc
  cases e with
  | add d k =>
    obtain rfl : k = k0 := hb
    constructor
    · intro x k' h; by_cases hx : x = d
      · subst hx; simp [step] at h; exact h.symm
      · simp [step, hx] at h; exact hs.keys x k' h
    · intro x k' i h; by_cases hx : x = d
      · subst hx; simp [step] at h; exact h.1.symm
      · simp [step, hx] at h; exact hs.copies x k' i h
    · intro x y h
      have := hs.pend x y h
      exact ⟨this.1, (hkeepA x this.2.1 this.2.2).1, (hkeepA x this.2.1 this.2.2).2⟩
    · intro b h; exact hsafe b (hs.acked b h)
    · intro x h; by_cases hx : x = d
      · subst hx; left; simp [step]
      · simp only [step, upd_other _ _ hx] at h ⊢
        rcases hs.added x h with h1 | h1
        · left; simp [upd_other _ _ hx, h1]
        · right; exact hsafe x h1
  | learn d k =>
    obtain rfl : k = k0 := hb
    refine ⟨?_, hs.copies, hs.pend, hs.acked, hs.added⟩
    intro x k' h; by_cases hx : x = d
    · subst hx; simp [step] at h; exact h.symm
    · simp [step, hx] at h; exact hs.keys x k' h
  | setOpen d b => exact ⟨hs.keys, hs.copies, hs.pend, hs.acked, hs.added⟩
  | recv a b corrupt =>
    simp only [ok, Bool.and_eq_true, Bool.not_eq_true', decide_eq_false_iff_not] at hok
    obtain ⟨⟨hab, hfa⟩, hfb⟩ := hok
    have hbnot : ∀ k i, s.copy b ≠ .full k i := by
      intro k i h; simp [h, Copy.isFull] at hfb
    obtain ⟨hR, hV, hA, hO, hB, hP⟩ := recv_frame A s a b corrupt
    set s' := step A s (.recv a b corrupt)
    set c := if corrupt then (s.copy a).damage else s.copy a with hcdef
    have hck : ∀ k i, c = .full k i → k = k0 := by
      intro k i h
      obtain ⟨i', h'⟩ := src_of_arrived h
      exact hs.copies a k i' h'
    have tr : ∀ x k i, s.copy x = .full k i → s'.copy x = .full k i := by
      intro x k i h; rw [hO x (by rintro rfl; exact hbnot _ _ h)]; exact h
    have hsafe' : ∀ d, Safe s k0 d → Safe s' k0 d := by
      rintro d ⟨a', h1, h2, h3⟩; exact ⟨a', h1, by rw [hR]; exact h2, tr _ _ _ h3⟩
    have hpend0 : ∀ x y, s.pend x y = true → x ≠ y ∧ s'.role x = .archive ∧ s'.copy x = .full k0 true := by
      intro x y h; obtain ⟨h1, h2, h3⟩ := hs.pend x y h; exact ⟨h1, by rw [hR]; exact h2, tr _ _ _ h3⟩
    refine ⟨by rw [hV]; exact hs.keys, ?_, ?_, ?_, ?_⟩
    · intro x k i h; by_cases hx : x = b
      · subst hx; rcases hB with h' | h' <;> rw [h'] at h
        · exact hck k i h
        · simp at h
      · rw [hO x hx] at h; exact hs.copies x k i h
    · intro x y h
      rcases hP with ⟨hp, _⟩ | ⟨hv, hcb, hp, _⟩
      · rw [hp] at h; exact hpend0 x y h
      · rw [hp] at h
        simp only [haves, Bool.or_eq_true, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq,
          Bool.not_eq_true', decide_eq_false_iff_not] at h
        rcases h with h | ⟨⟨⟨rfl, hr⟩, _⟩, hy⟩
        · exact hpend0 x y h
        · obtain ⟨k, hvk, hc⟩ := verdict_good A hv
          obtain rfl := hs.keys x k hvk
          exact ⟨Ne.symm hy, by rw [hR]; exact hr, by rw [hcb]; exact hc⟩
    · intro x h
      rcases hP with ⟨_, hk⟩ | ⟨hv, _, _, hk⟩
      · rw [hk] at h; exact hsafe' x (hs.acked x h)
      · rw [hk] at h
        by_cases hx : x = b
        · subst hx
          simp only [upd_same, Bool.or_eq_true, beq_iff_eq] at h
          rcases h with h | h
          · exact hsafe' x (hs.acked x h)
          · obtain ⟨k, hvk, hc⟩ := verdict_good A hv
            obtain rfl := hs.keys x k hvk
            have hca : s.copy a = .full k true := by
              cases corrupt
              · simpa [hcdef] using hc
              · exact absurd hc (damage_ne_intact _)
            exact ⟨a, hab, by rw [hR]; exact h, tr _ _ _ hca⟩
        · simp only [upd_other _ _ hx] at h; exact hsafe' x (hs.acked x h)
    · intro x h; rw [hA] at h
      rcases hs.added x h with h1 | h1
      · left; exact tr _ _ _ h1
      · right; exact hsafe' x h1
  | check d tell =>
    have hnb := verdict_intact_ne_bad A hs.keys
    simp only [step]
    split
    · rename_i hv
      obtain ⟨k, hvk, hc⟩ := verdict_good A hv
      obtain rfl : k = k0 := hs.keys d k hvk
      exact ⟨hs.keys, hs.copies, haves_ok hs.pend hc, hs.acked, hs.added⟩
    · rename_i hv
      -- `d`'s copy is not intact: dropping it touches no archive copy relied on
      have hd : ∀ k i, s.copy d = .full k i → i = false := by
        intro k i h
        cases i
        · rfl
        · obtain rfl := hs.copies d k true h; rw [h] at hv; exact absurd hv (hnb d)
      have hne : ∀ x, s.copy x = .full k0 true → x ≠ d := by
        rintro x h rfl; exact absurd (hd _ _ h) (by decide)
      refine ⟨hs.keys, ?_, ?_, ?_, ?_⟩
      · intro x k i h; by_cases hx : x = d
        · subst hx; simp at h
        · simp [hx] at h; exact hs.copies x k i h
      · intro x y h; obtain ⟨h1, h2, h3⟩ := hs.pend x y h
        exact ⟨h1, h2, by simp [upd_other _ _ (hne x h3), h3]⟩
      · intro x h; obtain ⟨a', h1, h2, h3⟩ := hs.acked x h
        exact ⟨a', h1, h2, by simp [upd_other _ _ (hne a' h3), h3]⟩
      · intro x h
        rcases hs.added x h with h1 | ⟨a', h1, h2, h3⟩
        · left; simp [upd_other _ _ (hne x h1), h1]
        · right; exact ⟨a', h1, h2, by simp [upd_other _ _ (hne a' h3), h3]⟩
    · exact ⟨hs.keys, hs.copies, hs.pend, hs.acked, hs.added⟩
  | deliver a b =>
    simp only [ok] at hok
    obtain ⟨h1, h2, h3⟩ := hs.pend a b hok
    refine ⟨hs.keys, hs.copies, ?_, ?_, hs.added⟩
    · intro x y h; simp only [step] at h; split at h
      · simp at h
      · exact hs.pend x y h
    · intro x h; by_cases hx : x = b
      · subst hx; exact ⟨a, h1, h2, h3⟩
      · simp only [step, upd_other _ _ hx] at h; exact hs.acked x h
  | drop a b =>
    refine ⟨hs.keys, hs.copies, ?_, hs.acked, hs.added⟩
    intro x y h; simp only [step] at h; split at h
    · simp at h
    · exact hs.pend x y h
  | forget d =>
    refine ⟨hs.keys, hs.copies, hs.pend, ?_, hs.added⟩
    intro x h; by_cases hx : x = d
    · subst hx; simp [step] at h
    · simp only [step, upd_other _ _ hx] at h; exact hs.acked x h
  | evict d =>
    simp only [ok, Bool.and_eq_true, beq_iff_eq] at hok
    obtain ⟨⟨hcache, hack⟩, _⟩ := hok
    obtain ⟨a, had, har, hac⟩ := hs.acked d hack
    have hne : ∀ x, s.role x = .archive → x ≠ d := by
      rintro x h rfl; rw [hcache] at h; exact absurd h (by decide)
    refine ⟨hs.keys, ?_, ?_, ?_, ?_⟩
    · intro x k i h; by_cases hx : x = d
      · subst hx; simp [step] at h
      · simp [step, hx] at h; exact hs.copies x k i h
    · intro x y h; obtain ⟨h1, h2, h3⟩ := hs.pend x y h
      exact ⟨h1, h2, by simp [step, hne x h2, h3]⟩
    · intro x h; obtain ⟨a', h1, h2, h3⟩ := hs.acked x h
      exact ⟨a', h1, h2, by simp [step, hne a' h2, h3]⟩
    · intro x h
      by_cases hx : x = d
      · subst hx; right; exact ⟨a, had, har, by simp [step, had, hac]⟩
      · rcases hs.added x h with h1 | ⟨a', h1, h2, h3⟩
        · left; simp [step, hx, h1]
        · right; exact ⟨a', h1, h2, by simp [step, hne a' h2, h3]⟩
  | unmark d => exact ⟨hs.keys, hs.copies, hs.pend, hs.acked, hs.added⟩
  | delMark d => exact ⟨hs.keys, hs.copies, hs.pend, hs.acked, hs.added⟩
  | evictWeb d => exact hb.elim
  | rot d => exact hb.elim
  | switch d r => exact hb.elim
  | lose d => exact hb.elim
  | lie a b => exact hb.elim

theorem Reach.inv (A : Aead K) {k0 : K} {role : D → Role} {opened : D → Bool} {s : St D K}
    (h : Reach A (Benign k0) (start role opened) s) : Inv s k0 := by
  induction h with
  | init => exact inv_init role opened k0
  | step _ hok hb ih => exact inv_step A ih hok hb

/-- **F1, the eviction rule.** In any execution without damage at rest,
role changes, lost devices, lying members or a second file key, whenever a
cache may evict its copy (`evict` is enabled: `may_evict`), another device,
an archive, holds an intact copy (one that opens with the item's key; its
acknowledgement, or the arrival from it, opened it). -/
theorem f1_evict_safe (A : Aead K) {k0 : K} {role : D → Role} {opened : D → Bool} {s : St D K}
    (h : Reach A (Benign k0) (start role opened) s) {d : D} (hok : ok s (.evict d) = true) :
    ∃ a, a ≠ d ∧ s.role a = .archive ∧ A.opens (s.copy a) k0 = true := by
  simp only [ok, Bool.and_eq_true] at hok
  obtain ⟨a, h1, h2, h3⟩ := (h.inv A).acked d hok.1.2
  exact ⟨a, h1, h2, by rw [h3]; exact A.complete k0⟩

/-- **F1, no loss.** In those executions, once an original was added, some
device always holds an intact copy. -/
theorem f1_no_loss (A : Aead K) {k0 : K} {role : D → Role} {opened : D → Bool} {s : St D K}
    (h : Reach A (Benign k0) (start role opened) s) {d : D} (hd : s.added d = true) :
    ∃ a, A.opens (s.copy a) k0 = true := by
  rcases (h.inv A).added d hd with h1 | ⟨a, _, _, h3⟩
  · exact ⟨d, by rw [h1]; exact A.complete k0⟩
  · exact ⟨a, by rw [h3]; exact A.complete k0⟩

/-- **F2, originals.** On a cache whose local-only set has no entry for this
item because of its original (`recompute_local_only`: it holds no original
here unless `acked`), an original added here is held intact by an archive:
losing this device loses it nowhere. -/
theorem f2_originals (A : Aead K) {k0 : K} {role : D → Role} {opened : D → Bool} {s : St D K}
    (h : Reach A (Benign k0) (start role opened) s) {d : D} (hcache : s.role d = .cache)
    (hadd : s.added d = true) (hlo : (s.copy d).isFull = true → s.acked d = true) :
    ∃ a, a ≠ d ∧ s.role a = .archive ∧ A.opens (s.copy a) k0 = true := by
  have hs := h.inv A
  have : Safe s k0 d := by
    rcases hs.added d hadd with h1 | h1
    · exact hs.acked d (hlo (by rw [h1]; rfl))
    · exact h1
  obtain ⟨a, h1, h2, h3⟩ := this
  exact ⟨a, h1, h2, by rw [h3]; exact A.complete k0⟩

end SyncModel.Blobs
