import SyncModel.Tree
import Mathlib.Order.WellFounded
import Mathlib.Logic.Relation
import Mathlib.Data.Finset.Max

/-!
# The loop of `Tree::build` (`core/src/merge.rs`) computes `tree` (V4)

`Tree.lean` defines the shown folder tree declaratively (`tree`: the stored
parent after the dangling rule, and on every cycle the folder with the largest
`(parent stamp, id)` lifted to the top) and proves its properties. This file
models the code's traversal itself and proves that it computes exactly `tree`.

The code (after the dangling rule fills `parent` with `eff`):

```text
for start in merged.keys():            -- `todo`
    path = []; cur = Some(start)
    while let Some(c) = cur:
        match state[c]:
            done    => break                                   -- `seen`
            on path => i = position of c in path               -- `cut`
                       cut = max_by (stamp, id) of path[i..]
                       lifted.push(cut); parent[cut] = None; break
            _       => state[c] = on path; path.push(c)        -- `push`
                       cur = parent[c]
    -- (cur = None ends the while: `top`)
    for p in path: state[p] = done
```

The model is a transition system (`Step`), one constructor per branch; the
`for p in path` marking is folded into the three ways the walk ends. `cut`
takes any index `j` with `path[j] = c` (the code takes the first; there is only
one, the path has no repeats) and any `m` of `path[j..]` that is largest by
`key` (`key` is injective, so this is exactly `max_by`). `todo` is any list of
exactly the existing folders (the code's is sorted; the results hold for every
order).

Results:
- `reach_inv`: the loop invariants (`Inv`) hold in every reachable state,
  among them: `par` is `eff` with exactly the folders in `lifted` cut; every
  cut folder is `Lifted`; every `done` folder reaches the top along `par`; the
  path is a walk along `par` from the start; a folder is `on` iff on the path.
- `step_mu`: every step decreases `mu`, so the loop terminates (at most
  `mu (init T l)` steps); `progress`: a reachable state that is not final has
  a step (the `unwrap`s of the code do not fail: `position` finds `c`, the
  `max_by` is over a non-empty slice, `parent[c]` exists).
- `build_terminates`: from the initial state some final state is reached.
- `build_tree`: in every reachable final state, `par = tree T` and the
  `lifted` list holds exactly the `Lifted` folders, each once.
- Corollaries through `Tree.lean`: `build_no_cycle`, `build_reaches_top`,
  `build_order_free` (two orders of visiting give the same tree).
-/

set_option linter.unusedSectionVars false

namespace SyncModel.TreeBuild

open SyncModel.Tree

variable {I S : Type} [LinearOrder S] [LinearOrder I]

/-- The code's `state`: absent, `1` (on the path), `2` (done). -/
inductive Mk
  | fresh
  | on
  | done
  deriving DecidableEq

/-- Between two starts (`idle`), or inside the `while` for start `s0` with the
path so far and `cur`. -/
inductive Ph (I : Type) where
  | idle
  | walk (s0 : I) (path : List I) (cur : Option I)

structure St (I : Type) where
  todo : List I
  ph : Ph I
  par : I → Option I
  mark : I → Mk
  lifted : List I

/-- `for p in path: state[p] = done`. -/
def finishMk (mk : I → Mk) (path : List I) : I → Mk :=
  fun x => if x ∈ path then .done else mk x

/-- `parent[cut] = None`. -/
def cutPar (par : I → Option I) (m : I) : I → Option I :=
  fun x => if x = m then none else par x

