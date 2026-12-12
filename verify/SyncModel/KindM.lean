import SyncModel.Store
import Mathlib.Logic.Relation

/-!
# Kind `m` records: the grow-only join (`core/src/store.rs` `join`, `write_once`)

Member records (kind `m`, and vault records `v`) are write-once: a local
commit can only create one (`Replica::commit`: `Error::Immutable` if the
record exists; deleting one is refused too). Member records are also
grow-only: `join` and `apply_delta_owned` never drop a held version of one
(`let grow = r.kind == MEMBER`). `Store.lean`'s `merge` has one join rule for
every record: drop a held version the sender's vector covers and the sender
does not hold. `once` marks the grow-only records.

Results:
- `gmerge_eq`, `greach_reach`: **in honest runs the code's join is the
  model's.** If no write ever replaces a write of a grow-only record
  (`Honest`: what write-once means for every device that runs the code), then
  for reachable states the two joins give the same state, so every state of
  the code's store (`GReach`) is a `Store.Reach` state and all of
  `Store.lean`, `UserProps.lean` and `Joint.lean` holds for it.
- `once_kept`, `once_kept_steps`: **against a hostile peer.** With any data a
  peer sends (any vector, versions, tombs, record set, horizon: forged
  "I have seen and replaced it" included), a held version of a grow-only
  record stays held through every step of the replica.
- `model_drops`: the model's (non-grow) join drops it in exactly that case,
  so the grow rule is what makes `once_kept` true.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.KindM

open SyncModel

variable {Dev Rec : Type} (ev : Dot Dev → Event Dev Rec) (once : Rec → Prop)

/-- The code's `join` on the records in `ids`: like `Store.merge`, but a held
version of a grow-only record is never dropped. -/
def gmerge (a : State Dev) (bV : VC Dev) (bvers btombs : Set (Dot Dev)) (ids : Rec → Prop)
    (H : VC Dev) : State Dev where
  V := vjoin a.V bV
  H := H
  vers := {x | (x ∈ a.vers ∧ (¬ ids (ev x).rid ∨ once (ev x).rid)) ∨
    (ids (ev x).rid ∧ ((x ∈ a.vers ∧ x ∈ bvers) ∨ (x ∈ a.vers ∧ ¬ cov bV x) ∨
      (x ∈ bvers ∧ x ∉ a.vers ∧ ¬ cov a.V x)))}
  tombs := {x | x ∈ a.tombs ∨ (ids (ev x).rid ∧ x ∈ btombs ∧ ¬ cov a.V x)}

/-- Write-once, globally: no write replaces a write of a grow-only record. -/
def Honest : Prop := ∀ d h, Sup ev d h → ¬ once (ev d).rid

/-- The code's store (`Store.Reach` with the grow-only join). -/
inductive GReach [DecidableEq Dev] : State Dev → Prop
  | init : GReach init
  | commit {s : State Dev} {i : Dev} {r : Rec} {p : Bool} :
      GReach s → ev ⟨i, s.V i⟩ = ⟨r, p, s.V⟩ → GReach (commit ev s i r p)
  | prune {s : State Dev} {t : Dot Dev} : GReach s → t ∈ s.tombs → GReach (prune s t)
  | delta {a b : State Dev} {f : VC Dev} :
      GReach a → GReach b → vle f a.V → vle b.H f →
      GReach (gmerge ev once a b.V b.vers b.tombs (deltaIds ev b f) a.H)
  | full {a b : State Dev} : GReach a → GReach b →
      GReach (gmerge ev once a b.V {x | x ∈ b.vers ∧ (x ∈ a.vers ∨ ¬ cov a.V x)} b.tombs
        (fun _ => True) (vjoin a.H b.H))

variable {ev once}

/-- The two joins agree when every held grow-only version the sender's vector
covers is among what the sender sends. -/
theorem gmerge_eq {a : State Dev} {bV : VC Dev} {bvers btombs : Set (Dot Dev)}
    {ids : Rec → Prop} {H : VC Dev}
    (hsub : ∀ x ∈ a.vers, once (ev x).rid → cov bV x → x ∈ bvers) :
    gmerge ev once a bV bvers btombs ids H = merge ev a bV bvers btombs ids H := by
  unfold gmerge merge
  congr 1
  ext x
  simp only [Set.mem_ofPred_eq]
  constructor
  · rintro (⟨hx, hn | ho⟩ | h)
    · exact Or.inl ⟨hx, hn⟩
    · by_cases hi : ids (ev x).rid
      · by_cases hc : cov bV x
        · exact Or.inr ⟨hi, Or.inl ⟨hx, hsub x hx ho hc⟩⟩
        · exact Or.inr ⟨hi, Or.inr (Or.inl ⟨hx, hc⟩)⟩
      · exact Or.inl ⟨hx, hi⟩
    · exact Or.inr h
  · rintro (⟨hx, hn⟩ | h)
    · exact Or.inl ⟨hx, Or.inl hn⟩
    · exact Or.inr h

