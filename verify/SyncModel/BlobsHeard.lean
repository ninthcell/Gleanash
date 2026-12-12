import SyncModel.Blobs
import SyncModel.BlobsCex
import SyncModel.F2Full

/-!
# F2 with hearsay: archive acknowledgements passed on by other devices

A device asks peers that are not archives `who_has` for its
local-only originals; a peer answers `held_by` with the verified
acknowledgements it has from archives (`acks`, heard **directly**), the
archives' vector it learned (`safe_v`), and what it was itself told
(`heard`). The asker keeps the answer apart (`SyncState.heard`: `acks`,
`v`, `at`) and uses it **for display only** (`Status.local_only`,
`local_records`, `local_writes`). `may_evict`, `offer` and `vouched` still
read the direct `acks` only (`sync/src/machine.rs` `recompute_local_only`,
`answer_who_has`, `got_held_by`).

Two halves, like F2 in `Blobs.lean` / `BlobsCex.lean`:

- Originals: the item model of `Blobs.lean` with a `heard` bit per device
  (`HSt`). `pass a b` is an honest `held_by` from `a` to `b`: `b` keeps
  what `a` acknowledged directly or was told (`a.acked ∨ a.heard`).
  `unhear d` drops it: every filter of the code (another epoch, `who` no
  longer an archive or a member by this device's records, the item dead
  here, an id not asked) only removes hearsay, so one event that drops it
  at any time over-approximates them all. `tellLie b` is a dishonest
  relay.
- Records: devices' vectors (`VSt`): `safe` (`safe_v`, from archives'
  hello / ack) and `hv` (`heard.v`). `learn d w` takes a vector `w` an
  archive actually showed (`w ∈ said`); `pass a b` joins `a`'s
  `safe ⊔ hv` into `b`'s `hv`; `forgetSafe` / `forgetHeard` are the epoch
  resets (`safe_at`, `heard.at`); `tellLie` joins an arbitrary vector.

Results:

- `f1_evict_safe_heard`, `f1_no_loss_heard`: F1 is unchanged, **even with
  lying relays**: the hearsay events do not touch the base state, so the
  base part of any execution is an execution of `Blobs.lean` (`HReach.base`).
- `heard_held`: with honest relays, every `heard` bit is backed by an
  archive that holds an intact copy (the invariant: `acked ∪ heard` is a
  subset of what archives really acknowledged).
- `f2_originals_heard`: F2 for originals with the shown rule
  (`acked ∨ heard`).
- `vreach_backed`: with honest relays every dot covered by `safe d` or
  `hv d` is covered by a vector an archive showed.
- `f2_records_heard`, `f2_full_heard`: F2 for records and the full
  `local_writes` form with the shown vector `safe ⊔ hv`.
- `cex_lying_relay`: a lying relay makes the display wrong (nothing shown
  local-only, no archive holds the original) but nothing is lost: the
  original is still here and `may_evict` stays false.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Blobs

/-! ## Originals -/

section Originals
variable {D K : Type} [DecidableEq D] [DecidableEq K]

/-- The item model plus `SyncState.heard.acks ∋ id` per device. -/
structure HSt (D K : Type) where
  base : St D K
  heard : D → Bool

