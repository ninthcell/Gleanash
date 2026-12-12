import SyncModel.Blobs

/-!
# Files: concurrent fills (F6) and acknowledgements bound to a file key

`BlobsCex.cex_other_key` shows that with the code's acknowledgement (a
`blob_have` names the item, not the file key; `acked` is a set of ids) two
fills of one address-only item with different keys can lose the original.
This file models the corrected rule and proves F1 and F6 for it, with any
number of concurrent fills:

- a verified `blob_have` carries the file key the archive opened its copy
  with; the receiver keeps that key (`ack d = some k`);
- a cache may evict only while its record names that same key
  (`ack d = view d`);
- the "arrived from an archive and opened here" shortcut of `blob_stored`
  is not used (the archive's own key may differ, or be unknown to it).

Keys are ordered by the stamp of the fill that made them: the merged record
names the fill with the largest stamp (`Merge.shown_is_latest`, taken as
given here), so a device's `view` only moves up, to a key some device
filled (`learn`). `filled k`: some device filled the item with `k`
(`fetch_for_peer`, the desktop fill; keys are fresh).

Results:
- `kinv_reach`: the invariant `KInv` of every execution without damage at
  rest, role change, lost device or lying member.
- `keyed_evict_safe`: when a cache may evict, another device, an archive,
  holds a copy that opens with the key the cache's record names, or that key
  has already lost the merge.
- `keyed_no_loss`: the copy of the winning fill (the largest key filled so
  far) is always somewhere.
- `f6_quiescent`: once every record names the same key `w`, every fill is
  merged, folders are open and every held copy has been checked (no `Bad`
  pending: `check_blobs` after the re-key), every device holding the blob
  holds a copy that opens with `w`, and some device holds one.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Blobs.Keyed

open SyncModel.Blobs

structure KSt (D K : Type) where
  role : D → Role
  copy : D → Copy K
  view : D → Option K
  opened : D → Bool
  ack : D → Option K
  pend : D → D → Option K
  filled : K → Prop

inductive KEv (D K : Type) where
  | fill (d : D) (k : K)
  | learn (d : D) (k : K)
  | setOpen (d : D) (b : Bool)
  | recv (a b : D) (corrupt : Bool)
  | check (d : D) (tell : D → Bool)
  | deliver (a b : D)
  | drop (a b : D)
  | forget (d : D)
  | evict (d : D)

variable {D K : Type} [DecidableEq D] [LinearOrder K]

def kverdict (A : Aead K) (s : KSt D K) (d : D) (c : Copy K) : Verdict :=
  match s.view d with
  | none => .unknown
  | some k => if s.opened d then (if A.opens c k then .good else .bad) else .unknown

/-- Haves `a` sends now, each naming the key `k` it opened its copy with. -/
def khaves (s : KSt D K) (a : D) (k : K) (tell : D → Bool) : D → D → Option K :=
  fun x y => if x = a ∧ s.role a = .archive ∧ tell y = true ∧ y ≠ a then some k else s.pend x y

def KOk (s : KSt D K) : KEv D K → Prop
  | .fill d k => s.view d = none ∧ (s.copy d).isFull = false ∧ ¬ s.filled k
  | .learn d k => s.filled k ∧ ∀ k', s.view d = some k' → k' ≤ k
  | .recv a b _ => a ≠ b ∧ (s.copy a).isFull = true ∧ (s.copy b).isFull = false
  | .check d _ => (s.copy d).isFull = true
  | .deliver a b => (s.pend a b).isSome
  | .evict d => s.role d = .cache ∧ s.ack d = s.view d ∧ (s.view d).isSome ∧ (s.copy d).isFull = true
  | _ => True

def kstep (A : Aead K) (s : KSt D K) : KEv D K → KSt D K
  | .fill d k =>
    { s with
      copy := upd s.copy d (.full k true)
      view := upd s.view d (some k)
      filled := fun k' => s.filled k' ∨ k' = k }
  | .learn d k => { s with view := upd s.view d (some k) }
  | .setOpen d b => { s with opened := upd s.opened d b }
  | .recv a b corrupt =>
      let c := if corrupt then (s.copy a).damage else s.copy a
      match kverdict A s b c, s.view b with
      | .good, some k => { s with copy := upd s.copy b c, pend := khaves s b k (fun _ => true) }
      | .bad, _ => { s with copy := upd s.copy b .none }
      | _, _ => { s with copy := upd s.copy b c }
  | .check d tell =>
      match kverdict A s d (s.copy d), s.view d with
      | .good, some k => { s with pend := khaves s d k tell }
      | .bad, _ => { s with copy := upd s.copy d .none }
      | _, _ => s
  | .deliver a b =>
    { s with
      pend := fun x y => if x = a ∧ y = b then none else s.pend x y
      ack := upd s.ack b (s.pend a b) }
  | .drop a b => { s with pend := fun x y => if x = a ∧ y = b then none else s.pend x y }
  | .forget d => { s with ack := upd s.ack d none }
  | .evict d => { s with copy := upd s.copy d .none }

def kstart (role : D → Role) (opened : D → Bool) : KSt D K :=
  ⟨role, fun _ => .none, fun _ => none, opened, fun _ => none, fun _ _ => none, fun _ => False⟩

inductive KReach (A : Aead K) (s0 : KSt D K) : KSt D K → Prop
  | init : KReach A s0 s0
  | step {s : KSt D K} {e : KEv D K} : KReach A s0 s → KOk s e → KReach A s0 (kstep A s e)

/-- `k` lost the merge already: a fill with a larger key exists. -/
def Super (s : KSt D K) (k : K) : Prop := ∃ k', s.filled k' ∧ k < k'

/-- `a` holds an intact copy under `k` and its record names `k`. -/
def Holds (s : KSt D K) (a : D) (k : K) : Prop := s.copy a = .full k true ∧ s.view a = some k

structure KInv (s : KSt D K) : Prop where
  views : ∀ d k, s.view d = some k → s.filled k
  copies : ∀ d k i, s.copy d = .full k i → s.filled k
  pend : ∀ a b k, s.pend a b = some k → a ≠ b ∧ s.role a = .archive ∧ (Holds s a k ∨ Super s k)
  ack : ∀ b k, s.ack b = some k → (∃ a, a ≠ b ∧ s.role a = .archive ∧ Holds s a k) ∨ Super s k
  top : ∀ k, s.filled k → ¬ Super s k → ∃ a, Holds s a k

theorem kinv_start (role : D → Role) (opened : D → Bool) : KInv (kstart role opened : KSt D K) where
  views := by simp [kstart]
  copies := by simp [kstart]
  pend := by simp [kstart]
  ack := by simp [kstart]
  top := by simp [kstart]

theorem kgood (A : Aead K) {s : KSt D K} {d : D} {c : Copy K} {k : K}
    (h : kverdict A s d c = .good) (hv : s.view d = some k) : c = .full k true := by
  unfold kverdict at h; rw [hv] at h
  simp only at h
  split at h
  · split at h
    · exact A.sound c k (by assumption)
    · simp at h
  · simp at h

theorem kholds_good (A : Aead K) {s : KSt D K} {a : D} {k : K} (h : Holds s a k) :
    kverdict A s a (s.copy a) ≠ .bad := by
  unfold kverdict; rw [h.2, h.1]; simp only; split <;> simp [A.complete]

/-- A frame: what does not touch device `x`'s copy, view or role keeps `Holds`. -/
theorem holds_of {s s' : KSt D K} {a : D} {k : K} (hc : s'.copy a = s.copy a)
    (hv : s'.view a = s.view a) (h : Holds s a k) : Holds s' a k := ⟨hc ▸ h.1, hv ▸ h.2⟩

theorem kinv_step (A : Aead K) {s : KSt D K} {e : KEv D K} (hs : KInv s) (hok : KOk s e) :
    KInv (kstep A s e) := by
  cases e with
  | fill d k =>
    obtain ⟨hvn, hfn, hnew⟩ := hok
    have hsup : ∀ k', Super s k' → Super (kstep A s (.fill d k)) k' := by
      rintro k' ⟨k'', h1, h2⟩; exact ⟨k'', Or.inl h1, h2⟩
    -- d holds nothing intact before, and names no key
    have hnd : ∀ k', ¬ Holds s d k' := by
      rintro k' ⟨_, h2⟩; rw [hvn] at h2; simp at h2
    have hkeep : ∀ a k', Holds s a k' → Holds (kstep A s (.fill d k)) a k' := by
      intro a k' h
      have : a ≠ d := by rintro rfl; exact hnd k' h
      exact holds_of (by simp [kstep, this]) (by simp [kstep, this]) h
    refine ⟨?_, ?_, ?_, ?_, ?_⟩
    · intro x k' h; by_cases hx : x = d
      · subst hx; simp [kstep] at h; exact Or.inr h.symm
      · simp [kstep, hx] at h; exact Or.inl (hs.views x k' h)
    · intro x k' i h; by_cases hx : x = d
      · subst hx; simp [kstep] at h; exact Or.inr h.1.symm
      · simp [kstep, hx] at h; exact Or.inl (hs.copies x k' i h)
    · intro a b k' h
      obtain ⟨h1, h2, h3⟩ := hs.pend a b k' h
      exact ⟨h1, h2, h3.imp (hkeep a k') (hsup k')⟩
    · intro b k' h
      rcases hs.ack b k' h with ⟨a, h1, h2, h3⟩ | h3
      · exact Or.inl ⟨a, h1, h2, hkeep a k' h3⟩
      · exact Or.inr (hsup k' h3)
    · intro k' hf hns
      rcases hf with hf | rfl
      · have : ¬ Super s k' := fun h => hns (hsup k' h)
        obtain ⟨a, ha⟩ := hs.top k' hf this
        exact ⟨a, hkeep a k' ha⟩
      · exact ⟨d, by simp [kstep], by simp [kstep]⟩
  | learn d k =>
    obtain ⟨hf, hle⟩ := hok
    -- a holder at d of k' ≠ k: k' < k, so k' lost the merge
    have hmove : ∀ a k', Holds s a k' → Holds (kstep A s (.learn d k)) a k' ∨ Super s k' := by
      intro a k' h
      by_cases ha : a = d
      · subst ha
        rcases (hle k' h.2).lt_or_eq with hlt | heq
        · exact Or.inr ⟨k, hf, hlt⟩
        · left; subst heq; exact ⟨by simp [kstep, h.1], by simp [kstep]⟩
      · exact Or.inl (holds_of (by simp [kstep]) (by simp [kstep, ha]) h)
    refine ⟨?_, hs.copies, ?_, ?_, ?_⟩
    · intro x k' h; by_cases hx : x = d
      · subst hx; simp [kstep] at h; exact h ▸ hf
      · simp [kstep, hx] at h; exact hs.views x k' h
    · intro a b k' h
      obtain ⟨h1, h2, h3⟩ := hs.pend a b k' h
      refine ⟨h1, h2, ?_⟩
      rcases h3 with h3 | h3
      · exact hmove a k' h3
      · exact Or.inr h3
    · intro b k' h
      rcases hs.ack b k' h with ⟨a, h1, h2, h3⟩ | h3
      · rcases hmove a k' h3 with h4 | h4
        · exact Or.inl ⟨a, h1, h2, h4⟩
        · exact Or.inr h4
      · exact Or.inr h3
    · intro k' hf' hns
      obtain ⟨a, ha⟩ := hs.top k' hf' hns
      rcases hmove a k' ha with h | h
      · exact ⟨a, h⟩
      · exact absurd h hns
  | setOpen d b =>
    have hk : ∀ a k, Holds s a k → Holds (kstep A s (.setOpen d b)) a k := fun a k h => h
    exact ⟨hs.views, hs.copies, hs.pend, hs.ack, hs.top⟩
  | recv a b corrupt =>
    obtain ⟨hab, hfa, hfb⟩ := hok
    have hbn : ∀ k i, s.copy b ≠ .full k i := by
      intro k i h; rw [h] at hfb; simp [Copy.isFull] at hfb
    set c := if corrupt then (s.copy a).damage else s.copy a with hcdef
    have hck : ∀ k i, c = .full k i → s.filled k := by
      intro k i h
      cases corrupt
      · exact hs.copies a k i (by simpa [hcdef] using h)
      · cases ha : s.copy a with
        | none => simp [hcdef, ha, Copy.damage] at h
        | part => simp [hcdef, ha, Copy.damage] at h
        | full k' i' => simp [hcdef, ha, Copy.damage] at h; exact h.1 ▸ hs.copies a k' i' ha
    have hframe : ∀ (s' : KSt D K), s'.role = s.role → s'.view = s.view →
        (∀ x, x ≠ b → s'.copy x = s.copy x) → s'.filled = s.filled →
        (∀ x k, Holds s x k → Holds s' x k) := by
      intro s' hR hV hO hF x k h
      have : x ≠ b := by rintro rfl; exact hbn _ _ h.1
      exact holds_of (hO x this) (by rw [hV]) h
    have hsup : ∀ (s' : KSt D K), s'.filled = s.filled → ∀ k, Super s k → Super s' k := by
      intro s' hF k h; rw [Super, hF]; exact h
    simp only [kstep]
    split
    · -- Good: b now holds c = full k true, and names k
      rename_i k hv hvb
      have hcb : c = .full k true := kgood A hv hvb
      set s' : KSt D K := { s with copy := upd s.copy b c, pend := khaves s b k (fun _ => true) }
      have hH := hframe s' rfl rfl (fun x hx => upd_other _ _ hx) rfl
      have hS := hsup s' rfl
      have hbH : Holds s' b k := ⟨by simp [s', hcb], hvb⟩
      refine ⟨hs.views, ?_, ?_, ?_, ?_⟩
      · intro x k' i h; by_cases hx : x = b
        · subst hx; simp [s'] at h; exact hck k' i h
        · simp [s', hx] at h; exact hs.copies x k' i h
      · intro x y k' h
        simp only [s', khaves] at h
        split at h
        · rename_i hc; obtain ⟨rfl, hr, _, hy⟩ := hc
          cases h; exact ⟨Ne.symm hy, hr, Or.inl hbH⟩
        · obtain ⟨h1, h2, h3⟩ := hs.pend x y k' h
          exact ⟨h1, h2, h3.imp (hH x k') (hS k')⟩
      · intro x k' h
        rcases hs.ack x k' h with ⟨a', h1, h2, h3⟩ | h3
        · exact Or.inl ⟨a', h1, h2, hH a' k' h3⟩
        · exact Or.inr (hS k' h3)
      · intro k' hf hns
        obtain ⟨a', ha⟩ := hs.top k' hf hns
        exact ⟨a', hH a' k' ha⟩
    · set s' : KSt D K := { s with copy := upd s.copy b .none }
      have hH := hframe s' rfl rfl (fun x hx => upd_other _ _ hx) rfl
      have hS := hsup s' rfl
      refine ⟨hs.views, ?_, ?_, ?_, ?_⟩
      · intro x k' i h; by_cases hx : x = b
        · subst hx; simp [s'] at h
        · simp [s', hx] at h; exact hs.copies x k' i h
      · intro x y k' h
        obtain ⟨h1, h2, h3⟩ := hs.pend x y k' h
        exact ⟨h1, h2, h3.imp (hH x k') (hS k')⟩
      · intro x k' h
        rcases hs.ack x k' h with ⟨a', h1, h2, h3⟩ | h3
        · exact Or.inl ⟨a', h1, h2, hH a' k' h3⟩
        · exact Or.inr (hS k' h3)
      · intro k' hf hns
        obtain ⟨a', ha⟩ := hs.top k' hf hns
        exact ⟨a', hH a' k' ha⟩
    · set s' : KSt D K := { s with copy := upd s.copy b c }
      have hH := hframe s' rfl rfl (fun x hx => upd_other _ _ hx) rfl
      have hS := hsup s' rfl
      refine ⟨hs.views, ?_, ?_, ?_, ?_⟩
      · intro x k' i h; by_cases hx : x = b
        · subst hx; simp [s'] at h; exact hck k' i h
        · simp [s', hx] at h; exact hs.copies x k' i h
      · intro x y k' h
        obtain ⟨h1, h2, h3⟩ := hs.pend x y k' h
        exact ⟨h1, h2, h3.imp (hH x k') (hS k')⟩
      · intro x k' h
        rcases hs.ack x k' h with ⟨a', h1, h2, h3⟩ | h3
        · exact Or.inl ⟨a', h1, h2, hH a' k' h3⟩
        · exact Or.inr (hS k' h3)
      · intro k' hf hns
        obtain ⟨a', ha⟩ := hs.top k' hf hns
        exact ⟨a', hH a' k' ha⟩
  | check d tell =>
    simp only [kstep]
    split
    · rename_i k hv hvd
      have hcd : s.copy d = .full k true := kgood A hv hvd
      have hdH : Holds s d k := ⟨hcd, hvd⟩
      refine ⟨hs.views, hs.copies, ?_, hs.ack, hs.top⟩
      intro x y k' h
      simp only [khaves] at h
      split at h
      · rename_i hc; obtain ⟨rfl, hr, _, hy⟩ := hc
        cases h; exact ⟨Ne.symm hy, hr, Or.inl hdH⟩
      · exact hs.pend x y k' h
    · rename_i hv
      -- d holds nothing that `Holds`: that would check Good or Unknown
      have hnd : ∀ k, ¬ Holds s d k := fun k h => kholds_good A h hv
      set s' : KSt D K := { s with copy := upd s.copy d .none }
      have hH : ∀ x k, Holds s x k → Holds s' x k := by
        intro x k h
        have : x ≠ d := by rintro rfl; exact hnd k h
        exact holds_of (s := s) (s' := s') (by simp [s', this]) rfl h
      refine ⟨hs.views, ?_, ?_, ?_, ?_⟩
      · intro x k' i h; by_cases hx : x = d
        · subst hx; simp [s'] at h
        · simp [s', hx] at h; exact hs.copies x k' i h
      · intro x y k' h
        obtain ⟨h1, h2, h3⟩ := hs.pend x y k' h
        exact ⟨h1, h2, h3.imp (hH x k') id⟩
      · intro x k' h
        rcases hs.ack x k' h with ⟨a', h1, h2, h3⟩ | h3
        · exact Or.inl ⟨a', h1, h2, hH a' k' h3⟩
        · exact Or.inr h3
      · intro k' hf hns
        obtain ⟨a', ha⟩ := hs.top k' hf hns
        exact ⟨a', hH a' k' ha⟩
    · exact hs
  | deliver a b =>
    obtain ⟨k, hk⟩ := Option.isSome_iff_exists.mp hok
    obtain ⟨h1, h2, h3⟩ := hs.pend a b k hk
    refine ⟨hs.views, hs.copies, ?_, ?_, hs.top⟩
    · intro x y k' h; simp only [kstep] at h; split at h
      · simp at h
      · exact hs.pend x y k' h
    · intro x k' h; by_cases hx : x = b
      · subst hx; simp only [kstep, upd_same, hk] at h; cases h
        rcases h3 with h3 | h3
        · exact Or.inl ⟨a, h1, h2, h3⟩
        · exact Or.inr h3
      · simp only [kstep, upd_other _ _ hx] at h; exact hs.ack x k' h
  | drop a b =>
    refine ⟨hs.views, hs.copies, ?_, hs.ack, hs.top⟩
    intro x y k' h; simp only [kstep] at h; split at h
    · simp at h
    · exact hs.pend x y k' h
  | forget d =>
    refine ⟨hs.views, hs.copies, hs.pend, ?_, hs.top⟩
    intro x k' h; by_cases hx : x = d
    · subst hx; simp [kstep] at h
    · simp only [kstep, upd_other _ _ hx] at h; exact hs.ack x k' h
  | evict d =>
    obtain ⟨hcache, hackv, hsome, _⟩ := hok
    obtain ⟨k, hvk⟩ := Option.isSome_iff_exists.mp hsome
    have hack : s.ack d = some k := hackv.trans hvk
    show KInv ({ s with copy := upd s.copy d .none } : KSt D K)
    set s' : KSt D K := { s with copy := upd s.copy d .none }
    -- archives are untouched
    have hA : ∀ x k', s.role x = .archive → Holds s x k' → Holds s' x k' := by
      intro x k' hr h
      have : x ≠ d := by rintro rfl; rw [hcache] at hr; cases hr
      exact holds_of (s := s) (s' := s') (by simp [s', this]) rfl h
    refine ⟨hs.views, ?_, ?_, ?_, ?_⟩
    · intro x k' i h; by_cases hx : x = d
      · subst hx; simp [s'] at h
      · simp [s', hx] at h; exact hs.copies x k' i h
    · intro x y k' h
      obtain ⟨h1, h2, h3⟩ := hs.pend x y k' h
      exact ⟨h1, h2, h3.imp (hA x k' h2) id⟩
    · intro x k' h
      rcases hs.ack x k' h with ⟨a', h1, h2, h3⟩ | h3
      · exact Or.inl ⟨a', h1, h2, hA a' k' h2 h3⟩
      · exact Or.inr h3
    · intro k' hf hns
      obtain ⟨a', ha⟩ := hs.top k' hf hns
      by_cases had : a' = d
      · subst had
        -- the evicted copy was the winner's; the acknowledgement names it
        have : k' = k := by have h2 := ha.2; rw [hvk] at h2; exact (Option.some.inj h2).symm
        subst this
        rcases hs.ack a' k' hack with ⟨b, _, h2, h3⟩ | h3
        · exact ⟨b, hA b k' h2 h3⟩
        · exact absurd h3 hns
      · exact ⟨a', holds_of (s := s) (s' := s') (by simp [s', had]) rfl ha⟩

theorem kinv_reach (A : Aead K) {role : D → Role} {opened : D → Bool} {s : KSt D K}
    (h : KReach A (kstart role opened) s) : KInv s := by
  induction h with
  | init => exact kinv_start role opened
  | step _ hok ih => exact kinv_step A ih hok

/-- **F1 with key-bound acknowledgements.** Whenever a cache may evict, an
archive other than it holds a copy that opens with the key the cache's
record names, or that key already lost the merge to a later fill. -/
theorem keyed_evict_safe (A : Aead K) {role : D → Role} {opened : D → Bool} {s : KSt D K}
    (h : KReach A (kstart role opened) s) {d : D} {k : K} (hok : KOk s (.evict d))
    (hv : s.view d = some k) :
    (∃ a, a ≠ d ∧ s.role a = .archive ∧ A.opens (s.copy a) k = true) ∨ Super s k := by
  obtain ⟨_, hack, _, _⟩ := hok
  rcases (kinv_reach A h).ack d k (hack.trans hv) with ⟨a, h1, h2, h3⟩ | h3
  · exact Or.inl ⟨a, h1, h2, by rw [h3.1]; exact A.complete k⟩
  · exact Or.inr h3

/-- **No loss of the winning fill.** -/
theorem keyed_no_loss (A : Aead K) {role : D → Role} {opened : D → Bool} {s : KSt D K}
    (h : KReach A (kstart role opened) s) {k : K} (hf : s.filled k) (htop : ∀ k', s.filled k' → k' ≤ k) :
    ∃ a, A.opens (s.copy a) k = true ∧ s.view a = some k := by
  obtain ⟨a, h1, h2⟩ := (kinv_reach A h).top k hf (by rintro ⟨k', h1, h2⟩; exact absurd (htop k' h1) (not_le.mpr h2))
  exact ⟨a, by rw [h1]; exact A.complete k, h2⟩

/-- **F6.** After quiescence (every record names `w`, every fill merged,
folders open, no held copy that would check `Bad`), every device holding
the blob holds a copy that opens with `w`, and some device holds one. -/
theorem f6_quiescent (A : Aead K) {role : D → Role} {opened : D → Bool} {s : KSt D K}
    (h : KReach A (kstart role opened) s) {w : K} (hw : ∀ d, s.view d = some w)
    (hall : ∀ k, s.filled k → k ≤ w) (hfilled : s.filled w) (hopen : ∀ d, s.opened d = true)
    (hquiet : ∀ d, (s.copy d).isFull = true → kverdict A s d (s.copy d) ≠ .bad) :
    (∀ d, (s.copy d).isFull = true → A.opens (s.copy d) w = true) ∧ ∃ a, A.opens (s.copy a) w = true := by
  refine ⟨fun d hd => ?_, ?_⟩
  · have := hquiet d hd
    unfold kverdict at this; rw [hw d, hopen d] at this
    simp only [ite_true] at this
    by_contra hn; simp [hn] at this
  · obtain ⟨a, h1, _⟩ := keyed_no_loss A h hfilled hall; exact ⟨a, h1⟩

end SyncModel.Blobs.Keyed