theorem live_sender [DecidableEq Dev] (hon : Honest ev once) {a b : State Dev} (ha : Reach ev a)
    (hb : Reach ev b) : ∀ x ∈ a.vers, once (ev x).rid → cov b.V x → x ∈ b.vers := by
  intro x hx ho hc
  rw [ha.inv.vers_eq] at hx
  rw [hb.inv.vers_eq]
  exact ⟨hc, hx.2.1, fun h _ hsup => hon x h hsup ho⟩

/-- **The code's store refines the model in honest runs.** -/
theorem greach_reach [DecidableEq Dev] (hon : Honest ev once) {s : State Dev}
    (h : GReach ev once s) : Reach ev s := by
  induction h with
  | init => exact Reach.init
  | commit _ hev ih => exact Reach.commit ih hev
  | prune _ ht ih => exact Reach.prune ih ht
  | @delta a b f _ _ hf hH iha ihb =>
    rw [gmerge_eq (live_sender hon iha ihb)]
    exact Reach.delta iha ihb hf hH
  | @full a b _ _ iha ihb =>
    have hsub : ∀ x ∈ a.vers, once (ev x).rid → cov b.V x →
        x ∈ {x | x ∈ b.vers ∧ (x ∈ a.vers ∨ ¬ cov a.V x)} :=
      fun x hx ho hc => ⟨live_sender hon iha ihb x hx ho hc, Or.inl hx⟩
    rw [gmerge_eq hsub]
    exact Reach.full iha ihb

/-! ## Against a hostile peer -/

variable (ev once) in
/-- One step of a replica running the code, with a peer that may send
anything. Commits follow `Replica::commit`'s write-once checks. -/
inductive AStep [DecidableEq Dev] : State Dev → State Dev → Prop
  | commit {s : State Dev} {i : Dev} {r : Rec} {p : Bool} :
      (once r → p = true ∧ ∀ x ∈ s.vers, (ev x).rid ≠ r) → AStep s (commit ev s i r p)
  | prune {s : State Dev} {t : Dot Dev} : AStep s (prune s t)
  | join {a : State Dev} (bV : VC Dev) (bvers btombs : Set (Dot Dev)) (ids : Rec → Prop)
      (H : VC Dev) : AStep a (gmerge ev once a bV bvers btombs ids H)

/-- **A held member record stays held**, whatever a peer sends. -/
theorem once_kept [DecidableEq Dev] {s s' : State Dev} (h : AStep ev once s s') {x : Dot Dev}
    (hx : x ∈ s.vers) (ho : once (ev x).rid) : x ∈ s'.vers := by
  cases h with
  | @commit i r p hchk =>
    simp only [commit, Set.mem_ofPred_eq]
    left
    refine ⟨hx, fun hr => ?_⟩
    exact (hchk (hr ▸ ho)).2 x hx hr
  | prune => exact hx
  | join bV bvers btombs ids H =>
    simp only [gmerge, Set.mem_ofPred_eq]
    exact Or.inl ⟨hx, Or.inr ho⟩

theorem once_kept_steps [DecidableEq Dev] {s s' : State Dev}
    (h : Relation.ReflTransGen (AStep ev once) s s') {x : Dot Dev}
    (hx : x ∈ s.vers) (ho : once (ev x).rid) : x ∈ s'.vers := by
  induction h with
  | refl => exact hx
  | tail _ hst ih => exact once_kept hst ih ho

/-- The model's join drops a held version that the sender claims to have
seen (its vector covers it) and does not send: what a hostile member would do
to erase another member's record without the grow rule. -/
theorem model_drops {a : State Dev} {bV : VC Dev} {bvers btombs : Set (Dot Dev)}
    {ids : Rec → Prop} {H : VC Dev} {x : Dot Dev} (hi : ids (ev x).rid) (hc : cov bV x)
    (hn : x ∉ bvers) : x ∉ (merge ev a bV bvers btombs ids H).vers := by
  simp only [merge, Set.mem_ofPred_eq]
  rintro (⟨_, hni⟩ | ⟨_, ⟨_, hb⟩ | ⟨_, hnc⟩ | ⟨hb, _⟩⟩)
  · exact hni hi
  · exact hn hb
  · exact hnc hc
  · exact hn hb

end SyncModel.KindM