inductive HEv (D K : Type) where
  /-- An event of `Blobs.lean`. -/
  | base (e : Ev D K)
  /-- `held_by` from `a`, taken by `b` (honest: `a`'s `acks` or `heard`). -/
  | pass (a b : D)
  /-- Hearsay dropped: epoch change, `who` filtered, item dead, not asked. -/
  | unhear (d : D)
  /-- A dishonest relay: `b` is told an archive holds it. -/
  | tellLie (b : D)

def hok (s : HSt D K) : HEv D K → Bool
  | .base e => ok s.base e
  | _ => true

def hstep (A : Aead K) (s : HSt D K) : HEv D K → HSt D K
  | .base e => { s with base := step A s.base e }
  | .pass a b => { s with heard := upd s.heard b (s.heard b || s.base.acked a || s.heard a) }
  | .unhear d => { s with heard := upd s.heard d false }
  | .tellLie b => { s with heard := upd s.heard b true }

def hstart (role : D → Role) (opened : D → Bool) : HSt D K := ⟨start role opened, fun _ => false⟩

inductive HReach (A : Aead K) (P : HEv D K → Prop) (s0 : HSt D K) : HSt D K → Prop
  | init : HReach A P s0 s0
  | step {s : HSt D K} {e : HEv D K} : HReach A P s0 s → hok s e = true → P e →
      HReach A P s0 (hstep A s e)

/-- F1's assumptions on the base events; relays may lie. -/
def HLiar (k0 : K) : HEv D K → Prop
  | .base e => Benign k0 e
  | _ => True

/-- F1's assumptions on the base events; relays are honest. -/
def HBenign (k0 : K) : HEv D K → Prop
  | .base e => Benign k0 e
  | .tellLie _ => False
  | _ => True

theorem HBenign.liar {k0 : K} {e : HEv D K} (h : HBenign k0 e) : HLiar k0 e := by
  cases e with
  | base e => exact h
  | pass a b => trivial
  | unhear d => trivial
  | tellLie b => exact h.elim

theorem HReach.mono {A : Aead K} {P Q : HEv D K → Prop} (hPQ : ∀ e, P e → Q e) {s0 s : HSt D K}
    (h : HReach A P s0 s) : HReach A Q s0 s := by
  induction h with
  | init => exact .init
  | step _ hok hp ih => exact .step ih hok (hPQ _ hp)

/-- The base part of an execution with hearsay (lying or not) is an
execution of `Blobs.lean`: hearsay never feeds back into copies,
acknowledgements or eviction. -/
theorem HReach.base (A : Aead K) {k0 : K} {role : D → Role} {opened : D → Bool} {s : HSt D K}
    (h : HReach A (HLiar k0) (hstart role opened) s) : Reach A (Benign k0) (start role opened) s.base := by
  induction h with
  | init => exact Reach.init
  | @step s e _ hok hp ih =>
    cases e with
    | base e => exact Reach.step ih hok hp
    | pass a b => exact ih
    | unhear d => exact ih
    | tellLie b => exact ih

/-- **F1 with hearsay, eviction.** Unchanged, even with lying relays. -/
theorem f1_evict_safe_heard (A : Aead K) {k0 : K} {role : D → Role} {opened : D → Bool} {s : HSt D K}
    (h : HReach A (HLiar k0) (hstart role opened) s) {d : D} (hok : ok s.base (.evict d) = true) :
    ∃ a, a ≠ d ∧ s.base.role a = .archive ∧ A.opens (s.base.copy a) k0 = true :=
  f1_evict_safe A (h.base A) hok

/-- **F1 with hearsay, no loss.** Unchanged, even with lying relays. -/
theorem f1_no_loss_heard (A : Aead K) {k0 : K} {role : D → Role} {opened : D → Bool} {s : HSt D K}
    (h : HReach A (HLiar k0) (hstart role opened) s) {d : D} (hd : s.base.added d = true) :
    ∃ a, A.opens (s.base.copy a) k0 = true :=
  f1_no_loss A (h.base A) hd

/-- Some archive holds an intact copy. -/
def Held (s : St D K) (k0 : K) : Prop := ∃ a, s.role a = .archive ∧ s.copy a = .full k0 true

/-- **The hearsay invariant.** With honest relays, what a device was told
is backed by an archive that holds an intact copy now (`acked` is, by
`Inv.acked`; `pass` copies only `acked ∪ heard`; archives keep their copy
under F1's assumptions, `arch_keep`). -/
theorem heard_held (A : Aead K) {k0 : K} {role : D → Role} {opened : D → Bool} {s : HSt D K}
    (h : HReach A (HBenign k0) (hstart role opened) s) : ∀ d, s.heard d = true → Held s.base k0 := by
  induction h with
  | init => intro d hd; simp [hstart] at hd
  | @step s e hr hok hp ih =>
    have hinv := ((hr.mono (fun _ h => HBenign.liar h)).base A).inv A
    cases e with
    | base e =>
      intro d hd
      obtain ⟨a, hra, hca⟩ := ih d hd
      exact ⟨a, arch_keep A hinv hok hp hra hca⟩
    | pass a b =>
      intro d hd
      by_cases hdb : d = b
      · subst hdb
        simp only [hstep, upd_same, Bool.or_eq_true] at hd
        rcases hd with (hd | hd) | hd
        · exact ih d hd
        · obtain ⟨x, _, hx, hc⟩ := hinv.acked a hd
          exact ⟨x, hx, hc⟩
        · exact ih a hd
      · simp only [hstep, upd_other _ _ hdb] at hd
        exact ih d hd
    | unhear x =>
      intro d hd
      by_cases hdx : d = x
      · subst hdx; simp [hstep] at hd
      · simp only [hstep, upd_other _ _ hdx] at hd
        exact ih d hd
    | tellLie b => exact hp.elim

/-- **F2, originals, with hearsay.** On a cache whose shown local-only set
has no entry for this item because of its original (it holds no original
here unless `acked` or `heard`: `recompute_local_only`, `shown`), an
original added here is held intact by an archive. -/
theorem f2_originals_heard (A : Aead K) {k0 : K} {role : D → Role} {opened : D → Bool} {s : HSt D K}
    (h : HReach A (HBenign k0) (hstart role opened) s) {d : D} (hcache : s.base.role d = .cache)
    (hadd : s.base.added d = true)
    (hlo : (s.base.copy d).isFull = true → s.base.acked d = true ∨ s.heard d = true) :
    ∃ a, a ≠ d ∧ s.base.role a = .archive ∧ A.opens (s.base.copy a) k0 = true := by
  have hs := ((h.mono (fun _ h => HBenign.liar h)).base A).inv A
  rcases hs.added d hadd with h1 | ⟨a, h1, h2, h3⟩
  · rcases hlo (by rw [h1]; rfl) with h2 | h2
    · obtain ⟨a, h1, h2, h3⟩ := hs.acked d h2
      exact ⟨a, h1, h2, by rw [h3]; exact A.complete k0⟩
    · obtain ⟨a, h2', h3⟩ := heard_held A h d h2
      refine ⟨a, ?_, h2', by rw [h3]; exact A.complete k0⟩
      rintro rfl
      rw [hcache] at h2'
      exact absurd h2' (by decide)
  · exact ⟨a, h1, h2, by rw [h3]; exact A.complete k0⟩

end Originals

/-! ## A lying relay: the display is wrong, nothing is lost -/

/-- The cache (0) adds an original; a member tells it an archive holds it.
Nothing is shown local-only for it (`heard`), yet the only archive (1) has
no copy. The original is still on the cache and it may not evict it
(`acked` is false): only the display is wrong. -/
theorem cex_lying_relay :
    let s := hstep bAead (hstep bAead (hstart roles2 (fun _ => true)) (.base (.add 0 true))) (.tellLie 0)
    HReach bAead (HLiar true) (hstart roles2 (fun _ => true)) s ∧
      s.base.role 0 = .cache ∧ s.base.role 1 = .archive ∧ s.base.added 0 = true ∧
      s.heard 0 = true ∧ s.base.copy 1 = .none ∧
      s.base.copy 0 = .full true true ∧ ok s.base (.evict 0) = false := by
  intro s
  refine ⟨.step (.step .init rfl rfl) rfl trivial, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩ <;>
    simp [s, hstep, step, hstart, start, roles2, upd, ok]

/-! ## Records -/

section Records
variable {D Dev Rec : Type} [DecidableEq D]

/-- Every dot `v` covers is covered by a vector an archive showed. -/
def Backed (said : Set (VC Dev)) (v : VC Dev) : Prop := ∀ x, cov v x → ∃ w ∈ said, cov w x

theorem backed_join {said : Set (VC Dev)} {u v : VC Dev} (hu : Backed said u) (hv : Backed said v) :
    Backed said (vjoin u v) := by
  intro x hx
  rcases cov_join.1 hx with h | h
  · exact hu x h
  · exact hv x h

theorem backed_zero (said : Set (VC Dev)) : Backed said vzero := by
  intro x hx; simp [cov, vzero] at hx

theorem backed_said {said : Set (VC Dev)} {w : VC Dev} (hw : w ∈ said) : Backed said w :=
  fun _ hx => ⟨w, hw, hx⟩

/-- Per device: `safe_v` and `heard.v`. -/
structure VSt (D Dev : Type) where
  safe : D → VC Dev
  hv : D → VC Dev

inductive VEv (D Dev : Type) where
  /-- An archive's hello / ack shows `w` (`learn_archive`). -/
  | learn (d : D) (w : VC Dev)
  /-- `held_by` from `a` to `b`: `v = safe_v ⊔ heard.v` of `a`. -/
  | pass (a b : D)
  /-- Epoch change: `safe_v` forgotten (`safe_at`). -/
  | forgetSafe (d : D)
  /-- Epoch change: `heard.v` forgotten (`heard.at`). -/
  | forgetHeard (d : D)
  /-- A dishonest relay passes an arbitrary vector. -/
  | tellLie (b : D) (w : VC Dev)

def vstep (s : VSt D Dev) : VEv D Dev → VSt D Dev
  | .learn d w => { s with safe := upd s.safe d (vjoin (s.safe d) w) }
  | .pass a b => { s with hv := upd s.hv b (vjoin (s.hv b) (vjoin (s.safe a) (s.hv a))) }
  | .forgetSafe d => { s with safe := upd s.safe d vzero }
  | .forgetHeard d => { s with hv := upd s.hv d vzero }
  | .tellLie b w => { s with hv := upd s.hv b (vjoin (s.hv b) w) }

/-- Archives show only vectors in `said`; relays pass on only their own state. -/
def VHonest (said : Set (VC Dev)) : VEv D Dev → Prop
  | .learn _ w => w ∈ said
  | .tellLie _ _ => False
  | _ => True

inductive VReach (P : VEv D Dev → Prop) : VSt D Dev → Prop
  | init : VReach P ⟨fun _ => vzero, fun _ => vzero⟩
  | step {s : VSt D Dev} {e : VEv D Dev} : VReach P s → P e → VReach P (vstep s e)

/-- **The hearsay invariant for vectors.** With honest relays, `safe d` and
`hv d` cover only dots that some vector an archive showed covers. -/
theorem vreach_backed {said : Set (VC Dev)} {s : VSt D Dev} (h : VReach (VHonest said) s) :
    ∀ d, Backed said (s.safe d) ∧ Backed said (s.hv d) := by
  induction h with
  | init => intro d; exact ⟨backed_zero _, backed_zero _⟩
  | @step s e _ hp ih =>
    intro d
    cases e with
    | learn x w =>
      refine ⟨?_, (ih d).2⟩
      by_cases hd : d = x
      · subst hd; simp only [vstep, upd_same]; exact backed_join (ih d).1 (backed_said hp)
      · simp only [vstep, upd_other _ _ hd]; exact (ih d).1
    | pass a b =>
      refine ⟨(ih d).1, ?_⟩
      by_cases hd : d = b
      · subst hd; simp only [vstep, upd_same]
        exact backed_join (ih d).2 (backed_join (ih a).1 (ih a).2)
      · simp only [vstep, upd_other _ _ hd]; exact (ih d).2
    | forgetSafe x =>
      refine ⟨?_, (ih d).2⟩
      by_cases hd : d = x
      · subst hd; simp only [vstep, upd_same]; exact backed_zero _
      · simp only [vstep, upd_other _ _ hd]; exact (ih d).1
    | forgetHeard x =>
      refine ⟨(ih d).1, ?_⟩
      by_cases hd : d = x
      · subst hd; simp only [vstep, upd_same]; exact backed_zero _
      · simp only [vstep, upd_other _ _ hd]; exact (ih d).2
    | tellLie b w => exact hp.elim

/-- The vector shown (`safe_v ⊔ heard.v`) is backed. -/
theorem shown_backed {said : Set (VC Dev)} {s : VSt D Dev} (h : VReach (VHonest said) s) (d : D) :
    Backed said (vjoin (s.safe d) (s.hv d)) :=
  backed_join (vreach_backed h d).1 (vreach_backed h d).2

/-- **F2, records, with hearsay.** `f2_records` with the shown vector: if
every vector an archive showed is below some archive's current state
(archives' vectors only grow, A1), and no item record is shown local-only,
every version of an item record held here is accounted for on an archive. -/
theorem f2_records_heard {ev : Dot Dev → Event Dev Rec} {item : Rec → Prop} {said : Set (VC Dev)}
    {vs : VSt D Dev} {s : State Dev} {arcs : Set (State Dev)}
    (hv : VReach (VHonest said) vs) (harcs : ∀ a ∈ arcs, SyncModel.Inv ev a)
    (hsaid : ∀ w ∈ said, ∃ a ∈ arcs, vle w a.V) {d : D}
    (hlo : loRec ev item (vjoin (vs.safe d) (vs.hv d)) s = ∅) {x : Dot Dev} (hx : x ∈ s.vers)
    (hi : item (ev x).rid) :
    ∃ a ∈ arcs, ∃ h, Below ev x h ∧ Trace a h := by
  refine f2_records harcs (fun y hy => ?_) hlo hx hi
  obtain ⟨w, hw, hc⟩ := shown_backed hv d y hy
  obtain ⟨a, ha, hle⟩ := hsaid w hw
  exact ⟨a, ha, cov_mono hle hc⟩

/-- A backed vector is below `V` when every shown vector is. -/
theorem vle_of_backed {said : Set (VC Dev)} {V : VC Dev} (hs : ∀ w ∈ said, vle w V) {v : VC Dev}
    (h : Backed said v) : vle v V := by
  intro j
  by_contra hn
  have hc : cov v ⟨j, V j⟩ := by unfold cov; dsimp only; omega
  obtain ⟨w, hw, hcw⟩ := h _ hc
  unfold cov at hcw
  dsimp only at hcw
  have := hs w hw j
  omega

/-- **F2, full form (`local_writes`), with hearsay.** `f2_full` with the
shown vector, when every vector archives showed is below one archive
state `a`. -/
theorem f2_full_heard [DecidableEq Dev] {ev : Dot Dev → Event Dev Rec} {mine : Finset Dev} {own : VC Dev}
    {pending : ℕ} {a : State Dev} {said : Set (VC Dev)} {vs : VSt D Dev} {d : D}
    (ha : SyncModel.Reach ev a) (hv : VReach (VHonest said) vs) (hsaid : ∀ w ∈ said, vle w a.V)
    (h0 : localWrites mine own (vjoin (vs.safe d) (vs.hv d)) pending = 0) :
    pending = 0 ∧
    ∀ x : Dot Dev, x.dev ∈ mine → x.n < own x.dev →
      cov a.V x ∧ (∃ h, Below ev x h ∧ Trace a h) ∧
      (∀ t, cov a.V t → Sup ev x t → x ∉ a.vers) :=
  f2_full ha (vle_of_backed hsaid (shown_backed hv d)) h0

end Records

end SyncModel.Blobs
