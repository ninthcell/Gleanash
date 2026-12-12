import Mathlib.Order.Prod.Lex.Basic
import Mathlib.Data.Finset.Card
import Mathlib.Tactic.Linarith

/-!
# The folder tree (`Tree::build` in `core/src/merge.rs`)

Input: the merged folder documents of one replica. What `Tree::build` reads
of them is, per existing folder, its stored `parent` (it may name a deleted
folder) and the stamp of its `parent` field. Ids and stamps are linearly
ordered (strings).

Rules, as the design states them:
- a parent that does not exist is ignored: the folder goes to the top (`eff`);
- each folder has one parent, so every cycle of `eff` is a simple loop; on
  each, the folder with the largest `(parent stamp, id)` goes to the top
  (`Lifted`).

`tree T` is the result, defined declaratively (no traversal order). The
refinement test (`core/tests/vault_model.rs`) checks that the code's
traversal computes exactly this for random folder sets of up to 40 folders
and every parent map of up to 5.

Results (for any number of folders):
- `tree_edge`, `tree_top`: every edge of the tree is a stored edge; a folder is
  at the top only if it had no parent, a missing parent, or was lifted.
- `lifted_on_cycle`, `lifted_exists`, `lifted_unique`: exactly one folder per
  cycle is lifted, and only folders on cycles are.
- `no_cycle`: the tree has no cycle; `reaches_top`: from every existing folder
  the top is reached in at most `|folders|` steps (so `vault_of` terminates).
- `tree_congr`: the tree is a function of the parents and the stamps alone.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Tree

variable {I : Type}

/-- `n` steps up from `x` (`none`: the top was passed). -/
def iter (p : I → Option I) : ℕ → I → Option I
  | 0, x => some x
  | n + 1, x => (iter p n x).bind p

/-- `x` is on a cycle of `p`. -/
def OnCycle (p : I → Option I) (x : I) : Prop := ∃ n, 0 < n ∧ iter p n x = some x

/-- `y` is reached from `x`. -/
def Orbit (p : I → Option I) (x y : I) : Prop := ∃ n, iter p n x = some y

theorem iter_add (p : I → Option I) (a b : ℕ) (x : I) :
    iter p (a + b) x = (iter p a x).bind (iter p b) := by
  induction b with
  | zero => simp [iter]
  | succ b ih =>
    rw [← Nat.add_assoc, iter, ih, Option.bind_assoc]
    rfl

theorem iter_one (p : I → Option I) (x : I) : iter p 1 x = p x := by
  simp [iter]

theorem iter_none {p : I → Option I} {x : I} {i j : ℕ} (h : iter p i x = none) (hij : i ≤ j) :
    iter p j x = none := by
  obtain ⟨k, rfl⟩ := Nat.exists_eq_add_of_le hij
  rw [iter_add, h]; rfl

theorem iter_some_of_le {p : I → Option I} {x z : I} {i n : ℕ} (h : iter p n x = some z)
    (hin : i ≤ n) : ∃ w, iter p i x = some w := by
  cases hi : iter p i x with
  | none => rw [iter_none hi hin] at h; exact absurd h (by simp)
  | some w => exact ⟨w, rfl⟩

theorem iter_period {p : I → Option I} {x : I} {n : ℕ} (h : iter p n x = some x) (k r : ℕ) :
    iter p (n * k + r) x = iter p r x := by
  induction k with
  | zero => simp
  | succ k ih =>
    rw [show n * (k + 1) + r = n + (n * k + r) by rw [Nat.mul_succ]; omega, iter_add, h]
    exact ih

theorem iter_mod {p : I → Option I} {x : I} {n : ℕ} (h : iter p n x = some x) (i : ℕ) :
    iter p i x = iter p (i % n) x := by
  conv_lhs => rw [← Nat.div_add_mod i n]
  exact iter_period h _ _

/-- On a cycle of length `n`, every point reached is reached in fewer than `n` steps. -/
theorem orbit_lt {p : I → Option I} {x y : I} {n : ℕ} (hn : 0 < n) (h : iter p n x = some x)
    (hy : Orbit p x y) : ∃ i < n, iter p i x = some y := by
  obtain ⟨j, hj⟩ := hy
  exact ⟨j % n, Nat.mod_lt _ hn, (iter_mod h j) ▸ hj⟩

