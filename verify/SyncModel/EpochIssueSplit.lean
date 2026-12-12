import SyncModel.Epochs

/-!
# Issuing a rekey in two steps: the cut and the switch

In `Epochs.lean` a rekey is one atomic step (`issueS`): the document's `cut`
is the issuer's vector `s.vec i` and its ghost `base` is the issuer's replica
`s.rep i` *of the same state*, and the issuer moves to the new epoch in that
step. `Amb.doc_base` (every base write's dot is under the cut) and so
`HAdm` / `never_screened` rest on that.

The desktop code (`src/member.rs` `issue_now` / `finish_issue`) splits it: it
takes the cut (`store.vector()`), drafts, signs and saves the document, and
only later stops sync and switches the store's epoch (`store.set_epoch`, the
issuer's replica becomes the base of the new epoch). In between, the sync
engine still delivers into the issuer and local commits still happen, so the
issuer's replica can take old-epoch writes whose dots are not under the cut.
Every follower's guard then refuses the issuer whole ("sent writes of a closed
key epoch").

This file models the split:

- `SStep`: `Epochs.Step` plus `begin i` (fix the epoch id, members, removed
  devices and the cut `c := s.vec i`; recorded as pending, with ghosts of the
  issuer's replica and epoch at that moment) and `commit i` (the document with
  `cut = c` and `base = s.rep i` **at commit time**, the issuer moves to the new
  epoch: `issueAt`). Every other step may interleave, subject to a gate `G` on
  the base steps.
- `Cex.commit_between`, `Cex.recv_between` (**today's bug**, gate `True`): a
  commit by the issuer, or a delivery into it, between begin and commit gives
  a reachable state in which the issuer and a follower are in the same new
  epoch, the issuer's replica holds a write the follower's guard (`Adm`)
  refuses, and the document's base holds a write whose dot is not under its
  cut. So `never_screened` / `HAdm` fail for the split system.
- **The fixed rule** (`Hold`: while an issue of `i` is pending, no base step
  is a commit by `i`, a delivery into `i`, `i` following, `i` issuing, or `i`
  being paired; the code: stop sync before the cut and hold the store's writes
  until `set_epoch`, which is what the web app does in one store transaction).
  `frozen_or`: those are the only steps that change a device's epoch,
  replica or vector, so `Hold` implies `Frozen` (the issuer's epoch, replica
  and vector do not change). `SReach.sim`: with any gate that implies
  `Frozen`, every reachable state of the split system is `Epochs.Reach`, and a
  pending issue's cut, replica and epoch are still the issuer's current ones;
  at commit time `issueAt … c = issueS …` (`commit_is_issue`). Hence
  `split_hadm`, `split_never_screened`, `split_r2_exclusion`, `split_r2_guard`.
-/

set_option linter.unusedSectionVars false
set_option linter.unusedVariables false

namespace SyncModel.EpochIssueSplit

open SyncModel.Epochs

/-- A pending issue: the new epoch's id, listed and removed devices, the cut
taken at `begin`, and ghosts of the issuer's replica and epoch at `begin`. -/
structure Pend (M W E D : Type) where
  e : E
  L : Set M
  R : Set M
  cut : Set D
  rep0 : Set W
  ep0 : E

/-- The system with each device's pending issue, if any. -/
structure SSys (M W E D P : Type) where
  sys : Sys M W E D P
  pend : M → Option (Pend M W E D)

/-- The switch (`finish_issue` / `set_epoch`): the document with the cut `c`
taken earlier, the issuer's replica *now* as its base, and the issuer in `e`. -/
def issueAt {M W E D P : Type} [DecidableEq M] [DecidableEq E] (s : Sys M W E D P) (i : M) (e : E)
    (L R : Set M) (c : Set D) : Sys M W E D P :=
  { s with
    doc := Function.update s.doc e (some ⟨s.ep i, i, L, R, c, s.rep i, s.rep, s.clock⟩)
    ep := Function.update s.ep i e
    clock := s.clock + 1 }

/-- With the cut equal to the issuer's vector now, the switch is the atomic issue. -/
theorem issueAt_vec {M W E D P : Type} [DecidableEq M] [DecidableEq E] (s : Sys M W E D P) (i : M)
    (e : E) (L R : Set M) : issueAt s i e L R (s.vec i) = issueS s i e L R := rfl

section Defs
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E] (Ω : World M W E D P)

/-- A step leaves every device with a pending issue as it was: same epoch,
replica and vector. -/
def Frozen (p : M → Option (Pend M W E D)) (s s' : Sys M W E D P) : Prop :=
  ∀ i q, p i = some q → s'.ep i = s.ep i ∧ s'.rep i = s.rep i ∧ s'.vec i = s.vec i

/-- The step is a commit by `i`, a delivery into `i` (sync or forward), `i`
following, `i` issuing, or `i` being paired. -/
def Touches (s s' : Sys M W E D P) (i : M) : Prop :=
  (∃ w, s' = mk Ω s i w) ∨ (∃ S Vs, s' = recv Ω s i S Vs) ∨ (∃ f, s' = followS s i f) ∨
    (∃ e L R, s' = issueS s i e L R) ∨ (∃ j, s' = pairS s j i)

/-- **The fixed rule** (the code: stop sync before taking the cut, hold the
store's writes until `set_epoch`): while `i` has a pending issue, no step
commits on `i`, delivers into `i`, or moves `i`. -/
def Hold (p : M → Option (Pend M W E D)) (s s' : Sys M W E D P) : Prop :=
  ∀ i q, p i = some q → ¬ Touches Ω s s' i

/-- Steps of the split system. `G` gates the ordinary steps by the pending
issues: `fun _ _ _ => True` is today's desktop code, `Hold Ω` the fixed rule. -/
inductive SStep (fwd : Sys M W E D P → M → E → Prop)
    (G : (M → Option (Pend M W E D)) → Sys M W E D P → Sys M W E D P → Prop) :
    SSys M W E D P → SSys M W E D P → Prop
  | step {s s' : Sys M W E D P} {p : M → Option (Pend M W E D)} :
      Step Ω fwd s s' → G p s s' → SStep fwd G ⟨s, p⟩ ⟨s', p⟩
  | begin {s : Sys M W E D P} {p : M → Option (Pend M W E D)} {i : M} {e : E} {L R : Set M} :
      i ∉ Ω.bad → p i = none →
      SStep fwd G ⟨s, p⟩ ⟨s, Function.update p i (some ⟨e, L, R, s.vec i, s.rep i, s.ep i⟩)⟩
  | commit {s : Sys M W E D P} {p : M → Option (Pend M W E D)} {i : M} {q : Pend M W E D} :
      p i = some q → i ∉ Ω.bad → s.doc q.e = none → q.e ≠ Ω.g →
      Ω.num q.e = Ω.num (s.ep i) + 1 → i ∈ q.L → (∀ x ∈ q.L, Mem Ω s (s.ep i) x) →
      (∀ x ∈ q.R, Mem Ω s (s.ep i) x) → Disjoint q.L q.R →
      (∀ d, s.doc (s.ep i) = some d → d.cut ⊆ q.cut) →
      SStep fwd G ⟨s, p⟩ ⟨issueAt s i q.e q.L q.R q.cut, Function.update p i none⟩

inductive SReach (fwd : Sys M W E D P → M → E → Prop)
    (G : (M → Option (Pend M W E D)) → Sys M W E D P → Sys M W E D P → Prop) :
    SSys M W E D P → Prop
  | init : SReach fwd G ⟨init Ω, fun _ => none⟩
  | step {x x' : SSys M W E D P} : SReach fwd G x → SStep Ω fwd G x x' → SReach fwd G x'

end Defs

/-! ## The fixed rule: the split run is an atomic run -/

section Fixed
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E] {Ω : World M W E D P}
  {fwd : Sys M W E D P → M → E → Prop}
  {G : (M → Option (Pend M W E D)) → Sys M W E D P → Sys M W E D P → Prop}

/-- The only steps that change a device's epoch, replica or vector are its
commits, deliveries into it, its following, its issuing, and its pairing. -/
theorem frozen_or {s s' : Sys M W E D P} (hst : Step Ω fwd s s') (i : M) :
    (s'.ep i = s.ep i ∧ s'.rep i = s.rep i ∧ s'.vec i = s.vec i) ∨ Touches Ω s s' i := by
  cases hst with
  | @commit m w =>
    by_cases h : m = i
    · subst h; exact Or.inr (Or.inl ⟨w, rfl⟩)
    · have h' : i ≠ m := fun e => h e.symm
      left; simp [mk, Function.update_of_ne h']
  | @bmake m w =>
    by_cases h : m = i
    · subst h; exact Or.inr (Or.inl ⟨w, rfl⟩)
    · have h' : i ≠ m := fun e => h e.symm
      left; simp [mk, Function.update_of_ne h']
  | @sync a b f S Vs =>
    by_cases h : a = i
    · subst h; exact Or.inr (Or.inr (Or.inl ⟨S, Vs, rfl⟩))
    · have h' : i ≠ a := fun e => h e.symm
      left; simp [recv, Function.update_of_ne h']
  | @forward x y o S Vs =>
    by_cases h : y = i
    · subst h; exact Or.inr (Or.inr (Or.inl ⟨S, Vs, rfl⟩))
    · have h' : i ≠ y := fun e => h e.symm
      left; simp [recv, Function.update_of_ne h']
  | @issue j e L R =>
    by_cases h : j = i
    · subst h; exact Or.inr (Or.inr (Or.inr (Or.inr (Or.inl ⟨e, L, R, rfl⟩))))
    · have h' : i ≠ j := fun e => h e.symm
      left; simp [issueS, Function.update_of_ne h']
  | @follow m f d =>
    by_cases h : m = i
    · subst h; exact Or.inr (Or.inr (Or.inr (Or.inl ⟨f, rfl⟩)))
    · have h' : i ≠ m := fun e => h e.symm
      left; simp [followS, Function.update_of_ne h']
  | @admit j p d =>
    left; simp [admitS]
  | @pair j p =>
    by_cases h : p = i
    · subst h; exact Or.inr (Or.inr (Or.inr (Or.inr (Or.inr ⟨j, rfl⟩))))
    · have h' : i ≠ p := fun e => h e.symm
      left; simp [pairS, Function.update_of_ne h']

/-- The fixed rule freezes the issuer between the cut and the switch. -/
theorem hold_frozen {p : M → Option (Pend M W E D)} {s s' : Sys M W E D P}
    (hst : Step Ω fwd s s') (h : Hold Ω p s s') : Frozen p s s' := fun i q hq =>
  (frozen_or hst i).resolve_right (h i q hq)

/-- **Simulation.** If the gate keeps issuers with a pending issue frozen, every
reachable state of the split system is a reachable state of the atomic system
(`Epochs.Reach`), and a pending issue's cut, replica and epoch are still the
issuer's current vector, replica and epoch. -/
theorem SReach.sim (hG : ∀ p s s', Step Ω fwd s s' → G p s s' → Frozen p s s') {x : SSys M W E D P}
    (hr : SReach Ω fwd G x) :
    Reach Ω fwd x.sys ∧ ∀ i q, x.pend i = some q →
      q.cut = x.sys.vec i ∧ q.rep0 = x.sys.rep i ∧ q.ep0 = x.sys.ep i := by
  induction hr with
  | init => exact ⟨Reach.init, fun _ _ h => by cases h⟩
  | step hr hst ih =>
    obtain ⟨hR, hP⟩ := ih
    cases hst with
    | step hs hg =>
      refine ⟨Reach.step hR hs, fun i q hq => ?_⟩
      obtain ⟨h1, h2, h3⟩ := hG _ _ _ hs hg i q hq
      obtain ⟨c1, c2, c3⟩ := hP i q hq
      exact ⟨c1.trans h3.symm, c2.trans h2.symm, c3.trans h1.symm⟩
    | @begin s p i e L R hb hn =>
      refine ⟨hR, fun j q hq => ?_⟩
      dsimp only at hq hP ⊢
      by_cases hj : j = i
      · subst hj; simp at hq; subst hq; exact ⟨rfl, rfl, rfl⟩
      · rw [Function.update_of_ne hj] at hq; exact hP j q hq
    | @commit s p i q hq hb hn heg hnum hiL hL hR' hdisj hset =>
      obtain ⟨hc, -, -⟩ := hP i q hq
      refine ⟨?_, fun j q' hq' => ?_⟩
      · show Reach Ω fwd (issueAt s i q.e q.L q.R q.cut)
        rw [hc, issueAt_vec]
        exact Reach.step hR (Step.issue hb hn heg hnum hiL hL hR' hdisj
          (fun d hd => hc ▸ hset d hd))
      · dsimp only at hq' hP ⊢
        by_cases hj : j = i
        · subst hj; simp at hq'
        · rw [Function.update_of_ne hj] at hq'
          obtain ⟨c1, c2, c3⟩ := hP j q' hq'
          exact ⟨c1, c2, by simp [issueAt, Function.update_of_ne hj, c3]⟩

/-- At the switch the document is exactly the atomic one: its cut is the
issuer's vector now, and its base (the replica now) is the replica at the cut. -/
theorem commit_is_issue (hG : ∀ p s s', Step Ω fwd s s' → G p s s' → Frozen p s s') {x : SSys M W E D P}
    (hr : SReach Ω fwd G x) {i : M} {q : Pend M W E D} (hq : x.pend i = some q) :
    issueAt x.sys i q.e q.L q.R q.cut = issueS x.sys i q.e q.L q.R ∧ x.sys.rep i = q.rep0 := by
  obtain ⟨c1, c2, -⟩ := (hr.sim hG).2 i q hq
  exact ⟨by rw [c1, issueAt_vec], c2.symm⟩

/-- `HAdm` for the split system under the fixed rule: every write an honest
replica holds passes its own epoch's guard. -/
theorem split_hadm (h0 : ¬ Ω.lax0) (hG : ∀ p s s', Step Ω fwd s s' → G p s s' → Frozen p s s')
    {x : SSys M W E D P} (hr : SReach Ω fwd G x) : HAdm Ω x.sys :=
  fun m hm w hw => never_screened h0 (hr.sim hG).1 hm rfl w hw

/-- **No screening within an epoch, for the split system under the fixed
rule**: two honest devices in the same epoch never refuse each other's data. -/
theorem split_never_screened (h0 : ¬ Ω.lax0) (hG : ∀ p s s', Step Ω fwd s s' → G p s s' → Frozen p s s')
    {x : SSys M W E D P} (hr : SReach Ω fwd G x) {a b : M} (hb : b ∉ Ω.bad)
    (hab : x.sys.ep a = x.sys.ep b) : ∀ w ∈ x.sys.rep b, Adm Ω x.sys (x.sys.ep a) w :=
  never_screened h0 (hr.sim hG).1 hb hab

/-- The same for the code's rule `Hold` itself. -/
theorem hold_never_screened (h0 : ¬ Ω.lax0) {x : SSys M W E D P}
    (hr : SReach Ω fwd (Hold Ω) x) {a b : M}
    (hb : b ∉ Ω.bad) (hab : x.sys.ep a = x.sys.ep b) :
    ∀ w ∈ x.sys.rep b, Adm Ω x.sys (x.sys.ep a) w :=
  split_never_screened h0 (fun _ _ _ hs h => hold_frozen hs h) hr hb hab

/-- **R2 (no forwarding) for the split system under the fixed rule.** -/
theorem split_r2_exclusion
    {G : (M → Option (Pend M W E D)) → Sys M W E D P → Sys M W E D P → Prop}
    (hG : ∀ p s s', Step Ω (fun _ _ _ => False) s s' → G p s s' → Frozen p s s') {x : SSys M W E D P}
    (hr : SReach Ω (fun _ _ _ => False) G x) {e' : E} {d0 : Doc M W E D}
    (hd0 : x.sys.doc e' = some d0) (hbad : Ω.bad ⊆ d0.removed) {m : M}
    (hm : Under x.sys.doc e' (x.sys.ep m)) {w : W} (hw : w ∈ x.sys.rep m) :
    (Ω.wauth w ∈ d0.removed → w ∈ d0.base) ∧ ¬ Post Ω d0 w ∧
      ∀ p ∈ Ω.pairs w, Ω.pauth p ∈ d0.removed → BaseP Ω d0 p ∨ Ω.ptime p < d0.time :=
  r2_exclusion (hr.sim hG).1 hd0 hbad hm hw

/-- **R2 with forwarding** for the split system under the fixed rule (same
hypotheses (HB), (HL), (HC) as `Epochs.r2_guard`). -/
theorem split_r2_guard
    {G : (M → Option (Pend M W E D)) → Sys M W E D P → Sys M W E D P → Prop}
    (hG : ∀ p s s', Step Ω (fun s y o => Under s.doc o (s.ep y)) s s' → G p s s' → Frozen p s s') {x : SSys M W E D P}
    (hr : SReach Ω (fun s y o => Under s.doc o (s.ep y)) G x) {e' : E} {d0 : Doc M W E D}
    (hd0 : x.sys.doc e' = some d0) (hbad : Ω.bad ⊆ d0.removed)
    (hL : Ω.lax0 → ∀ w, Ω.wauth w ∈ d0.removed → Ω.lab w ≤ Ω.num d0.frm)
    (hC : ∀ w, d0.time ≤ Ω.wtime w → Ω.dot w ∉ d0.cut) {m : M}
    (hm : Under x.sys.doc e' (x.sys.ep m)) {w : W} (hw : w ∈ x.sys.rep m) :
    ¬ Post Ω d0 w ∧
      ∀ p ∈ Ω.pairs w, Ω.pauth p ∈ d0.removed → BaseP Ω d0 p ∨ Ω.ptime p < d0.time :=
  r2_guard (hr.sim hG).1 hd0 hbad hL hC hm hw

end Fixed

/-! ## Counterexamples: the unrestricted split (today's desktop code)

Devices are numbers: 0 the issuer, 1 a member that follows the rekey, 2 a
member still in epoch 0 (in the field: a follower of the previous rekey
writing its device entry and member record). Epoch 0 is genesis, epoch 1 the
new one. Writes have dot = their number and label 0 (epoch 0); write 7 is the
issuer's, write 8 is device 2's. Nobody is hostile and epoch 0 screens tomb
tags (`¬ lax0`): the refusal is entirely the split's doing. -/

namespace Cex

open SyncModel.Epochs.Cex (num1)

def wS : World ℕ ℕ ℕ ℕ ℕ where
  g := 0
  num := num1
  num_g := rfl
  m0 := {0, 1, 2}
  bad := ∅
  dot := id
  lab := fun _ => 0
  tomb := fun _ => False
  wauth := fun w => if w = 8 then 2 else 0
  wtime := fun _ => 0
  pairs := fun _ => ∅
  pauth := fun _ => 0
  ptime := fun _ => 0
  tomb_pairs := fun _ h => h.elim
  pairs_time := fun _ _ h => absurd h (Set.notMem_empty _)
  lax0 := False

/-- The pending issue of device 0 begun in the initial state: epoch 1, members
{0, 1}, nobody removed, cut ∅. -/
def q0 : Pend ℕ ℕ ℕ ℕ := ⟨1, {0, 1}, ∅, ∅, ∅, 0⟩

/-- The document device 0 issues: from epoch 0, cut `c`, base `b`, held `h`. -/
def dk (c b : Set ℕ) (h : ℕ → Set ℕ) (t : ℕ) : Doc ℕ ℕ ℕ ℕ := ⟨0, 0, {0, 1}, ∅, c, b, h, t⟩

def G0 : (ℕ → Option (Pend ℕ ℕ ℕ ℕ)) → Sys ℕ ℕ ℕ ℕ ℕ → Sys ℕ ℕ ℕ ℕ ℕ → Prop :=
  fun _ _ _ => True

/-- The document's guard refuses an epoch-0 write whose dot is not under its cut. -/
theorem refuses {s : Sys ℕ ℕ ℕ ℕ ℕ} {h : ℕ → Set ℕ} (hdoc : s.doc = Function.update (fun _ => none) 1
    (some (dk ∅ {7} h 1))) (w : ℕ) : ¬ Adm wS s 1 w := by
  rintro (⟨h, _⟩ | h | ⟨_, c, d, _, hd, _, hw⟩)
  · exact h
  · simp [wS, num1] at h
  · rw [hdoc] at hd
    by_cases hc : c = 1
    · subst hc; simp at hd; subst hd; simp [dk] at hw
    · simp [Function.update_of_ne hc] at hd

/-! ### The issuer commits between the cut and the switch -/

def x1 : SSys ℕ ℕ ℕ ℕ ℕ := ⟨init wS, Function.update (fun _ => none) 0 (some q0)⟩
def x2 : SSys ℕ ℕ ℕ ℕ ℕ := ⟨mk wS (init wS) 0 7, x1.pend⟩
def x3 : SSys ℕ ℕ ℕ ℕ ℕ := ⟨issueAt x2.sys 0 1 {0, 1} ∅ ∅, Function.update x1.pend 0 none⟩
def x4 : SSys ℕ ℕ ℕ ℕ ℕ := ⟨followS x3.sys 1 1, x3.pend⟩

theorem x3_doc : x3.sys.doc = Function.update (fun _ => none) 1 (some (dk ∅ {7} x2.sys.rep 1)) := by
  funext f; simp [x3, x2, issueAt, mk, init, dk, wS]

/-- **Today's bug, local write.** Device 0 begins an issue (cut ∅), commits
write 7 (an epoch-0 write, dot 7 not under the cut), then switches; device 1
follows. Both honest devices are in epoch 1, the issuer holds write 7, and
device 1's guard refuses it: the conclusion of `never_screened` fails. The
document's base holds a write whose dot is not under its cut (`Amb.doc_base`
fails). -/
theorem commit_between :
    SReach wS (fun _ _ _ => False) G0 x4 ∧ ¬ wS.lax0 ∧ 0 ∉ wS.bad ∧ 1 ∉ wS.bad ∧
    x4.sys.ep 0 = 1 ∧ x4.sys.ep 1 = 1 ∧ 7 ∈ x4.sys.rep 0 ∧ ¬ Adm wS x4.sys (x4.sys.ep 1) 7 ∧
    x4.sys.doc 1 = some (dk ∅ {7} x2.sys.rep 1) ∧ 7 ∈ (dk ∅ {7} x2.sys.rep 1).base ∧ wS.dot 7 ∉ (dk ∅ {7} x2.sys.rep 1).cut := by
  have hd3 : x3.sys.doc 1 = some (dk ∅ {7} x2.sys.rep 1) := by rw [x3_doc]; simp
  refine ⟨?_, fun h => h, by simp [wS], by simp [wS], by simp [x4, followS, x3, issueAt],
    by simp [x4, followS], by simp [x4, followS, x3, issueAt, x2, mk],
    ?_, by simpa [x4, followS] using hd3, by simp [dk], by simp [dk, wS]⟩
  · refine SReach.step (x := x3) (SReach.step (x := x2) (SReach.step (x := x1)
      (SReach.step SReach.init ?_) ?_) ?_) ?_
    · exact SStep.begin (s := init wS) (p := fun _ => none) (e := 1) (L := {0, 1}) (R := ∅)
        (by simp [wS]) rfl
    · refine SStep.step (Step.commit (by simp [wS]) (Or.inl ⟨rfl, by simp [wS]⟩)
        (by simp [wS]) (by simp [wS, init]) (by simp [wS, init, num1]) (by simp [wS, init])
        (by intro p hp; simp [wS] at hp)) trivial
    · refine SStep.commit (q := q0) (by simp [x1]) (by simp [wS])
        (by simp [mk, init, q0]) (by simp [wS, q0]) (by simp [wS, q0, mk, init, num1])
        (by simp [q0]) ?_ (by simp [q0]) (by simp [q0]) (by intro d hd; simp [mk, init] at hd)
      intro x hx; left; simp [q0] at hx; simp [mk, init, wS]; omega
    · exact SStep.step (Step.follow (d := dk ∅ {7} x2.sys.rep 1) hd3
        (Or.inr (Or.inl ⟨_, hd3, by simp [dk]⟩))) trivial
  · have : x4.sys.ep 1 = 1 := by simp [x4, followS]
    rw [this]
    exact refuses (by simpa [x4, followS] using x3_doc) 7

/-! ### The issuer receives between the cut and the switch -/

def y1 : SSys ℕ ℕ ℕ ℕ ℕ := ⟨mk wS (init wS) 2 8, fun _ => none⟩
def y2 : SSys ℕ ℕ ℕ ℕ ℕ := ⟨y1.sys, Function.update (fun _ => none) 0 (some q0)⟩
def y3 : SSys ℕ ℕ ℕ ℕ ℕ := ⟨recv wS y1.sys 0 {8} ∅, y2.pend⟩
def y4 : SSys ℕ ℕ ℕ ℕ ℕ := ⟨issueAt y3.sys 0 1 {0, 1} ∅ ∅, Function.update y2.pend 0 none⟩
def y5 : SSys ℕ ℕ ℕ ℕ ℕ := ⟨followS y4.sys 1 1, y4.pend⟩

theorem y4_doc : y4.sys.doc = Function.update (fun _ => none) 1 (some (dk ∅ {8} y3.sys.rep 1)) := by
  funext f; simp [y4, y3, y1, issueAt, recv, mk, init, dk, wS]

theorem refuses8 {s : Sys ℕ ℕ ℕ ℕ ℕ} {h : ℕ → Set ℕ} (hdoc : s.doc = Function.update (fun _ => none) 1
    (some (dk ∅ {8} h 1))) (w : ℕ) : ¬ Adm wS s 1 w := by
  rintro (⟨h, _⟩ | h | ⟨_, c, d, _, hd, _, hw⟩)
  · exact h
  · simp [wS, num1] at h
  · rw [hdoc] at hd
    by_cases hc : c = 1
    · subst hc; simp at hd; subst hd; simp [dk] at hw
    · simp [Function.update_of_ne hc] at hd

/-- **Today's bug, sync.** Device 2 commits write 8 in epoch 0; device 0 begins
an issue (cut ∅); the sync engine delivers write 8 into device 0 (it passes
epoch 0's guard); device 0 switches; device 1 follows. Device 1's guard
refuses device 0's write 8: `never_screened`'s conclusion fails. -/
theorem recv_between :
    SReach wS (fun _ _ _ => False) G0 y5 ∧ ¬ wS.lax0 ∧ 0 ∉ wS.bad ∧ 1 ∉ wS.bad ∧
    y5.sys.ep 0 = 1 ∧ y5.sys.ep 1 = 1 ∧ 8 ∈ y5.sys.rep 0 ∧ ¬ Adm wS y5.sys (y5.sys.ep 1) 8 ∧
    y5.sys.doc 1 = some (dk ∅ {8} y3.sys.rep 1) ∧ 8 ∈ (dk ∅ {8} y3.sys.rep 1).base ∧ wS.dot 8 ∉ (dk ∅ {8} y3.sys.rep 1).cut := by
  have hd4 : y4.sys.doc 1 = some (dk ∅ {8} y3.sys.rep 1) := by rw [y4_doc]; simp
  refine ⟨?_, fun h => h, by simp [wS], by simp [wS], by simp [y5, followS, y4, issueAt],
    by simp [y5, followS], by simp [y5, followS, y4, issueAt, y3, recv, y1, mk, init, wS],
    ?_, by simpa [y5, followS] using hd4, by simp [dk], by simp [dk, wS]⟩
  · refine SReach.step (x := y4) (SReach.step (x := y3) (SReach.step (x := y2)
      (SReach.step (x := y1) (SReach.step SReach.init ?_) ?_) ?_) ?_) ?_
    · refine SStep.step (Step.commit (by simp [wS]) (Or.inl ⟨rfl, by simp [wS]⟩)
        (by simp [wS]) (by simp [wS, init]) (by simp [wS, init, num1]) (by simp [wS, init])
        (by intro p hp; simp [wS] at hp)) trivial
    · exact SStep.begin (s := y1.sys) (p := fun _ => none) (e := 1) (L := {0, 1}) (R := ∅)
        (by simp [wS]) rfl
    · refine SStep.step (Step.sync (f := 0) (a := 0) (b := 2)
        ⟨Or.inl (by simp [y1, mk, init, wS]), Or.inl ⟨rfl, by simp [wS]⟩⟩
        ⟨Or.inl (by simp [y1, mk, init, wS]), Or.inl ⟨rfl, by simp [wS]⟩⟩
        (by simp [y1, mk]) (fun _ w hw => Or.inr (Or.inl (by simp [wS, num1])))) trivial
    · refine SStep.commit (q := q0) (by simp [y2]) (by simp [wS])
        (by simp [recv, y1, mk, init, q0]) (by simp [wS, q0])
        (by simp [wS, q0, recv, y1, mk, init, num1])
        (by simp [q0]) ?_ (by simp [q0]) (by simp [q0])
        (by intro d hd; simp [recv, y1, mk, init] at hd)
      intro x hx; left; simp [q0] at hx; simp [recv, y1, mk, init, wS]; omega
    · exact SStep.step (Step.follow (d := dk ∅ {8} y3.sys.rep 1) hd4
        (Or.inr (Or.inl ⟨_, hd4, by simp [dk]⟩))) trivial
  · have : y5.sys.ep 1 = 1 := by simp [y5, followS]
    rw [this]
    exact refuses8 (by simpa [y5, followS] using y4_doc) 8

end Cex

end SyncModel.EpochIssueSplit