inductive Step (T : Input I S) : St I → St I → Prop
  | next {s : St I} {a : I} {rest : List I} :
      s.ph = .idle → s.todo = a :: rest →
      Step T s { s with todo := rest, ph := .walk a [] (some a) }
  | top {s : St I} {s0 : I} {path : List I} :
      s.ph = .walk s0 path none →
      Step T s { s with ph := .idle, mark := finishMk s.mark path }
  | seen {s : St I} {s0 c : I} {path : List I} :
      s.ph = .walk s0 path (some c) → s.mark c = .done →
      Step T s { s with ph := .idle, mark := finishMk s.mark path }
  | cut {s : St I} {s0 c m : I} {path : List I} (j : ℕ) (hj : j < path.length) :
      s.ph = .walk s0 path (some c) → s.mark c = .on → path[j]'hj = c →
      m ∈ path.drop j → (∀ y ∈ path.drop j, key T y ≤ key T m) →
      Step T s { s with ph := .idle, mark := finishMk s.mark path, par := cutPar s.par m,
                        lifted := m :: s.lifted }
  | push {s : St I} {s0 c : I} {path : List I} :
      s.ph = .walk s0 path (some c) → s.mark c = .fresh →
      Step T s { s with ph := .walk s0 (path ++ [c]) (s.par c),
                        mark := Function.update s.mark c .on }

/-- Before the loop: `parent` after the dangling rule, nothing marked. -/
def init (T : Input I S) (l : List I) : St I :=
  { todo := l, ph := .idle, par := eff T, mark := fun _ => .fresh, lifted := [] }

