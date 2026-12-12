import SyncModel.Store

/-!
# The two delta checks are needed

`Reach.delta` applies a delta only when `f ≤ a.V` (else `Error::Gap`) and
`b.H ≤ f` (else `Error::NeedFull`). Without either, two replicas can end with
equal vectors and different versions: the examples below are small concrete
executions (one device `true` writing, the other replica receiving) where
dropping one check breaks `converge`. They also show the model is not
vacuous: these are real runs of `Reach`.
-/

namespace SyncModel

/-- Device `true` puts `(true, 0)` on record `()`, then deletes the record. -/
def evDel : Dot Bool → Event Bool Unit
  | ⟨true, 1⟩ => ⟨(), false, fun j => if j then 1 else 0⟩
  | _ => ⟨(), true, vzero⟩

/-- Without `b.H ≤ f`: the deleting tomb was pruned, the delta is empty, and
the receiver keeps the deleted version while its vector says it saw the delete. -/
theorem needFull_needed : ∃ (a b : State Bool) (f : VC Bool),
    Reach evDel a ∧ Reach evDel b ∧ vle f a.V ∧ ¬ vle b.H f ∧
    (delta evDel a b f).V = b.V ∧ (delta evDel a b f).vers ≠ b.vers := by
  let b1 := commit evDel init true () true
  have hb1 : Reach evDel b1 := Reach.commit Reach.init rfl
  have hV1 : b1.V = fun j => if j then 1 else 0 := by
    funext j; cases j <;> rfl
  let b2 := commit evDel b1 true () false
  have hb2 : Reach evDel b2 := Reach.commit hb1 (by rw [hV1]; rfl)
  have ht : (⟨true, 1⟩ : Dot Bool) ∈ b2.tombs := Or.inr ⟨by rw [hV1]; rfl, rfl⟩
  let b3 := prune b2 ⟨true, 1⟩
  have hb3 : Reach evDel b3 := Reach.prune hb2 ht
  let a1 := full evDel init b1
  have ha1 : Reach evDel a1 := Reach.full Reach.init hb1
  have hx : (⟨true, 0⟩ : Dot Bool) ∈ a1.vers :=
    Or.inr ⟨trivial, Or.inr (Or.inr ⟨⟨Or.inr ⟨rfl, rfl⟩, Or.inr (Nat.lt_irrefl 0)⟩,
      fun h => h, Nat.lt_irrefl 0⟩)⟩
  have hb3vers : b3.vers = ∅ := by
    ext x
    simp only [b3, b2, prune, commit, Set.mem_ofPred_eq, ne_eq, not_true_eq_false, and_false,
      Bool.false_eq_true, or_self, Set.mem_empty_iff_false]
  have hb3tombs : b3.tombs = ∅ := by
    ext x
    simp only [b3, b2, b1, prune, commit, init, Set.mem_ofPred_eq, Set.mem_empty_iff_false,
      ne_eq, not_true_eq_false, and_false, false_or, iff_false, not_and]
    intro h1 h3
    exact h3 (h1.1.trans (by simp [vzero]))
  refine ⟨a1, b3, a1.V, ha1, hb3, vle_refl _, ?_, ?_, ?_⟩
  · intro h
    have := h true
    simp only [b3, prune, raiseOver, Function.update_self, a1, full, merge, vjoin, init,
      vzero] at this
    rw [hV1] at this
    simp at this
  · funext j
    cases j <;> rfl
  · intro h
    have : (⟨true, 0⟩ : Dot Bool) ∈ (delta evDel a1 b3 a1.V).vers := by
      refine Or.inl ⟨hx, ?_⟩
      rintro ⟨y, hy, _, _⟩
      rw [hb3vers, hb3tombs] at hy
      simp at hy
    rw [h, hb3vers] at this
    exact this

/-- Device `true` puts `(true, 0)` on record `false`, then `(true, 1)` on record `true`. -/
def evTwo : Dot Bool → Event Bool Bool
  | ⟨true, 1⟩ => ⟨true, true, fun j => if j then 1 else 0⟩
  | _ => ⟨false, true, vzero⟩

/-- Without `f ≤ a.V`: a delta made for a vector the receiver does not have
(its earlier delta was lost) skips record `false`, yet the receiver's vector
then claims it. -/
theorem gap_needed : ∃ (a b : State Bool) (f : VC Bool),
    Reach evTwo a ∧ Reach evTwo b ∧ ¬ vle f a.V ∧ vle b.H f ∧
    (delta evTwo a b f).V = b.V ∧ (delta evTwo a b f).vers ≠ b.vers := by
  let b1 := commit evTwo init true false true
  have hb1 : Reach evTwo b1 := Reach.commit Reach.init rfl
  have hV1 : b1.V = fun j => if j then 1 else 0 := by
    funext j; cases j <;> rfl
  let b2 := commit evTwo b1 true true true
  have hb2 : Reach evTwo b2 := Reach.commit hb1 (by rw [hV1]; rfl)
  have hx : (⟨true, 0⟩ : Dot Bool) ∈ b2.vers :=
    Or.inl ⟨Or.inr ⟨rfl, rfl⟩, by simp [evTwo]⟩
  have hheld : ∀ y, (y ∈ b2.vers ∨ y ∈ b2.tombs) →
      y = (⟨true, 0⟩ : Dot Bool) ∨ y = ⟨true, 1⟩ := by
    rintro y ((⟨(⟨hy, _⟩ | ⟨rfl, _⟩), _⟩ | ⟨rfl, _⟩) | (⟨(⟨hy, _⟩ | ⟨_, hp⟩), _⟩ | ⟨_, hp⟩))
    · exact absurd hy (Set.notMem_empty _)
    · exact Or.inl rfl
    · right; rw [hV1]; rfl
    · exact absurd hy (Set.notMem_empty _)
    · exact absurd hp (by decide)
    · exact absurd hp (by decide)
  refine ⟨init, b2, b1.V, Reach.init, hb2, ?_, fun j => Nat.zero_le _, ?_, ?_⟩
  · intro h
    have := h true
    rw [hV1] at this
    simp [init, vzero] at this
  · funext j
    cases j <;> rfl
  · intro h
    rw [← h] at hx
    rcases hx with ⟨hx, _⟩ | ⟨⟨y, hyh, hy, hyc⟩, _⟩
    · exact hx
    · -- the delta carries record `true` only; `(true, 0)` is on record `false`
      rcases hheld y hyh with rfl | rfl
      · exact hyc (by change 0 < b1.V true; rw [hV1]; decide)
      · simp [evTwo] at hy

end SyncModel
