import Mathlib.Order.BoundedOrder.Basic
import Mathlib.Data.List.Basic
import Mathlib.Logic.Function.Basic
import Mathlib.Tactic.Tauto

/-!
# A model of the sibling merge (`core/src/merge.rs`)

The store keeps concurrent versions of a record as siblings
(`SyncModel/Store.lean`); the screen shows their merge. A document here is
what every record kind shares: fields with a value and a stamp (`_h`), and
elements (tags, folder memberships) with an add and a remove stamp
(`AddRem`, `⊥` = never removed / never set). Stamps are HLCs, compared as
strings: any linear order with a least element `⊥` ("" in Rust).

`merge d xs` is `merge_item` / `merge_folder` on the siblings `d :: xs`
sorted by dot: each field takes the value of the first sibling with the
largest stamp (`winner`), stamps and add/remove stamps are joined (`max`).

`Hist H`: every version of one record ever written, starting from any
first version; each write merges some of them (a device's siblings), applies
one op (set a field, add or remove an element) and stamps it with `s`, larger
than every stamp in what it merged (`stamp`: `observe` then `tick`) and used
by no earlier version (HLCs end in the device id and grow on each device).
That last part is the assumption; it holds as long as device ids are unique
(the same one the store model makes for dots).

Results, for any siblings of any history (the policy:
same-field conflicts go to the larger stamp, no manual resolution):
- `shown_is_latest`: a field shows the value of its largest-stamped write.
- `merge_congr`: only the set of siblings matters, not their order.
- `merge_collapse`: joining siblings by an edit changes nothing else.
- `seen_loses`, `write_wins`: a write beats every write it saw.
- `lost_only_to_later`: a write disappears from the screen only behind a
  later-stamped write to the same field; writes to other fields never hide it.
- `present_iff`, `add_lost_only_to_later_remove`,
  `remove_lost_only_to_later_add`: the same for tags and folder membership
  (ties go to the add).
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Merge

/-- A plaintext: field values with stamps, element add/remove stamps. -/
@[ext]
structure Doc (K E V S : Type) where
  val : K → V
  h : K → S
  add : E → S
  rem : E → S

section Merge
variable {K E V S : Type} [LinearOrder S]

/-- `winner`: the first sibling (dot order) with the largest stamp for `k`. -/
def winner (k : K) : Doc K E V S → List (Doc K E V S) → Doc K E V S
  | d, [] => d
  | d, x :: xs => if (winner k x xs).h k ≤ d.h k then d else winner k x xs

/-- The largest `f` over `d :: xs` (`join_stamps`, `join_sets`). -/
def top (f : Doc K E V S → S) : Doc K E V S → List (Doc K E V S) → S
  | d, [] => f d
  | d, x :: xs => max (f d) (top f x xs)

/-- `merge_item` / `merge_folder` of the siblings `d :: xs` (sorted by dot). -/
def merge (d : Doc K E V S) (xs : List (Doc K E V S)) : Doc K E V S where
  val k := (winner k d xs).val k
  h k := top (·.h k) d xs
  add e := top (·.add e) d xs
  rem e := top (·.rem e) d xs

theorem top_ge (f : Doc K E V S → S) (d : Doc K E V S) (xs : List (Doc K E V S))
    {y : Doc K E V S} (hy : y ∈ d :: xs) : f y ≤ top f d xs := by
  induction xs generalizing d with
  | nil =>
    rw [List.mem_singleton] at hy; subst hy; exact le_refl _
  | cons x xs ih =>
    rcases List.mem_cons.1 hy with rfl | hy
    · exact le_max_left _ _
    · exact le_trans (ih x hy) (le_max_right _ _)

theorem top_mem (f : Doc K E V S → S) (d : Doc K E V S) (xs : List (Doc K E V S)) :
    ∃ y ∈ d :: xs, f y = top f d xs := by
  induction xs generalizing d with
  | nil => exact ⟨d, List.mem_singleton_self _, rfl⟩
  | cons x xs ih =>
    obtain ⟨y, hy, hfy⟩ := ih x
    by_cases hle : top f x xs ≤ f d
    · exact ⟨d, List.mem_cons_self .., (max_eq_left hle).symm⟩
    · refine ⟨y, List.mem_cons_of_mem _ hy, ?_⟩
      rw [hfy]; exact (max_eq_right (le_of_lt (lt_of_not_ge hle))).symm

/-- `top` is the largest `f` of the list, whatever the list's order. -/
theorem top_eq {f : Doc K E V S → S} {d : Doc K E V S} {xs : List (Doc K E V S)} {m : S}
    (hle : ∀ y ∈ d :: xs, f y ≤ m) (hex : ∃ y ∈ d :: xs, f y = m) : top f d xs = m := by
  obtain ⟨y, hy, rfl⟩ := hex
  exact le_antisymm (by obtain ⟨z, hz, hfz⟩ := top_mem f d xs; rw [← hfz]; exact hle z hz)
    (top_ge f d xs hy)

theorem winner_mem (k : K) (d : Doc K E V S) (xs : List (Doc K E V S)) :
    winner k d xs ∈ d :: xs := by
  induction xs generalizing d with
  | nil => exact List.mem_singleton_self _
  | cons x xs ih =>
    unfold winner
    split
    · exact List.mem_cons_self ..
    · exact List.mem_cons_of_mem _ (ih x)

theorem winner_top (k : K) (d : Doc K E V S) (xs : List (Doc K E V S)) :
    (winner k d xs).h k = top (·.h k) d xs := by
  induction xs generalizing d with
  | nil => rfl
  | cons x xs ih =>
    unfold winner top
    rw [← ih x]
    split
    · exact (max_eq_left ‹_›).symm
    · exact (max_eq_right (le_of_lt (lt_of_not_ge ‹_›))).symm

/-- The values for a stamp agree across the siblings (true of every history:
`Hist.uniq`). -/
def Uniq (l : List (Doc K E V S)) : Prop :=
  ∀ x ∈ l, ∀ y ∈ l, ∀ k, x.h k = y.h k → x.val k = y.val k

/-- A field shows the value of a sibling holding its largest stamp. -/
theorem merge_val {d : Doc K E V S} {xs : List (Doc K E V S)} (hu : Uniq (d :: xs))
    {y : Doc K E V S} (hy : y ∈ d :: xs) {k : K} (hk : y.h k = (merge d xs).h k) :
    (merge d xs).val k = y.val k :=
  hu _ (winner_mem k d xs) _ hy k ((winner_top k d xs).trans hk.symm)

/-- Only the set of siblings matters: same members, same merge. -/
theorem merge_congr {d d' : Doc K E V S} {xs xs' : List (Doc K E V S)} (hu : Uniq (d :: xs))
    (hm : ∀ y, y ∈ d :: xs ↔ y ∈ d' :: xs') : merge d xs = merge d' xs' := by
  have ht : ∀ f : Doc K E V S → S, top f d xs = top f d' xs' := fun f =>
    top_eq (fun y hy => top_ge f d' xs' ((hm y).1 hy))
      (by obtain ⟨y, hy, h⟩ := top_mem f d' xs'; exact ⟨y, (hm y).2 hy, h⟩)
  ext k
  · show (winner k d xs).val k = (winner k d' xs').val k
    refine hu _ (winner_mem k d xs) _ ((hm _).2 (winner_mem k d' xs')) k ?_
    rw [winner_top, winner_top, ht]
  · exact ht _
  · exact ht _
  · exact ht _

/-- Joining siblings into one (what an edit does before it changes a field)
changes nothing on the screen: `merge (merge s :: t) = merge (s ++ t)`. -/
theorem merge_collapse {s0 : Doc K E V S} {ss t : List (Doc K E V S)}
    (hu : Uniq (s0 :: (ss ++ t))) :
    merge (merge s0 ss) t = merge s0 (ss ++ t) := by
  have memL : ∀ y, y ∈ s0 :: ss → y ∈ s0 :: (ss ++ t) := by
    intro y hy
    rcases List.mem_cons.1 hy with hy | hy
    · rw [hy]; exact List.mem_cons_self ..
    · exact List.mem_cons_of_mem _ (List.mem_append_left _ hy)
  have memT : ∀ y, y ∈ t → y ∈ s0 :: (ss ++ t) :=
    fun y hy => List.mem_cons_of_mem _ (List.mem_append_right _ hy)
  have split : ∀ z, z ∈ s0 :: (ss ++ t) → z ∈ s0 :: ss ∨ z ∈ t := by
    intro z hz
    rcases List.mem_cons.1 hz with hz | hz
    · left; rw [hz]; exact List.mem_cons_self ..
    · rcases List.mem_append.1 hz with hz | hz
      · left; exact List.mem_cons_of_mem _ hz
      · right; exact hz
  -- A joined stamp is the largest over `s ++ t`, whether `s` was joined first or not.
  have hjoin : ∀ f : Doc K E V S → S, f (merge s0 ss) = top f s0 ss →
      top f (merge s0 ss) t = top f s0 (ss ++ t) := by
    intro f hf
    have hM : ∀ y ∈ merge s0 ss :: t, f y ≤ top f s0 (ss ++ t) := by
      intro y hy
      rcases List.mem_cons.1 hy with hy | hy
      · rw [hy, hf]
        obtain ⟨x, hx, hfx⟩ := top_mem f s0 ss
        rw [← hfx]; exact top_ge f s0 (ss ++ t) (memL x hx)
      · exact top_ge f s0 (ss ++ t) (memT y hy)
    apply top_eq hM
    obtain ⟨z, hz, hfz⟩ := top_mem f s0 (ss ++ t)
    rcases split z hz with hz | hz
    · refine ⟨merge s0 ss, List.mem_cons_self .., le_antisymm (hM _ (List.mem_cons_self ..)) ?_⟩
      rw [← hfz, hf]; exact top_ge f s0 ss hz
    · exact ⟨z, List.mem_cons_of_mem _ hz, hfz⟩
  have hh : ∀ k, top (·.h k) (merge s0 ss) t = top (·.h k) s0 (ss ++ t) :=
    fun k => hjoin (·.h k) rfl
  ext k
  · show (winner k (merge s0 ss) t).val k = (winner k s0 (ss ++ t)).val k
    have hwt := winner_top k (merge s0 ss) t
    rcases List.mem_cons.1 (winner_mem k (merge s0 ss) t) with hw | hw
    · -- the joined sibling won: it shows the winner of `s`
      rw [hw]
      show (winner k s0 ss).val k = _
      refine hu _ (memL _ (winner_mem k s0 ss)) _ (winner_mem k s0 (ss ++ t)) k ?_
      rw [winner_top, winner_top, ← hh k, ← hwt, hw]; rfl
    · refine hu _ (memT _ hw) _ (winner_mem k s0 (ss ++ t)) k ?_
      rw [hwt, hh k, winner_top]
  · exact hh k
  · exact hjoin (·.add k) rfl
  · exact hjoin (·.rem k) rfl

end Merge

/-! ## Writes and histories -/

section Hist
variable {K E V S : Type} [LinearOrder S] [OrderBot S] [DecidableEq K] [DecidableEq E]

/-- `AddRem::present`: added, and not removed later (ties go to the add). -/
def present (d : Doc K E V S) (e : E) : Prop := ⊥ < d.add e ∧ d.rem e ≤ d.add e

/-- One user edit: set a field (`set_name`, `set_star`, … `set_parent`), add or
remove an element (`add_tag`, `remove_tag`, `add_folder`, `remove_folder`). -/
inductive Op (K E V : Type)
  | set (k : K) (v : V)
  | add (e : E)
  | rem (e : E)

def apply : Op K E V → Doc K E V S → S → Doc K E V S
  | .set k v, d, s => { d with val := Function.update d.val k v, h := Function.update d.h k s }
  | .add e, d, s => { d with add := Function.update d.add e s }
  | .rem e, d, s => { d with rem := Function.update d.rem e s }

/-- `s` is above every stamp in `d`: what `stamp` (observe `max_stamp`, tick)
gives. -/
def Above (s : S) (d : Doc K E V S) : Prop :=
  (∀ k, d.h k < s) ∧ (∀ e, d.add e < s) ∧ (∀ e, d.rem e < s)

/-- Every version of one record ever written, newest first. -/
inductive Hist : List (Doc K E V S) → Prop
  | init (d0 : Doc K E V S) : Hist [d0]
  | write {H : List (Doc K E V S)} {d : Doc K E V S} {xs : List (Doc K E V S)}
      (op : Op K E V) (s : S) :
      Hist H → (∀ y ∈ d :: xs, y ∈ H) → Above s (merge d xs) →
      (∀ y ∈ H, ∀ k, y.h k ≠ s) → Hist (apply op (merge d xs) s :: H)

omit [OrderBot S] [DecidableEq K] [DecidableEq E] in
theorem merge_pair {d : Doc K E V S} {xs : List (Doc K E V S)} (k : K) :
    ∃ w ∈ d :: xs, w.h k = (merge d xs).h k ∧ w.val k = (merge d xs).val k :=
  ⟨winner k d xs, winner_mem k d xs, winner_top k d xs, rfl⟩

omit [OrderBot S] in
/-- Every field of a new version is either the fresh write or a pair
(stamp, value) of some earlier version. -/
theorem apply_pair {H : List (Doc K E V S)} {d : Doc K E V S} {xs : List (Doc K E V S)}
    (hsub : ∀ y ∈ d :: xs, y ∈ H) (op : Op K E V) (s : S) (k : K) :
    (apply op (merge d xs) s).h k = s ∨
      ∃ w ∈ H, w.h k = (apply op (merge d xs) s).h k ∧
        w.val k = (apply op (merge d xs) s).val k := by
  obtain ⟨w, hw, hh, hv⟩ := merge_pair (d := d) (xs := xs) k
  cases op with
  | set k0 v =>
    by_cases hk : k = k0
    · subst hk; left; simp [apply]
    · right; exact ⟨w, hsub w hw, by simp [apply, hk, hh], by simp [apply, hk, hv]⟩
  | add e => right; exact ⟨w, hsub w hw, hh, hv⟩
  | rem e => right; exact ⟨w, hsub w hw, hh, hv⟩

/-- In every history, a stamp names one value. -/
theorem Hist.uniq {H : List (Doc K E V S)} (hH : Hist H) : Uniq H := by
  induction hH with
  | init d0 =>
    intro x hx y hy k _
    rw [List.mem_singleton] at hx hy; subst hx; subst hy; rfl
  | @write H d xs op s _ hsub _ hfresh ih =>
    set n := apply op (merge d xs) s
    -- `n` against an earlier version `y`
    have side : ∀ y ∈ H, ∀ k, n.h k = y.h k → n.val k = y.val k := by
      intro y hy k hk
      rcases apply_pair hsub op s k with hs | ⟨w, hw, hwh, hwv⟩
      · exact absurd (hs ▸ hk).symm (hfresh y hy k)
      · rw [← hwv]; exact ih w hw y hy k (hwh.trans hk)
    intro x hx y hy k hk
    rcases List.mem_cons.1 hx with rfl | hx <;> rcases List.mem_cons.1 hy with rfl | hy
    · rfl
    · exact side y hy k hk
    · exact (side x hx k hk.symm).symm
    · exact ih x hx y hy k hk

/-! ## What the user sees -/

/-- A field shows the value of its largest-stamped write among the siblings
(last writer wins). -/
theorem shown_is_latest {H : List (Doc K E V S)} (hH : Hist H) {d : Doc K E V S}
    {xs : List (Doc K E V S)} (hsub : ∀ y ∈ d :: xs, y ∈ H) {y : Doc K E V S}
    (hy : y ∈ d :: xs) {k : K} (hmax : ∀ z ∈ d :: xs, z.h k ≤ y.h k) :
    (merge d xs).val k = y.val k :=
  merge_val (fun a ha b hb => hH.uniq a (hsub a ha) b (hsub b hb)) hy
    (top_eq hmax ⟨y, hy, rfl⟩).symm

omit [OrderBot S] [DecidableEq K] [DecidableEq E] in
/-- Every write the writer had merged has a smaller stamp than the new write. -/
theorem seen_loses {d : Doc K E V S} {xs : List (Doc K E V S)} {s : S}
    (habove : Above s (merge d xs)) {y : Doc K E V S} (hy : y ∈ d :: xs) (k : K) :
    y.h k < s :=
  lt_of_le_of_lt (top_ge (·.h k) d xs hy) (habove.1 k)

/-- A write is shown wherever no sibling holds a later write to its field. -/
theorem write_wins {H : List (Doc K E V S)} (hH : Hist H) {d : Doc K E V S}
    {xs : List (Doc K E V S)} (hsub : ∀ y ∈ d :: xs, y ∈ H) {k : K} {v : V} {s : S}
    {n : Doc K E V S} (hn : n ∈ d :: xs) (hnk : n.h k = s) (hnv : n.val k = v)
    (hlater : ∀ z ∈ d :: xs, z.h k ≤ s) : (merge d xs).val k = v := by
  rw [shown_is_latest hH hsub hn (hnk ▸ hlater), hnv]

/-- The policy, exactly: a write to field `k` is hidden only behind a write to
the same field `k` with a larger stamp. Writes to other fields, concurrent or
not, never hide it. -/
theorem lost_only_to_later {H : List (Doc K E V S)} (hH : Hist H) {d : Doc K E V S}
    {xs : List (Doc K E V S)} (hsub : ∀ y ∈ d :: xs, y ∈ H) {k : K} {v : V} {s : S}
    {n : Doc K E V S} (hn : n ∈ d :: xs) (hnk : n.h k = s) (hnv : n.val k = v)
    (hlost : (merge d xs).val k ≠ v) : ∃ z ∈ d :: xs, s < z.h k := by
  by_contra hno
  push Not at hno
  exact hlost (write_wins hH hsub hn hnk hnv hno)

omit [DecidableEq K] [DecidableEq E] in
/-- Tags and folder membership: in iff some add is at least every remove. -/
theorem present_iff {d : Doc K E V S} {xs : List (Doc K E V S)} {e : E} :
    present (merge d xs) e ↔ ⊥ < top (·.add e) d xs ∧ top (·.rem e) d xs ≤ top (·.add e) d xs :=
  Iff.rfl

omit [DecidableEq K] [DecidableEq E] in
/-- An add is undone only by a remove stamped after it. -/
theorem add_lost_only_to_later_remove {d : Doc K E V S} {xs : List (Doc K E V S)} {e : E}
    {s : S} {n : Doc K E V S} (hn : n ∈ d :: xs) (hna : n.add e = s) (hs : ⊥ < s)
    (hout : ¬ present (merge d xs) e) : ∃ z ∈ d :: xs, s < z.rem e := by
  have ha : s ≤ top (·.add e) d xs := hna ▸ top_ge (·.add e) d xs hn
  have hr : top (·.add e) d xs < top (·.rem e) d xs := by
    by_contra hle; push Not at hle
    exact hout ⟨lt_of_lt_of_le hs ha, hle⟩
  obtain ⟨z, hz, hzr⟩ := top_mem (·.rem e) d xs
  exact ⟨z, hz, by rw [show z.rem e = _ from hzr]; exact lt_of_le_of_lt ha hr⟩

omit [DecidableEq K] [DecidableEq E] in
/-- A remove is undone only by an add stamped at or after it (ties: add). -/
theorem remove_lost_only_to_later_add {d : Doc K E V S} {xs : List (Doc K E V S)} {e : E}
    {s : S} {n : Doc K E V S} (hn : n ∈ d :: xs) (hnr : n.rem e = s)
    (hin : present (merge d xs) e) : ∃ z ∈ d :: xs, s ≤ z.add e := by
  obtain ⟨z, hz, hza⟩ := top_mem (·.add e) d xs
  refine ⟨z, hz, ?_⟩
  rw [show z.add e = _ from hza]
  exact le_trans (hnr ▸ top_ge (·.rem e) d xs hn) hin.2

omit [LinearOrder S] [OrderBot S] in
/-- A new write's own field carries its stamp and value. -/
theorem apply_set_self (d : Doc K E V S) (k : K) (v : V) (s : S) :
    (apply (.set k v) d s).h k = s ∧ (apply (.set k v) d s).val k = v := by
  simp [apply]

end Hist

end SyncModel.Merge