inductive Reach (T : Input I S) (l : List I) : St I → Prop
  | init : Reach T l (init T l)
  | step {s s' : St I} : Reach T l s → Step T s s' → Reach T l s'

def Final (s : St I) : Prop := s.todo = [] ∧ s.ph = .idle

/-! ## Facts about walks -/

theorem iter_succ' (p : I → Option I) (n : ℕ) (x : I) :
    iter p (n + 1) x = (p x).bind (iter p n) := by
  rw [Nat.add_comm, iter_add, iter_one]

theorem iter_mono {p q : I → Option I} (hpq : ∀ x y, p x = some y → q x = some y) :
    ∀ {n : ℕ} {x y : I}, iter p n x = some y → iter q n x = some y
  | 0, _, _, h => h
  | n + 1, x, y, h => by
    simp only [iter] at h ⊢
    cases hz : iter p n x with
    | none => rw [hz] at h; exact absurd h (by simp)
    | some z =>
      rw [hz] at h
      rw [iter_mono hpq hz]
      exact hpq _ _ h

theorem iter_none_mono {p q : I → Option I} (hpq : ∀ x y, p x = some y → q x = some y)
    {n : ℕ} {x : I} (h : iter q n x = none) : iter p n x = none := by
  cases hp : iter p n x with
  | none => rfl
  | some y => rw [iter_mono hpq hp] at h; exact absurd h (by simp)

theorem iter_mem {p : I → Option I} {fs : Finset I} (hp : ∀ x y, p x = some y → y ∈ fs)
    {x : I} (hx : x ∈ fs) : ∀ {n : ℕ} {y : I}, iter p n x = some y → y ∈ fs
  | 0, _, h => by simp [iter] at h; exact h ▸ hx
  | n + 1, y, h => by
    simp only [iter] at h
    cases hz : iter p n x with
    | none => rw [hz] at h; exact absurd h (by simp)
    | some z => rw [hz] at h; exact hp _ _ h

/-- Cutting a folder that `x` reaches makes `x` reach the top. -/
theorem reach_cut {p : I → Option I} {m : I} :
    ∀ {n : ℕ} {x : I}, iter p n x = some m → ∃ k, iter (cutPar p m) k x = none
  | 0, x, h => by
    simp [iter] at h
    exact ⟨1, by simp [iter, cutPar, h]⟩
  | n + 1, x, h => by
    by_cases hx : x = m
    · exact ⟨1, by simp [iter, cutPar, hx]⟩
    · rw [iter_succ'] at h
      cases hpx : p x with
      | none => rw [hpx] at h; exact absurd h (by simp)
      | some x' =>
        rw [hpx] at h
        obtain ⟨k, hk⟩ := reach_cut (n := n) h
        refine ⟨k + 1, ?_⟩
        rw [iter_succ']
        simp [cutPar, hx, hpx, hk]

theorem cutPar_le (p : I → Option I) (m : I) :
    ∀ x y, cutPar p m x = some y → p x = some y := by
  intro x y h
  unfold cutPar at h
  split at h
  · exact absurd h (by simp)
  · exact h

/-- From a point of the path, the walk continues to `cur`. -/
theorem chain_tail {p : I → Option I} {s0 : I} {path : List I}
    (hch : ∀ i (h : i < path.length), iter p i s0 = some path[i]) {i : ℕ} (hi : i < path.length) :
    iter p (path.length - i) path[i] = iter p path.length s0 := by
  conv_rhs => rw [← Nat.add_sub_cancel' (le_of_lt hi), iter_add, hch i hi]
  rfl

/-- The loop closed by `c = path[j]`: it is a cycle of `par`, every iterate of
`c` is in `path[j..]`, and every folder of `path[j..]` is an iterate of `c`. -/
theorem cyc_facts {p : I → Option I} {s0 c : I} {path : List I}
    (hch : ∀ i (h : i < path.length), iter p i s0 = some path[i])
    (hcur : iter p path.length s0 = some c) {j : ℕ} (hj : j < path.length) (hc : path[j] = c) :
    iter p (path.length - j) c = some c ∧
    (∀ r, ∃ y ∈ path.drop j, iter p r c = some y) ∧
    (∀ m ∈ path.drop j, ∃ t, iter p t c = some m) := by
  have hjc : iter p j s0 = some c := hc ▸ hch j hj
  have shift : ∀ t, iter p (j + t) s0 = iter p t c := by
    intro t; rw [iter_add, hjc]; rfl
  have hcyc : iter p (path.length - j) c = some c := by
    rw [← shift, Nat.add_sub_cancel' (le_of_lt hj), hcur]
  have hL : 0 < path.length - j := by omega
  refine ⟨hcyc, fun r => ?_, fun m hm => ?_⟩
  · have hr : r % (path.length - j) < path.length - j := Nat.mod_lt _ hL
    have hb : j + r % (path.length - j) < path.length := by omega
    refine ⟨path[j + r % (path.length - j)], ?_, ?_⟩
    · rw [List.mem_iff_getElem]
      exact ⟨r % (path.length - j), by simp; omega, by simp⟩
    · rw [iter_mod hcyc, ← shift]
      exact hch _ hb
  · obtain ⟨t, ht, rfl⟩ := List.mem_iff_getElem.1 hm
    simp only [List.length_drop] at ht
    refine ⟨t, ?_⟩
    rw [← shift, hch _ (by omega)]
    simp

/-! ## The loop invariants -/

structure Inv (T : Input I S) (s : St I) : Prop where
  par : ∀ x, s.par x = if x ∈ s.lifted then none else eff T x
  lifted : ∀ x ∈ s.lifted, Lifted T x
  nodup : s.lifted.Nodup
  todo : ∀ x ∈ s.todo, x ∈ T.fs
  done : ∀ x, s.mark x = .done → ∃ n, iter s.par n x = none
  idle : s.ph = .idle → ∀ x, s.mark x ≠ .on
  walk : ∀ s0 path cur, s.ph = .walk s0 path cur →
    (∀ x, s.mark x = .on ↔ x ∈ path) ∧ s0 ∈ T.fs ∧
    (∀ i (h : i < path.length), iter s.par i s0 = some path[i]) ∧
    cur = iter s.par path.length s0
  cover : ∀ x ∈ T.fs, x ∈ s.todo ∨ s.mark x = .done ∨ ∃ path cur, s.ph = .walk x path cur

theorem Inv.par_le {T : Input I S} {s : St I} (h : Inv T s) :
    ∀ x y, s.par x = some y → eff T x = some y := by
  intro x y hxy
  rw [h.par x] at hxy
  split at hxy
  · exact absurd hxy (by simp)
  · exact hxy

theorem Inv.par_mem {T : Input I S} {s : St I} (h : Inv T s) :
    ∀ x y, s.par x = some y → y ∈ T.fs :=
  fun x y hxy => eff_mem (h.par_le x y hxy)

theorem inv_init (T : Input I S) {l : List I} (hl : ∀ x, x ∈ l ↔ x ∈ T.fs) : Inv T (init T l) where
  par := by intro x; simp [init]
  lifted := by simp [init]
  nodup := by simp [init]
  todo := by intro x hx; exact (hl x).1 hx
  done := by intro x h; simp [init] at h
  idle := by intro _ x; simp [init]
  walk := by intro s0 path cur h; simp [init] at h
  cover := by intro x hx; exact Or.inl ((hl x).2 hx)

/-- The walk's start is done after the walk ends. -/
theorem finish_start {T : Input I S} {s : St I} {s0 : I} {path : List I} {cur : Option I}
    (h : Inv T s) (hph : s.ph = .walk s0 path cur) (hne : path = [] → s.mark s0 = .done) :
    finishMk s.mark path s0 = .done := by
  obtain ⟨_, _, hch, _⟩ := h.walk _ _ _ hph
  unfold finishMk
  cases path with
  | nil => simp [hne rfl]
  | cons a rest =>
    have h0 := hch 0 (by simp)
    simp [iter] at h0
    simp [h0]

/-- Ending the walk: the shared part of `top`, `seen` and `cut`. `par'` is the
new parent map, given as at most `par` and making every path folder reach the
top. -/
theorem inv_finish {T : Input I S} {s : St I} {s0 : I} {path : List I} {cur : Option I}
    (h : Inv T s) (hph : s.ph = .walk s0 path cur) (par' : I → Option I) (lifted' : List I)
    (hpar : ∀ x, par' x = if x ∈ lifted' then none else eff T x)
    (hlift : ∀ x ∈ lifted', Lifted T x) (hnd : lifted'.Nodup)
    (hle : ∀ x y, par' x = some y → s.par x = some y)
    (hpath : ∀ x ∈ path, ∃ n, iter par' n x = none)
    (hs0 : path = [] → s.mark s0 = .done) :
    Inv T { s with ph := .idle, mark := finishMk s.mark path, par := par', lifted := lifted' } := by
  obtain ⟨hon, _, _, _⟩ := h.walk _ _ _ hph
  refine ⟨hpar, hlift, hnd, h.todo, ?_, ?_, ?_, ?_⟩
  · intro x hx
    simp only [finishMk] at hx
    by_cases hxp : x ∈ path
    · exact hpath x hxp
    · simp [hxp] at hx
      obtain ⟨n, hn⟩ := h.done x hx
      exact ⟨n, iter_none_mono hle hn⟩
  · intro _ x hx
    simp only [finishMk] at hx
    by_cases hxp : x ∈ path
    · simp [hxp] at hx
    · simp [hxp] at hx
      exact hxp ((hon x).1 hx)
  · intro _ _ _ hw; simp at hw
  · intro x hx
    rcases h.cover x hx with ht | hd | ⟨p', c', hw⟩
    · exact Or.inl ht
    · refine Or.inr (Or.inl ?_)
      simp only [finishMk]; split <;> simp_all
    · rw [hph] at hw
      cases hw
      exact Or.inr (Or.inl (finish_start h hph hs0))

theorem Step.inv {T : Input I S} {s s' : St I} (h : Inv T s) (hs : Step T s s') : Inv T s' := by
  cases hs with
  | next hph htodo =>
    refine ⟨h.par, h.lifted, h.nodup, ?_, h.done, ?_, ?_, ?_⟩
    · intro x hx; exact h.todo x (by simp [htodo, hx])
    · intro hw; simp at hw
    · intro s0 path cur hw
      simp at hw
      obtain ⟨rfl, rfl, rfl⟩ := hw
      refine ⟨fun x => ?_, h.todo _ (by simp [htodo]), by simp, rfl⟩
      simp only [List.not_mem_nil, iff_false]
      exact h.idle hph x
    · intro x hx
      rcases h.cover x hx with ht | hd | ⟨p', c', hw⟩
      · rw [htodo] at ht
        rcases List.mem_cons.1 ht with rfl | hr
        · exact Or.inr (Or.inr ⟨[], some x, rfl⟩)
        · exact Or.inl hr
      · exact Or.inr (Or.inl hd)
      · rw [hph] at hw; cases hw
  | @top s0 path hph =>
    obtain ⟨_, _, hch, hcur⟩ := h.walk _ _ _ hph
    refine inv_finish h hph s.par s.lifted h.par h.lifted h.nodup (fun _ _ e => e) ?_ ?_
    · intro x hx
      obtain ⟨i, hi, rfl⟩ := List.mem_iff_getElem.1 hx
      exact ⟨_, (chain_tail hch hi).trans hcur.symm⟩
    · intro hp; subst hp; simp [iter] at hcur
  | @seen s0 c path hph hmk =>
    obtain ⟨_, _, hch, hcur⟩ := h.walk _ _ _ hph
    refine inv_finish h hph s.par s.lifted h.par h.lifted h.nodup (fun _ _ e => e) ?_ ?_
    · intro x hx
      obtain ⟨i, hi, rfl⟩ := List.mem_iff_getElem.1 hx
      obtain ⟨n, hn⟩ := h.done _ hmk
      refine ⟨path.length - i + n, ?_⟩
      rw [iter_add, chain_tail hch hi, ← hcur]
      exact hn
    · intro hp; subst hp; simp [iter] at hcur; subst hcur; exact hmk
  | @cut s0 c m path j hj hph hmk hjc hm hmax =>
    obtain ⟨hon, _, hch, hcur⟩ := h.walk _ _ _ hph
    obtain ⟨hcyc, hall, hmc⟩ := cyc_facts hch hcur.symm hj hjc
    have hL : 0 < path.length - j := by omega
    obtain ⟨t, ht⟩ := hmc m hm
    have hmcyc : iter s.par (path.length - j) m = some m := (orbit_cycle hL hcyc ht).1
    have hle := h.par_le
    have hlifted : Lifted T m := by
      refine ⟨⟨_, hL, iter_mono hle hmcyc⟩, fun y ⟨i, hi⟩ => ?_⟩
      have e : iter (eff T) (t + i) c = some y := by
        rw [iter_add, iter_mono hle ht]; exact hi
      obtain ⟨y', hy'm, hy'⟩ := hall (t + i)
      rw [iter_mono hle hy'] at e
      cases e
      exact hmax _ hy'm
    have hnot : m ∉ s.lifted := by
      intro hml
      obtain ⟨w, hw⟩ := iter_some_of_le hmcyc (show 1 ≤ path.length - j by omega)
      rw [iter_one, h.par m] at hw
      simp [hml] at hw
    refine inv_finish h hph (cutPar s.par m) (m :: s.lifted) ?_ ?_ ?_ (cutPar_le _ _) ?_ ?_
    · intro x
      by_cases hx : x = m
      · simp [cutPar, hx]
      · simp [cutPar, hx, h.par x]
    · intro x hx
      rcases List.mem_cons.1 hx with rfl | hx
      · exact hlifted
      · exact h.lifted x hx
    · exact List.nodup_cons.2 ⟨hnot, h.nodup⟩
    · intro x hx
      obtain ⟨i, hi, rfl⟩ := List.mem_iff_getElem.1 hx
      apply reach_cut (n := path.length - i + t)
      rw [iter_add, chain_tail hch hi, ← hcur]
      exact ht
    · intro hp; subst hp; simp at hj
  | @push s0 c path hph hmk =>
    obtain ⟨hon, hs0, hch, hcur⟩ := h.walk _ _ _ hph
    refine ⟨h.par, h.lifted, h.nodup, h.todo, ?_, ?_, ?_, ?_⟩
    · intro x hx
      by_cases hxc : x = c
      · subst hxc; simp at hx
      · simp only [Function.update_of_ne hxc] at hx
        exact h.done x hx
    · intro hw; simp at hw
    · intro s0' path' cur' hw
      simp at hw
      obtain ⟨rfl, rfl, rfl⟩ := hw
      refine ⟨fun x => ?_, hs0, fun i hi => ?_, ?_⟩
      · by_cases hxc : x = c
        · subst hxc; simp
        · simp only [Function.update_of_ne hxc, hon x]
          simp [hxc]
      · simp only [List.length_append, List.length_singleton] at hi
        rcases Nat.lt_or_ge i path.length with hlt | hge
        · rw [List.getElem_append_left hlt]; exact hch i hlt
        · have hi' : i = path.length := by omega
          subst hi'
          simp [← hcur]
      · simp only [List.length_append, List.length_singleton]
        simp only [iter, ← hcur]
        rfl
    · intro x hx
      rcases h.cover x hx with ht | hd | ⟨p', c', hw⟩
      · exact Or.inl ht
      · by_cases hxc : x = c
        · subst hxc; rw [hmk] at hd; cases hd
        · exact Or.inr (Or.inl (by simp only [Function.update_of_ne hxc]; exact hd))
      · rw [hph] at hw; cases hw
        exact Or.inr (Or.inr ⟨_, _, rfl⟩)

theorem reach_inv {T : Input I S} {l : List I} (hl : ∀ x, x ∈ l ↔ x ∈ T.fs) {s : St I}
    (hr : Reach T l s) : Inv T s := by
  induction hr with
  | init => exact inv_init T hl
  | step _ hs ih => exact hs.inv ih

/-! ## Termination and progress -/

def freshN (T : Input I S) (s : St I) : ℕ := (T.fs.filter (fun x => s.mark x = .fresh)).card

def phN : Ph I → ℕ
  | .idle => 0
  | .walk .. => 1

/-- The loop's measure: starts left, folders not yet visited, and the phase. -/
def mu (T : Input I S) (s : St I) : ℕ :=
  s.todo.length * (2 * T.fs.card + 2) + 2 * freshN T s + phN s.ph

theorem freshN_finish {T : Input I S} {s : St I} {s0 : I} {path : List I} {cur : Option I}
    (h : Inv T s) (hph : s.ph = .walk s0 path cur) :
    (T.fs.filter (fun x => finishMk s.mark path x = .fresh)) =
      T.fs.filter (fun x => s.mark x = .fresh) := by
  obtain ⟨hon, _, _, _⟩ := h.walk _ _ _ hph
  apply Finset.filter_congr
  intro x _
  unfold finishMk
  by_cases hxp : x ∈ path
  · simp [hxp, (hon x).2 hxp]
  · simp [hxp]

theorem step_mu {T : Input I S} {s s' : St I} (h : Inv T s) (hs : Step T s s') :
    mu T s' < mu T s := by
  cases hs with
  | next hph htodo =>
    simp only [mu, freshN, htodo, hph, phN, List.length_cons, Nat.add_mul, one_mul]
    omega
  | @top s0 path hph =>
    simp only [mu, freshN, freshN_finish h hph, hph, phN]
    omega
  | seen hph _ =>
    simp only [mu, freshN, freshN_finish h hph, hph, phN]
    omega
  | cut _ _ hph =>
    simp only [mu, freshN, freshN_finish h hph, hph, phN]
    omega
  | @push s0 c path hph hmk =>
    obtain ⟨_, hs0, _, hcur⟩ := h.walk _ _ _ hph
    have hc : c ∈ T.fs := iter_mem h.par_mem hs0 hcur.symm
    have hlt : (T.fs.filter (fun x => Function.update s.mark c Mk.on x = .fresh)).card <
        (T.fs.filter (fun x => s.mark x = .fresh)).card := by
      apply Finset.card_lt_card
      rw [Finset.ssubset_iff_of_subset]
      · exact ⟨c, by simp [hc, hmk], by simp⟩
      · intro x hx
        simp only [Finset.mem_filter] at hx ⊢
        by_cases hxc : x = c
        · subst hxc; simp at hx
        · rw [Function.update_of_ne hxc] at hx; exact hx
    simp only [mu, freshN, hph, phN]
    omega

theorem progress {T : Input I S} {s : St I} (h : Inv T s) (hf : ¬ Final s) :
    ∃ s', Step T s s' := by
  cases hph : s.ph with
  | idle =>
    cases htodo : s.todo with
    | nil => exact absurd ⟨htodo, hph⟩ hf
    | cons a rest => exact ⟨_, Step.next hph htodo⟩
  | walk s0 path cur =>
    cases cur with
    | none => exact ⟨_, Step.top hph⟩
    | some c =>
      cases hmk : s.mark c with
      | fresh => exact ⟨_, Step.push hph hmk⟩
      | done => exact ⟨_, Step.seen hph hmk⟩
      | on =>
        obtain ⟨hon, _, _, _⟩ := h.walk _ _ _ hph
        obtain ⟨j, hj, hjc⟩ := List.mem_iff_getElem.1 ((hon c).1 hmk)
        have hne : (path.drop j).toFinset.Nonempty :=
          ⟨c, by
            rw [List.mem_toFinset, List.mem_iff_getElem]
            exact ⟨0, by simp; omega, by simp [hjc]⟩⟩
        obtain ⟨m, hm, hmax⟩ := Finset.exists_max_image _ (key T) hne
        exact ⟨_, Step.cut j hj hph hmk hjc (List.mem_toFinset.1 hm)
          (fun y hy => hmax y (List.mem_toFinset.2 hy))⟩

/-- The loop ends: from every reachable state a final state is reached. -/
theorem reach_final {T : Input I S} {l : List I} (hl : ∀ x, x ∈ l ↔ x ∈ T.fs) :
    ∀ (n : ℕ) (s : St I), mu T s = n → Reach T l s →
      ∃ s', Relation.ReflTransGen (Step T) s s' ∧ Reach T l s' ∧ Final s' := by
  intro n
  induction n using Nat.strong_induction_on with
  | _ n ih =>
    intro s hn hr
    by_cases hf : Final s
    · exact ⟨s, Relation.ReflTransGen.refl, hr, hf⟩
    · have hinv := reach_inv hl hr
      obtain ⟨s', hs⟩ := progress hinv hf
      obtain ⟨s'', h1, h2, h3⟩ := ih _ (hn ▸ step_mu hinv hs) s' rfl (Reach.step hr hs)
      exact ⟨s'', Relation.ReflTransGen.head hs h1, h2, h3⟩

theorem build_terminates (T : Input I S) {l : List I} (hl : ∀ x, x ∈ l ↔ x ∈ T.fs) :
    ∃ s, Reach T l s ∧ Final s := by
  obtain ⟨s, _, h2, h3⟩ := reach_final hl _ (init T l) rfl Reach.init
  exact ⟨s, h2, h3⟩

/-- A bound on the number of steps of any run. -/
theorem steps_bound {T : Input I S} {l : List I} (hl : ∀ x, x ∈ l ↔ x ∈ T.fs) :
    ∀ {s s' : St I}, Reach T l s → Relation.ReflTransGen (Step T) s s' → mu T s' ≤ mu T s := by
  intro s s' hr hss
  induction hss with
  | refl => exact le_refl _
  | @tail b c hab hbc ih =>
    have hrb : Reach T l b := by
      clear ih hbc
      induction hab with
      | refl => exact hr
      | tail _ hs ih2 => exact Reach.step ih2 hs
    exact le_trans (le_of_lt (step_mu (reach_inv hl hrb) hbc)) ih

/-! ## The result is `tree` -/

theorem cycle_mem {T : Input I S} {x : I} (h : OnCycle (eff T) x) : x ∈ T.fs := by
  obtain ⟨n, hn, hc⟩ := h
  obtain ⟨n', rfl⟩ : ∃ n', n = n' + 1 := ⟨n - 1, by omega⟩
  simp only [iter] at hc
  cases hz : iter (eff T) n' x with
  | none => rw [hz] at hc; exact absurd hc (by simp)
  | some z => rw [hz] at hc; exact eff_mem hc

theorem lifted_iff {T : Input I S} {s : St I} (h : Inv T s)
    (hall : ∀ x ∈ T.fs, s.mark x = .done) (x : I) : x ∈ s.lifted ↔ Lifted T x := by
  refine ⟨h.lifted x, fun hx => ?_⟩
  by_contra hxl
  obtain ⟨n, hn, hc⟩ := hx.1
  have hsome : ∀ k, ∃ z, iter (eff T) k x = some z := by
    intro k
    rw [iter_mod hc]
    exact iter_some_of_le hc (le_of_lt (Nat.mod_lt _ hn))
  have heq : ∀ k, iter s.par k x = iter (eff T) k x := by
    intro k
    induction k with
    | zero => rfl
    | succ k ih =>
      simp only [iter, ih]
      obtain ⟨z, hz⟩ := hsome k
      rw [hz]
      have hzl : z ∉ s.lifted := by
        intro hzl
        exact hxl (lifted_unique hx (h.lifted z hzl) ⟨k, hz⟩ ▸ hzl)
      simp [h.par z, hzl]
  obtain ⟨k, hk⟩ := h.done x (hall x (cycle_mem hx.1))
  obtain ⟨z, hz⟩ := hsome k
  rw [heq, hz] at hk
  exact absurd hk (by simp)

/-- **V4 for the code's loop.** When `Tree::build`'s loop has ended, the parent
map it shows is `tree T`, and `lifted` lists exactly the folders the cycle rule
lifts, each once. -/
theorem build_tree {T : Input I S} {l : List I} (hl : ∀ x, x ∈ l ↔ x ∈ T.fs) {s : St I}
    (hr : Reach T l s) (hf : Final s) :
    s.par = tree T ∧ (∀ x, x ∈ s.lifted ↔ Lifted T x) ∧ s.lifted.Nodup := by
  have h := reach_inv hl hr
  have hall : ∀ x ∈ T.fs, s.mark x = .done := by
    intro x hx
    rcases h.cover x hx with ht | hd | ⟨_, _, hw⟩
    · rw [hf.1] at ht; simp at ht
    · exact hd
    · rw [hf.2] at hw; cases hw
  have hli := lifted_iff h hall
  refine ⟨?_, hli, h.nodup⟩
  funext x
  rw [h.par x]
  unfold tree
  by_cases hx : Lifted T x
  · simp [hx, (hli x).2 hx]
  · have : x ∉ s.lifted := fun hm => hx ((hli x).1 hm)
    simp [hx, this]

/-- The loop's tree has no cycle. -/
theorem build_no_cycle {T : Input I S} {l : List I} (hl : ∀ x, x ∈ l ↔ x ∈ T.fs) {s : St I}
    (hr : Reach T l s) (hf : Final s) (x : I) : ¬ OnCycle s.par x := by
  rw [(build_tree hl hr hf).1]
  exact no_cycle T x

/-- From every folder the loop's tree reaches the top within `|folders|` steps. -/
theorem build_reaches_top {T : Input I S} {l : List I} (hl : ∀ x, x ∈ l ↔ x ∈ T.fs) {s : St I}
    (hr : Reach T l s) (hf : Final s) {x : I} (hx : x ∈ T.fs) :
    ∃ n ≤ T.fs.card, iter s.par n x = none := by
  rw [(build_tree hl hr hf).1]
  exact reaches_top T hx

/-- The visiting order does not matter: two runs over the same folders, in any
two orders, end with the same tree and the same lifted folders. -/
theorem build_order_free {T : Input I S} {l l' : List I} (hl : ∀ x, x ∈ l ↔ x ∈ T.fs)
    (hl' : ∀ x, x ∈ l' ↔ x ∈ T.fs) {s s' : St I}
    (hr : Reach T l s) (hf : Final s) (hr' : Reach T l' s') (hf' : Final s') :
    s.par = s'.par ∧ ∀ x, x ∈ s.lifted ↔ x ∈ s'.lifted := by
  obtain ⟨h1, h2, _⟩ := build_tree hl hr hf
  obtain ⟨h1', h2', _⟩ := build_tree hl' hr' hf'
  exact ⟨h1.trans h1'.symm, fun x => (h2 x).trans (h2' x).symm⟩

end SyncModel.TreeBuild