/-- Points of a cycle are on it too, and reach back. -/
theorem orbit_cycle {p : I → Option I} {x y : I} {n : ℕ} (hn : 0 < n) (h : iter p n x = some x)
    {i : ℕ} (hi : iter p i x = some y) : iter p n y = some y ∧ Orbit p y x := by
  constructor
  · have e1 : iter p (i + n) x = iter p n y := by rw [iter_add, hi]; rfl
    have e2 : iter p (n + i) x = some y := by rw [iter_add, h]; exact hi
    rw [← e1, Nat.add_comm, e2]
  · refine ⟨n * (i + 1) - i, ?_⟩
    have hle : i ≤ n * (i + 1) := by nlinarith
    have e : iter p (i + (n * (i + 1) - i)) x = iter p (n * (i + 1) - i) y := by
      rw [iter_add, hi]; rfl
    rw [← e, Nat.add_sub_cancel' hle, ← Nat.add_zero (n * (i + 1)), iter_period h]
    rfl

/-- The largest value of `f` on `0 … n`. -/
theorem exists_max_le {α : Type} [LinearOrder α] (f : ℕ → α) (n : ℕ) :
    ∃ i ≤ n, ∀ j ≤ n, f j ≤ f i := by
  induction n with
  | zero => exact ⟨0, le_refl _, fun j hj => by rw [Nat.le_zero.1 hj]⟩
  | succ n ih =>
    obtain ⟨i, hi, hmax⟩ := ih
    by_cases h : f (n + 1) ≤ f i
    · refine ⟨i, Nat.le_succ_of_le hi, fun j hj => ?_⟩
      rcases Nat.lt_or_ge j (n + 1) with hj' | hj'
      · exact hmax j (Nat.lt_succ_iff.1 hj')
      · rw [show j = n + 1 by omega]; exact h
    · refine ⟨n + 1, le_refl _, fun j hj => ?_⟩
      rcases Nat.lt_or_ge j (n + 1) with hj' | hj'
      · exact le_trans (hmax j (Nat.lt_succ_iff.1 hj')) (le_of_lt (lt_of_not_ge h))
      · rw [show j = n + 1 by omega]

/-! ## The rules -/

variable {S : Type} [LinearOrder S] [LinearOrder I]

/-- What `Tree::build` reads: the existing folders, each one's stored parent
and the stamp of its `parent` field. -/
structure Input (I S : Type) where
  fs : Finset I
  par : I → Option I
  st : I → S

/-- The parent after the dangling rule: a missing parent means the top. -/
def eff (T : Input I S) (x : I) : Option I := (T.par x).filter (fun y => decide (y ∈ T.fs))

/-- The order that picks the folder to lift: `parent` stamp, then id. -/
def key (T : Input I S) (x : I) : Lex (S × I) := toLex (T.st x, x)

theorem key_inj {T : Input I S} {x y : I} (h : key T x = key T y) : x = y := by
  unfold key at h
  have := congrArg (fun z => (ofLex z).2) h
  simpa using this

/-- Lifted by the cycle rule: on a cycle, and the largest of it. -/
def Lifted (T : Input I S) (x : I) : Prop :=
  OnCycle (eff T) x ∧ ∀ y, Orbit (eff T) x y → key T y ≤ key T x

open Classical in
/-- The parent shown (`FolderView::parent`). -/
noncomputable def tree (T : Input I S) (x : I) : Option I :=
  if Lifted T x then none else eff T x

theorem eff_mem {T : Input I S} {x y : I} (h : eff T x = some y) : y ∈ T.fs := by
  unfold eff at h
  rw [Option.filter_eq_some_iff] at h
  simpa using h.2

theorem tree_edge {T : Input I S} {x y : I} (h : tree T x = some y) : eff T x = some y := by
  unfold tree at h
  split at h
  · exact absurd h (by simp)
  · exact h

/-- A folder is at the top only if it had no parent, its parent is missing, or
it was lifted by the cycle rule. -/
theorem tree_top {T : Input I S} {x : I} (h : tree T x = none) :
    T.par x = none ∨ (∃ y, T.par x = some y ∧ y ∉ T.fs) ∨ Lifted T x := by
  unfold tree at h
  split at h
  · exact Or.inr (Or.inr ‹_›)
  · unfold eff at h
    cases hp : T.par x with
    | none => exact Or.inl rfl
    | some y =>
      rw [hp] at h
      refine Or.inr (Or.inl ⟨y, rfl, fun hy => ?_⟩)
      simp [Option.filter, hy] at h

theorem lifted_on_cycle {T : Input I S} {x : I} (h : Lifted T x) : OnCycle (eff T) x := h.1

theorem iter_tree_eff {T : Input I S} {x y : I} {i : ℕ} (h : iter (tree T) i x = some y) :
    iter (eff T) i x = some y := by
  induction i generalizing y with
  | zero => exact h
  | succ i ih =>
    simp only [iter] at h ⊢
    cases hz : iter (tree T) i x with
    | none => rw [hz] at h; exact absurd h (by simp)
    | some z =>
      rw [hz] at h
      rw [ih hz]
      exact tree_edge h

/-- The largest point of a cycle is lifted: every cycle has a lifted folder. -/
theorem lifted_of_max {T : Input I S} {x : I} {n : ℕ} (hn : 0 < n) (hc : iter (eff T) n x = some x) :
    ∃ m, Orbit (eff T) x m ∧ Lifted T m := by
  let g : ℕ → I := fun i => (iter (eff T) i x).getD x
  have hg : ∀ i < n, iter (eff T) i x = some (g i) := by
    intro i hi
    obtain ⟨w, hw⟩ := iter_some_of_le hc (le_of_lt hi)
    simp [g, hw]
  obtain ⟨i0, hi0, hmax⟩ := exists_max_le (fun i => key T (g i)) (n - 1)
  have hi0n : i0 < n := by omega
  refine ⟨g i0, ⟨i0, hg i0 hi0n⟩, ?_⟩
  obtain ⟨hcm, _⟩ := orbit_cycle hn hc (hg i0 hi0n)
  refine ⟨⟨n, hn, hcm⟩, fun y hy => ?_⟩
  obtain ⟨j, hj, hjy⟩ := orbit_lt hn hcm hy
  have e : iter (eff T) (i0 + j) x = some y := by rw [iter_add, hg i0 hi0n]; exact hjy
  rw [iter_mod hc] at e
  have hk := hg _ (Nat.mod_lt (i0 + j) hn)
  rw [e] at hk
  cases hk
  exact hmax _ (by have := Nat.mod_lt (i0 + j) hn; omega)

theorem lifted_exists {T : Input I S} {x : I} (h : OnCycle (eff T) x) :
    ∃ m, Orbit (eff T) x m ∧ Lifted T m := by
  obtain ⟨n, hn, hc⟩ := h
  exact lifted_of_max hn hc

/-- At most one folder per cycle is lifted. -/
theorem lifted_unique {T : Input I S} {x y : I} (hx : Lifted T x) (hy : Lifted T y)
    (hxy : Orbit (eff T) x y) : x = y := by
  obtain ⟨⟨n, hn, hc⟩, hxmax⟩ := hx
  obtain ⟨i, hi⟩ := hxy
  have hyx : Orbit (eff T) y x := (orbit_cycle hn hc hi).2
  exact key_inj (le_antisymm (hy.2 x hyx) (hxmax y ⟨i, hi⟩))

/-- The shown tree has no cycle. -/
theorem no_cycle (T : Input I S) (x : I) : ¬ OnCycle (tree T) x := by
  rintro ⟨n, hn, hc⟩
  -- the tree cycle is a cycle of `eff`; its largest folder is lifted, i.e. cut
  have hce : iter (eff T) n x = some x := iter_tree_eff hc
  let g : ℕ → I := fun i => (iter (tree T) i x).getD x
  have hg : ∀ i < n, iter (tree T) i x = some (g i) := by
    intro i hi
    obtain ⟨w, hw⟩ := iter_some_of_le hc (le_of_lt hi)
    simp [g, hw]
  obtain ⟨i0, hi0, hmax⟩ := exists_max_le (fun i => key T (g i)) (n - 1)
  have hi0n : i0 < n := by omega
  set m := g i0
  have hcm : iter (tree T) n m = some m := (orbit_cycle hn hc (hg i0 hi0n)).1
  have hcme : iter (eff T) n m = some m := iter_tree_eff hcm
  have hlift : Lifted T m := by
    refine ⟨⟨n, hn, hcme⟩, fun y hy => ?_⟩
    obtain ⟨j, hj, hjy⟩ := orbit_lt hn hcme hy
    obtain ⟨w, hw⟩ := iter_some_of_le hcm (le_of_lt hj)
    have hwy : iter (eff T) j m = some w := iter_tree_eff hw
    rw [hjy] at hwy; cases hwy
    have e : iter (tree T) (i0 + j) x = some y := by rw [iter_add, hg i0 hi0n]; exact hw
    rw [iter_mod hc] at e
    have hk := hg _ (Nat.mod_lt (i0 + j) hn)
    rw [e] at hk; cases hk
    exact hmax _ (by have := Nat.mod_lt (i0 + j) hn; omega)
  have htop : tree T m = none := by unfold tree; simp [hlift]
  obtain ⟨w, hw⟩ := iter_some_of_le hcm (show 1 ≤ n from hn)
  rw [iter_one, htop] at hw
  exact absurd hw (by simp)

/-- From every existing folder the top is reached in at most `|folders|` steps
(so walking up, as `vault_of` does, terminates). -/
theorem reaches_top (T : Input I S) {x : I} (hx : x ∈ T.fs) :
    ∃ n ≤ T.fs.card, iter (tree T) n x = none := by
  by_contra hno
  push Not at hno
  have hsome : ∀ i ≤ T.fs.card, ∃ w, iter (tree T) i x = some w := by
    intro i hi
    cases h : iter (tree T) i x with
    | none => exact absurd h (hno i hi)
    | some w => exact ⟨w, rfl⟩
  let g : ℕ → I := fun i => (iter (tree T) i x).getD x
  have hg : ∀ i ≤ T.fs.card, iter (tree T) i x = some (g i) := by
    intro i hi
    obtain ⟨w, hw⟩ := hsome i hi
    simp [g, hw]
  have hmem : ∀ i ≤ T.fs.card, g i ∈ T.fs := by
    intro i hi
    cases i with
    | zero => have := hg 0 hi; simp [iter] at this; rw [← this]; exact hx
    | succ i =>
      have h1 := hg (i + 1) hi
      have h0 := hg i (by omega)
      simp only [iter, h0] at h1
      exact eff_mem (tree_edge h1)
  obtain ⟨i, hi, j, hj, hne, heq⟩ := Finset.exists_ne_map_eq_of_card_lt_of_maps_to
    (s := Finset.range (T.fs.card + 1)) (t := T.fs) (f := g) (by simp)
    (fun i hi => hmem i (by simp at hi; omega))
  replace hi : i < T.fs.card + 1 := by simpa using hi
  replace hj : j < T.fs.card + 1 := by simpa using hj
  -- the iterates repeat: a cycle of the tree
  have cyc : ∀ a b, a < b → b ≤ T.fs.card → g a = g b → False := by
    intro a b hab hb hgab
    apply no_cycle T (g a)
    refine ⟨b - a, by omega, ?_⟩
    have e : iter (tree T) (a + (b - a)) x = iter (tree T) (b - a) (g a) := by
      rw [iter_add, hg a (by omega)]; rfl
    rw [← e, Nat.add_sub_cancel' (le_of_lt hab), hg b hb, hgab]
  rcases Nat.lt_or_gt_of_ne hne with h | h
  · exact cyc i j h (by omega) heq
  · exact cyc j i h (by omega) heq.symm

/-- The tree is a function of the effective parents and the stamps alone
(not of the order folders are visited in, nor of the device). -/
theorem tree_congr {T T' : Input I S} (he : eff T = eff T') (hs : T.st = T'.st) :
    tree T = tree T' := by
  have hk : key T = key T' := by funext x; simp [key, hs]
  have hl : Lifted T = Lifted T' := by funext x; simp only [Lifted, he, hk]
  funext x
  unfold tree
  by_cases h : Lifted T x
  · have h' : Lifted T' x := hl ▸ h
    simp [h, h']
  · have h' : ¬ Lifted T' x := hl ▸ h
    simp [h, h', he]

end SyncModel.Tree
