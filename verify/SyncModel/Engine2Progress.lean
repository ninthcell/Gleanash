import SyncModel.Engine2Step
import Mathlib.Algebra.Order.BigOperators.Group.Finset
import Mathlib.Order.Basic

/-!
# Y2 for the current code: the engine makes progress

Setting (`Quiet`): two devices `x`, `y` whose connection is up and stays up,
whose sessions with every other device are down and stay down, and which
commit nothing, rotate nothing and do not stall. Other devices may do
anything among themselves. Every step is then a step of the connection
(`PairLbl`: a delivery between `x` and `y`, a delta timer, serving a
`full_want`, a due listing, an ack after a flush, the end of a hold, a
flush, dropping a tomb) or a step of other devices (`Away`).

- `not_stuck`: in every reachable state with the connection up, either some
  step of the connection is useful (`Busy`) or the two vectors — and so the
  two version sets — are equal.
- `useful_dec`, `quiet_step`: the lexicographic measure `mu` (vector deficit;
  hellos in flight; horizon deficit; due `NeedFull`s; and one weighted sum of
  the full-reconcile pipeline (stale items, round count, stage), the belief
  deficit, and pending deltas/acks/flags) strictly decreases at every useful
  step, and every other allowed step leaves the connection's view unchanged.
- `quiet_progress` (**Y2**): under weak fairness of the connection's steps
  (H6, `Fair`), every quiet execution from a reachable state reaches equal
  vectors (and equal versions).

The bound: the number of useful steps is bounded by the length of a
descending chain of `mu` from the start (`mu_dec` / `LexLt` is
well-founded). Every component is computable from the two devices' state.
-/

namespace SyncModel
namespace Engine2

open Classical
open SyncModel.Engine (Msg pend IsDelta StoreStep MsgOk StOk needed wants chSet chSet_apply
  vle_join_mono pend_append split_app vjoin_zero)
set_option linter.unusedSectionVars false

variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] {ev : Dot Dev → Event Dev Rec}

/-! ## Busy: some step of the connection would do something -/

def BusyN (g : Sys Dev N) (a b : N) : Prop :=
  (g.node a).dur ≠ (g.node a).ctr ∨ (g.node a).dv ≠ (g.node a).st.V ∨ ((g.node a).sess b).held = true ∨
  (((g.node a).sess b).ackOwed = true ∧ Ready ((g.node a).sess b)) ∨ ((g.node a).sess b).owe ≠ [] ∨
  ((g.node a).sess b).listingDue = true ∨
  (Ready ((g.node a).sess b) ∧ ((g.node a).sess b).dirty = true ∧ ((g.node a).sess b).fullOut = none)

def Busy (g : Sys Dev N) (x y : N) : Prop :=
  g.ch x y ≠ [] ∨ g.ch y x ≠ [] ∨ BusyN g x y ∨ BusyN g y x

/-- **No reachable state is stuck.** If the connection `x`–`y` is up and no
step of it is useful, the two vectors are equal (so are the version sets,
`SReach2.converge`). -/
theorem not_stuck {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} (hup : ((g.node x).sess y).up = true)
    (hq : ¬ Busy g x y) : (g.node x).st.V = (g.node y).st.V := by
  simp only [Busy, BusyN, not_or, not_and, ne_eq, not_not, Bool.not_eq_true] at hq
  obtain ⟨hxy, hyx, ⟨d1, v1, h1, a1, o1, l1, t1⟩, ⟨d2, v2, h2, a2, o2, l2, t2⟩⟩ := hq
  have P := hI.pi x y; have Q := hI.pi y x; unfold PI at P Q
  rw [hxy, hyx] at P Q
  have hup' : ((g.node y).sess x).up = true := P.sym ▸ hup
  have hel : ∀ {cab cba : List (Msg Dev)} {sa sb : Sess Dev} {Va Vb nb : VC Dev},
      PIp cab cba sa sb Va Vb nb → cab = [] → sa.up = true → sb.hello = true := by
    intro cab cba sa sb Va Vb nb h hc hu
    by_contra hh; rw [Bool.not_eq_true] at hh
    obtain ⟨v, dg, l, hl⟩ := h.head hu hh; rw [hc] at hl; cases hl
  have hey : ((g.node y).sess x).hello = true := hel P rfl hup
  have hex : ((g.node x).sess y).hello = true := hel Q rfl hup'
  have rx : Ready ((g.node x).sess y) := ⟨hup, hex⟩
  have ry : Ready ((g.node y).sess x) := ⟨hup', hey⟩
  have fin : ∀ {sa sb : Sess Dev} {Va Vb nb : VC Dev}, PIp [] [] sa sb Va Vb nb → sa.owe = [] →
      sb.fullIn = none := by
    intro sa sb Va Vb nb h ho
    by_contra hf; have := h.pipe hf; rw [ho] at this; simp [cnt] at this
  have fiy : ((g.node y).sess x).fullIn = none := fin P o1
  have fix : ((g.node x).sess y).fullIn = none := fin Q o2
  have ax : ((g.node x).sess y).ackOwed = false := by
    cases h : ((g.node x).sess y).ackOwed
    · rfl
    · exact absurd (a1 h) (by simp [rx])
  have ay : ((g.node y).sess x).ackOwed = false := by
    cases h : ((g.node y).sess x).ackOwed
    · rfl
    · exact absurd (a2 h) (by simp [ry])
  have fo : ∀ {sa sb : Sess Dev} {Va Vb nb : VC Dev}, PIp [] [] sa sb Va Vb nb → sa.listingDue = false →
      sb.fullIn = none → sb.ackOwed = false → sa.fullOut = none := by
    intro sa sb Va Vb nb h hl hf ha
    cases e : sa.fullOut with
    | none => rfl
    | some L =>
      rcases h.fo L e with h1 | ⟨-, h2⟩
      · simp [lastL] at h1
      · rcases h2 with ⟨k, hk, -⟩ | h2 | ⟨s, h2, -⟩ | ⟨h2, -⟩
        · simp at hk
        · rw [hl] at h2; cases h2
        · rw [hf] at h2; cases h2
        · rw [ha] at h2; cases h2
  have fox : ((g.node x).sess y).fullOut = none := fo P l1 fiy ay
  have foy : ((g.node y).sess x).fullOut = none := fo Q l2 fix ax
  have dx : ((g.node x).sess y).dirty = false := by
    cases h : ((g.node x).sess y).dirty
    · rfl
    · exact absurd fox (t1 rx h)
  have dy : ((g.node y).sess x).dirty = false := by
    cases h : ((g.node y).sess x).dirty
    · rfl
    · exact absurd foy (t2 ry h)
  have e1 : vle (g.node x).st.V (g.node y).st.V := by
    have := P.bel.1 fox; simp only [pend, vjoin_zero] at this
    exact vle_trans (hI.due x y rx dx) this
  have e2 : vle (g.node y).st.V (g.node x).st.V := by
    have := Q.bel.1 foy; simp only [pend, vjoin_zero] at this
    exact vle_trans (hI.due y x ry dy) this
  exact funext fun j => Nat.le_antisymm (e1 j) (e2 j)

/-! ## The measure -/

section Measure
variable (S : Finset Dev)

/-- `Σ_{j ∈ S} (V j - W j)`, truncated. -/
def dsum (V W : VC Dev) : ℕ := S.sum (fun j => V j - W j)

def isHello : Msg Dev → Bool
  | .hello _ _ => true
  | _ => false

/-- Exchange `a → b` (`b` fetches from `a`'s listing), messages in `a → b`:
a listing (stale = not of `a`'s current vector), an answer (stale = not for
the want `b` would send now, `Wt`). Weights: 6 per stale unit, 4 per round,
the stage. -/
noncomputable def eAB (Va : VC Dev) (Wt : Set (Dot Dev)) : Msg Dev → ℕ
  | .listing s _ => (if s.V = Va then 0 else 12) + 8
  | .data w => (if w = Wt then 0 else 6) + 1
  | .gone => 7
  | _ => 0

/-- Exchange `a → b`, messages in `b → a`: `full_req`, `full_want`. -/
noncomputable def eBA (Wt : Set (Dot Dev)) : Msg Dev → ℕ
  | .fullReq => 10
  | .want w => (if w = Wt then 0 else 6) + 3
  | _ => 0

noncomputable def eO (Wt : Set (Dot Dev)) (w : Set (Dot Dev)) : ℕ := (if w = Wt then 0 else 6) + 2

noncomputable def eF (Va : VC Dev) : Option (State Dev) → ℕ
  | some s => if s.V = Va then 0 else 6
  | none => 0

def mw : Msg Dev → ℕ
  | .delta _ _ => 4
  | .ack _ _ => 1
  | _ => 0

def lsum (f : Msg Dev → ℕ) (l : List (Msg Dev)) : ℕ := (l.map f).sum
def osum (f : Set (Dot Dev) → ℕ) (l : List (Set (Dot Dev))) : ℕ := (l.map f).sum
def bi (b : Bool) (k : ℕ) : ℕ := if b = true then k else 0

/-- The want `b` would send now for a listing of `a`'s current state. -/
def Wt (g : Sys Dev N) (a b : N) : Set (Dot Dev) := wants (g.node b).st (g.node a).st

/-- The full-reconcile pipeline of `b` fetching from `a`. -/
noncomputable def X (g : Sys Dev N) (a b : N) : ℕ :=
  lsum (eAB (g.node a).st.V (Wt g a b)) (g.ch a b) + lsum (eBA (Wt g a b)) (g.ch b a) +
  osum (eO (Wt g a b)) ((g.node a).sess b).owe + bi ((g.node a).sess b).listingDue 9 +
  eF (g.node a).st.V ((g.node b).sess a).fullIn +
  4 * max (cnt (g.ch b a) ((g.node a).sess b).owe (g.ch a b))
    (if ((g.node b).sess a).fullIn = none then 0 else 1)

/-- `a`'s side of the connection: deltas and acks in flight, owed ack,
due delta, hold, own dots not durable, durable vector behind, belief deficit. -/
noncomputable def M (g : Sys Dev N) (a b : N) : ℕ :=
  lsum mw (g.ch a b) + bi ((g.node a).sess b).ackOwed 2 + bi ((g.node a).sess b).dirty 1 +
  bi ((g.node a).sess b).held 1 + (if (g.node a).dur = (g.node a).ctr then 0 else 2) +
  dsum S (g.node a).st.V (g.node a).dv + 4 * dsum S (g.node a).st.V ((g.node a).sess b).opt

noncomputable def nf (g : Sys Dev N) (a b : N) : ℕ :=
  if vle (g.node a).st.H ((g.node a).sess b).opt then 0 else 1

/-- **The measure** of the connection `x`–`y` (lexicographic). -/
noncomputable def mu (U : VC Dev) (g : Sys Dev N) (x y : N) : ℕ × ℕ × ℕ × ℕ × ℕ :=
  (dsum S U (g.node x).st.V + dsum S U (g.node y).st.V,
   (g.ch x y).countP isHello + (g.ch y x).countP isHello,
   dsum S (g.node x).st.V (g.node x).st.H + dsum S (g.node y).st.V (g.node y).st.H,
   nf g x y + nf g y x,
   X g x y + X g y x + M S g x y + M S g y x)

theorem mu_symm (U : VC Dev) (g : Sys Dev N) (x y : N) : mu S U g x y = mu S U g y x := by
  simp only [mu, Prod.mk.injEq]; omega

end Measure

def LexLt (p q : ℕ × ℕ × ℕ × ℕ × ℕ) : Prop :=
  Prod.Lex (· < ·) (Prod.Lex (· < ·) (Prod.Lex (· < ·) (Prod.Lex (· < ·) (· < ·)))) p q

theorem lexLt_wf : WellFounded LexLt :=
  WellFounded.prod_lex wellFounded_lt (WellFounded.prod_lex wellFounded_lt
    (WellFounded.prod_lex wellFounded_lt (WellFounded.prod_lex wellFounded_lt wellFounded_lt)))

theorem lex_of {p q : ℕ × ℕ × ℕ × ℕ × ℕ} (h1 : p.1 ≤ q.1) (h2 : p.1 = q.1 → p.2.1 ≤ q.2.1)
    (h3 : p.1 = q.1 → p.2.1 = q.2.1 → p.2.2.1 ≤ q.2.2.1)
    (h4 : p.1 = q.1 → p.2.1 = q.2.1 → p.2.2.1 = q.2.2.1 → p.2.2.2.1 ≤ q.2.2.2.1)
    (h5 : p.1 = q.1 → p.2.1 = q.2.1 → p.2.2.1 = q.2.2.1 → p.2.2.2.1 = q.2.2.2.1 → p.2.2.2.2 < q.2.2.2.2) :
    LexLt p q := by
  obtain ⟨a1, a2, a3, a4, a5⟩ := p; obtain ⟨b1, b2, b3, b4, b5⟩ := q
  simp only at h1 h2 h3 h4 h5
  unfold LexLt; simp only [Prod.lex_def]
  rcases Nat.lt_or_eq_of_le h1 with e1 | e1
  · exact Or.inl e1
  · right; refine ⟨e1, ?_⟩
    rcases Nat.lt_or_eq_of_le (h2 e1) with e2 | e2
    · exact Or.inl e2
    · right; refine ⟨e2, ?_⟩
      rcases Nat.lt_or_eq_of_le (h3 e1 e2) with e3 | e3
      · exact Or.inl e3
      · right; refine ⟨e3, ?_⟩
        rcases Nat.lt_or_eq_of_le (h4 e1 e2 e3) with e4 | e4
        · exact Or.inl e4
        · exact Or.inr ⟨e4, h5 e1 e2 e3 e4⟩

/-! ## Arithmetic of the pieces -/

section Pieces
variable {S : Finset Dev}

theorem lsum_cons (f : Msg Dev → ℕ) (m : Msg Dev) (l : List (Msg Dev)) :
    lsum f (m :: l) = f m + lsum f l := by simp [lsum]

theorem lsum_append (f : Msg Dev → ℕ) (l1 l2 : List (Msg Dev)) :
    lsum f (l1 ++ l2) = lsum f l1 + lsum f l2 := by simp [lsum]

theorem lsum_nil (f : Msg Dev → ℕ) : lsum f [] = 0 := rfl

theorem lsum_single (f : Msg Dev → ℕ) (m : Msg Dev) : lsum f [m] = f m := by simp [lsum]

theorem osum_append (f : Set (Dot Dev) → ℕ) (l1 l2 : List (Set (Dot Dev))) :
    osum f (l1 ++ l2) = osum f l1 + osum f l2 := by simp [osum]

theorem osum_cons (f : Set (Dot Dev) → ℕ) (w : Set (Dot Dev)) (l : List (Set (Dot Dev))) :
    osum f (w :: l) = f w + osum f l := by simp [osum]

theorem dsum_mono_right {V W W' : VC Dev} (h : vle W W') : dsum S V W' ≤ dsum S V W :=
  Finset.sum_le_sum (fun j _ => Nat.sub_le_sub_left (h j) _)

theorem dsum_mono_left {V V' W : VC Dev} (h : vle V V') : dsum S V W ≤ dsum S V' W :=
  Finset.sum_le_sum (fun j _ => Nat.sub_le_sub_right (h j) _)

theorem dsum_lt_right {V W W' : VC Dev} (h : vle W W') {j : Dev} (hj : j ∈ S) (hl : W j < W' j)
    (hV : W j < V j) : dsum S V W' < dsum S V W :=
  Finset.sum_lt_sum (fun i _ => Nat.sub_le_sub_left (h i) _) ⟨j, hj, by omega⟩

theorem dsum_zero_of {V W : VC Dev} (h : vle V W) : dsum S V W = 0 :=
  Finset.sum_eq_zero (fun j _ => Nat.sub_eq_zero_of_le (h j))

/-- A vector that grows inside the bound `U` (zero outside `S`) lowers the deficit. -/
theorem dsum_grow {U V V' : VC Dev} (hS : ∀ j, j ∉ S → U j = 0) (h : vle V V') (hU : vle V' U)
    (hne : V' ≠ V) : dsum S U V' < dsum S U V := by
  obtain ⟨j, hj⟩ : ∃ j, V' j ≠ V j := by
    by_contra hc; push Not at hc; exact hne (funext hc)
  have hlt : V j < V' j := lt_of_le_of_ne (h j) (Ne.symm hj)
  have hjS : j ∈ S := by
    by_contra hn; have := hS j hn; have := hU j; omega
  exact Finset.sum_lt_sum (fun i _ => Nat.sub_le_sub_left (h i) _) ⟨j, hjS, by have := hU j; omega⟩

/-- A belief that rises strictly where the vector is above it lowers the deficit. -/
theorem dsum_raise {V W W' : VC Dev} (hS : ∀ j, j ∉ S → V j = 0) (h : vle W W') (hW : vle V W')
    (hn : ¬ vle V W) : dsum S V W' < dsum S V W := by
  obtain ⟨j, hj⟩ : ∃ j, W j < V j := by
    by_contra hc; push Not at hc; exact hn hc
  have hjS : j ∈ S := by by_contra hc; have := hS j hc; omega
  exact dsum_lt_right h hjS (by have := hW j; omega) hj

end Pieces

/-! ## The weighted sum, split by message, session and pipeline -/

section Split
variable (S : Finset Dev)

/-- Weight of a message in `a → b`. -/
noncomputable def phi (g : Sys Dev N) (a b : N) (m : Msg Dev) : ℕ :=
  eAB (g.node a).st.V (Wt g a b) m + eBA (Wt g b a) m + mw m

/-- Weight of `a`'s session for `b`. -/
noncomputable def psi (g : Sys Dev N) (a b : N) : ℕ :=
  osum (eO (Wt g a b)) ((g.node a).sess b).owe + bi ((g.node a).sess b).listingDue 9 +
  eF (g.node b).st.V ((g.node a).sess b).fullIn +
  bi ((g.node a).sess b).ackOwed 2 + bi ((g.node a).sess b).dirty 1 + bi ((g.node a).sess b).held 1 +
  (if (g.node a).dur = (g.node a).ctr then 0 else 2) + dsum S (g.node a).st.V (g.node a).dv +
  4 * dsum S (g.node a).st.V ((g.node a).sess b).opt

/-- Rounds of `b`'s fetch from `a` in flight. -/
noncomputable def mx (g : Sys Dev N) (a b : N) : ℕ :=
  max (cnt (g.ch b a) ((g.node a).sess b).owe (g.ch a b)) (if ((g.node b).sess a).fullIn = none then 0 else 1)

theorem lsum_add (f h : Msg Dev → ℕ) (l : List (Msg Dev)) :
    lsum (fun m => f m + h m) l = lsum f l + lsum h l := by
  induction l with
  | nil => rfl
  | cons m l ih => simp only [lsum_cons, ih]; omega

theorem W_split (g : Sys Dev N) (a b : N) :
    X g a b + X g b a + M S g a b + M S g b a =
      lsum (phi g a b) (g.ch a b) + lsum (phi g b a) (g.ch b a) + psi S g a b + psi S g b a +
      4 * mx g a b + 4 * mx g b a := by
  have h1 : lsum (phi g a b) (g.ch a b) = lsum (eAB (g.node a).st.V (Wt g a b)) (g.ch a b) +
      lsum (eBA (Wt g b a)) (g.ch a b) + lsum mw (g.ch a b) := by
    unfold phi; rw [lsum_add, lsum_add]
  have h2 : lsum (phi g b a) (g.ch b a) = lsum (eAB (g.node b).st.V (Wt g b a)) (g.ch b a) +
      lsum (eBA (Wt g a b)) (g.ch b a) + lsum mw (g.ch b a) := by
    unfold phi; rw [lsum_add, lsum_add]
  rw [h1, h2]; unfold X M psi mx; omega

end Split

/-! ## Every delivery on the connection decreases the measure -/

section Deliver
variable {S : Finset Dev} {U : VC Dev}

theorem lex1 {p q : ℕ × ℕ × ℕ × ℕ × ℕ} (h : p.1 < q.1) : LexLt p q := Prod.Lex.left _ _ h
theorem lex2 {p q : ℕ × ℕ × ℕ × ℕ × ℕ} (h1 : p.1 = q.1) (h : p.2.1 < q.2.1) : LexLt p q := by
  obtain ⟨a1, a2⟩ := p; obtain ⟨b1, b2⟩ := q; simp only at h1; subst h1; exact Prod.Lex.right _ (Prod.Lex.left _ _ h)
theorem lex3 {p q : ℕ × ℕ × ℕ × ℕ × ℕ} (h1 : p.1 = q.1) (h2 : p.2.1 = q.2.1) (h : p.2.2.1 < q.2.2.1) :
    LexLt p q := by
  obtain ⟨a1, a2, a3⟩ := p; obtain ⟨b1, b2, b3⟩ := q; simp only at h1 h2; subst h1 h2
  exact Prod.Lex.right _ (Prod.Lex.right _ (Prod.Lex.left _ _ h))
theorem lex45 {p q : ℕ × ℕ × ℕ × ℕ × ℕ} (h1 : p.1 = q.1) (h2 : p.2.1 = q.2.1) (h3 : p.2.2.1 = q.2.2.1)
    (h4 : p.2.2.2.1 ≤ q.2.2.2.1) (h5 : p.2.2.2.1 = q.2.2.2.1 → p.2.2.2.2 < q.2.2.2.2) : LexLt p q := by
  obtain ⟨a1, a2, a3, a4, a5⟩ := p; obtain ⟨b1, b2, b3, b4, b5⟩ := q; simp only at h1 h2 h3 h4 h5
  subst h1 h2 h3
  rcases Nat.lt_or_eq_of_le h4 with e | e
  · exact Prod.Lex.right _ (Prod.Lex.right _ (Prod.Lex.right _ (Prod.Lex.left _ _ e)))
  · subst e; exact Prod.Lex.right _ (Prod.Lex.right _ (Prod.Lex.right _ (Prod.Lex.right _ (h5 rfl))))

/-- The facts a delivery `a → b` is proved from. -/
structure DCtx (ev : Dot Dev → Event Dev Rec) (g : Sys Dev N) (a b : N) (S : Finset Dev) (U : VC Dev) : Prop where
  inv : Inv2 ev g
  hab : a ≠ b
  hS : ∀ j, j ∉ S → U j = 0
  Ua : vle (g.node a).st.V U
  Ub : vle (g.node b).st.V U

theorem put_na {g : Sys Dev N} {a b : N} (hab : a ≠ b) (rest : List (Msg Dev)) (n : Node Dev N)
    (out : List (Msg Dev)) : (put ⟨g.node, chSet g.ch a b rest⟩ b a n out).node a = g.node a := by
  rw [put_node, if_neg hab]
theorem put_nb {g : Sys Dev N} {a b : N} (rest : List (Msg Dev)) (n : Node Dev N)
    (out : List (Msg Dev)) : (put ⟨g.node, chSet g.ch a b rest⟩ b a n out).node b = n := by
  rw [put_node, if_pos rfl]
theorem put_cab {g : Sys Dev N} {a b : N} (hab : a ≠ b) (rest : List (Msg Dev)) (n : Node Dev N)
    (out : List (Msg Dev)) : (put ⟨g.node, chSet g.ch a b rest⟩ b a n out).ch a b = rest := by
  rw [put_ch, if_neg (fun h => hab h.1)]; simp only [chSet_apply, and_self, if_true]
theorem put_cba {g : Sys Dev N} {a b : N} (hab : a ≠ b) (rest : List (Msg Dev)) (n : Node Dev N)
    (out : List (Msg Dev)) : (put ⟨g.node, chSet g.ch a b rest⟩ b a n out).ch b a = g.ch b a ++ out := by
  rw [put_ch, if_pos ⟨rfl, rfl⟩]; simp only [chSet_apply]; rw [if_neg (fun h => hab h.1.symm)]

/-- A delivery `a → b` that leaves `b`'s replica as it was, in terms of the split. -/
theorem deliver_same {g : Sys Dev N} {a b : N} {m : Msg Dev} {rest out : List (Msg Dev)} {n : Node Dev N}
    (hc : DCtx ev g a b S U) (hch : g.ch a b = m :: rest) (hV : n.st.V = (g.node b).st.V)
    (hH : n.st.H = (g.node b).st.H) (hvers : n.st.vers = (g.node b).st.vers)
    (hm : isHello m = false) (hout : out.countP isHello = 0)
    (h4 : nf (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) b a ≤ nf g b a)
    (h5 : nf (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) b a = nf g b a →
      lsum (phi g b a) out + psi S (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) b a +
        4 * mx (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) a b +
        4 * mx (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) b a <
      phi g a b m + psi S g b a + 4 * mx g a b + 4 * mx g b a) :
    LexLt (mu S U (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) a b) (mu S U g a b) := by
  have hab := hc.hab
  set g' := put ⟨g.node, chSet g.ch a b rest⟩ b a n out with hg'
  have na : g'.node a = g.node a := put_na hab rest n out
  have nb : g'.node b = n := put_nb rest n out
  have cab : g'.ch a b = rest := put_cab hab rest n out
  have cba : g'.ch b a = g.ch b a ++ out := put_cba hab rest n out
  have wab : Wt g' a b = Wt g a b := by unfold Wt wants; rw [na, nb, hV]
  have wba : Wt g' b a = Wt g b a := by unfold Wt wants; rw [na, nb, hvers]
  have pab : phi g' a b = phi g a b := by funext k; unfold phi; rw [wab, wba, na]
  have pba : phi g' b a = phi g b a := by funext k; unfold phi; rw [wab, wba, nb, hV]
  have sab : psi S g' a b = psi S g a b := by unfold psi; rw [wab, na, nb, hV]
  have nab : nf g' a b = nf g a b := by unfold nf; rw [na]
  unfold mu
  rw [W_split S g' a b, W_split S g a b, pab, pba, sab, nab, na, nb, cab, cba, hV, hH, hch]
  rw [lsum_cons, lsum_append]
  refine lex45 rfl ?_ rfl (by simp only; omega) (fun e => ?_)
  · simp only [List.countP_cons, List.countP_append, hm, hout]; simp
  · simp only at e ⊢; have := h5 (by omega); omega

theorem put_parts {g : Sys Dev N} {a b : N} (hab : a ≠ b) {rest out : List (Msg Dev)} {n : Node Dev N}
    (hvers : n.st.vers = (g.node b).st.vers) :
    psi S (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) b a =
      osum (eO (Wt g b a)) (n.sess a).owe + bi (n.sess a).listingDue 9 + eF (g.node a).st.V (n.sess a).fullIn +
      bi (n.sess a).ackOwed 2 + bi (n.sess a).dirty 1 + bi (n.sess a).held 1 +
      (if n.dur = n.ctr then 0 else 2) + dsum S n.st.V n.dv + 4 * dsum S n.st.V (n.sess a).opt ∧
    mx (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) a b =
      max (cnt (g.ch b a ++ out) ((g.node a).sess b).owe rest) (if (n.sess a).fullIn = none then 0 else 1) ∧
    mx (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) b a =
      max (cnt rest (n.sess a).owe (g.ch b a ++ out)) (if ((g.node a).sess b).fullIn = none then 0 else 1) ∧
    nf (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) b a = if vle n.st.H (n.sess a).opt then 0 else 1 := by
  have na := put_na (g := g) hab rest n out
  have nb := put_nb (g := g) (a := a) (b := b) rest n out
  have cab := put_cab (g := g) hab rest n out
  have cba := put_cba (g := g) hab rest n out
  have wba : Wt (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) b a = Wt g b a := by
    unfold Wt wants; rw [na, nb, hvers]
  refine ⟨?_, ?_, ?_, ?_⟩
  · unfold psi; rw [wba, na, nb]
  · unfold mx; rw [na, nb, cab, cba]
  · unfold mx; rw [na, nb, cab, cba]
  · unfold nf; rw [nb]

theorem deliver_hello {g : Sys Dev N} {a b : N} {v : VC Dev} {dg : Option (Set (Dot Dev))}
    {rest out : List (Msg Dev)} {n : Node Dev N}
    (hc : DCtx ev g a b S U) (hch : g.ch a b = .hello v dg :: rest) (hst : n.st = (g.node b).st)
    (hout : out.countP isHello = 0) :
    LexLt (mu S U (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) a b) (mu S U g a b) := by
  have hab := hc.hab
  refine lex2 ?_ ?_
  · simp only [mu]; rw [put_na hab, put_nb, hst]
  · simp only [mu]; rw [put_cab hab, put_cba hab, hch]
    simp only [List.countP_cons, List.countP_append, hout, isHello]; simp

theorem deliver_V {g : Sys Dev N} {a b : N} {rest out : List (Msg Dev)} {n : Node Dev N}
    (hc : DCtx ev g a b S U) (h1 : vle (g.node b).st.V n.st.V) (h2 : vle n.st.V U) (hne : n.st.V ≠ (g.node b).st.V) :
    LexLt (mu S U (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) a b) (mu S U g a b) := by
  refine lex1 ?_
  simp only [mu]; rw [put_na hc.hab, put_nb]
  have := dsum_grow hc.hS h1 h2 hne; omega

theorem deliver_H {g : Sys Dev N} {a b : N} {m : Msg Dev} {rest out : List (Msg Dev)} {n : Node Dev N}
    (hc : DCtx ev g a b S U) (hch : g.ch a b = m :: rest) (hm : isHello m = false)
    (hout : out.countP isHello = 0) (hV : n.st.V = (g.node b).st.V)
    (h1 : vle (g.node b).st.H n.st.H) (h2 : vle n.st.H n.st.V) (hne : n.st.H ≠ (g.node b).st.H) :
    LexLt (mu S U (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) a b) (mu S U g a b) := by
  have hab := hc.hab
  have hS' : ∀ j, j ∉ S → n.st.V j = 0 := by
    intro j hj; have := hc.hS j hj; have := hc.Ub j; rw [hV]; omega
  refine lex3 ?_ ?_ ?_
  · simp only [mu]; rw [put_na hab, put_nb, hV]
  · simp only [mu]; rw [put_cab hab, put_cba hab, hch]
    simp only [List.countP_cons, List.countP_append, hout, hm]; simp
  · simp only [mu]; rw [put_na hab, put_nb]
    have := dsum_grow hS' h1 h2 hne
    rw [hV] at this ⊢; omega

theorem bi_le (b : Bool) (k : ℕ) : bi b k ≤ k := by unfold bi; split <;> omega
theorem eF_le (V : VC Dev) (o : Option (State Dev)) : eF V o ≤ 6 := by
  unfold eF; split
  · split <;> omega
  · omega

/-- Applying a reachable state `s` from `a` at `b`: the new vector and horizon
are joins; if neither moves, the versions do not either. -/
theorem apply_cases {g : Sys Dev N} {a b : N} {rest out : List (Msg Dev)} {n : Node Dev N} {m : Msg Dev}
    (hc : DCtx ev g a b S U) (hch : g.ch a b = m :: rest) (hm : isHello m = false)
    (hout : out.countP isHello = 0) (s : State Dev) (hsV : vle s.V (g.node a).st.V)
    (hnV : n.st.V = vjoin (g.node b).st.V s.V)
    (hnH' : vle (g.node b).st.H n.st.H) (hR : Reach ev n.st)
    (hsame : n.st.V = (g.node b).st.V → n.st.H = (g.node b).st.H → n.st.vers = (g.node b).st.vers →
      LexLt (mu S U (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) a b) (mu S U g a b)) :
    LexLt (mu S U (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) a b) (mu S U g a b) := by
  have hVle : vle (g.node b).st.V n.st.V := by rw [hnV]; exact vle_join_left _ _
  by_cases e1 : n.st.V = (g.node b).st.V
  · by_cases e2 : n.st.H = (g.node b).st.H
    · exact hsame e1 e2 (SyncModel.converge hR (hc.inv.ha.good.st b) e1)
    · exact deliver_H hc hch hm hout e1 hnH' (hR.inv (ev := ev)).hle e2
  · refine deliver_V hc hVle ?_ e1
    rw [hnV]; exact join_vle hc.Ub (vle_trans hsV hc.Ua)

/-- `b`'s session for `a` weighed as in `psi`. -/
noncomputable def psiS (S : Finset Dev) (g : Sys Dev N) (b a : N) (s : Sess Dev) : ℕ :=
  osum (eO (Wt g b a)) s.owe + bi s.listingDue 9 + eF (g.node a).st.V s.fullIn +
  bi s.ackOwed 2 + bi s.dirty 1 + bi s.held 1 +
  (if (g.node b).dur = (g.node b).ctr then 0 else 2) + dsum S (g.node b).st.V (g.node b).dv +
  4 * dsum S (g.node b).st.V s.opt

noncomputable def ifF (s : Sess Dev) : ℕ := if s.fullIn = none then 0 else 1

/-- A delivery `a → b` after which `b`'s replica has the same vector, horizon
and versions: the measure drops iff the weighted sum does. -/
theorem deliver_node {g : Sys Dev N} {a b : N} {m : Msg Dev} {rest out : List (Msg Dev)} {n : Node Dev N}
    {s' : Sess Dev}
    (hc : DCtx ev g a b S U) (hch : g.ch a b = m :: rest) (hm : isHello m = false)
    (hout : out.countP isHello = 0) (hV : n.st.V = (g.node b).st.V)
    (hH : n.st.H = (g.node b).st.H) (hvers : n.st.vers = (g.node b).st.vers)
    (hdur : n.dur = (g.node b).dur) (hctr : n.ctr = (g.node b).ctr) (hdv : n.dv = (g.node b).dv)
    (hs : n.sess a = s')
    (h4 : (if vle (g.node b).st.H s'.opt then 0 else 1) ≤ (if vle (g.node b).st.H ((g.node b).sess a).opt then 0 else 1))
    (h5 : (if vle (g.node b).st.H s'.opt then 0 else 1) = (if vle (g.node b).st.H ((g.node b).sess a).opt then 0 else 1) →
      lsum (phi g b a) out + psiS S g b a s' +
        4 * max (cnt (g.ch b a ++ out) ((g.node a).sess b).owe rest) (ifF s') +
        4 * max (cnt rest s'.owe (g.ch b a ++ out)) (ifF ((g.node a).sess b)) <
      phi g a b m + psiS S g b a ((g.node b).sess a) +
        4 * max (cnt (g.ch b a) ((g.node a).sess b).owe (m :: rest)) (ifF ((g.node b).sess a)) +
        4 * max (cnt (m :: rest) ((g.node b).sess a).owe (g.ch b a)) (ifF ((g.node a).sess b))) :
    LexLt (mu S U (put ⟨g.node, chSet g.ch a b rest⟩ b a n out) a b) (mu S U g a b) := by
  obtain ⟨p1, p2, p3, p4⟩ := put_parts (S := S) (g := g) hc.hab (rest := rest) (out := out) hvers
  refine deliver_same hc hch hV hH hvers hm hout ?_ ?_
  · rw [p4, hs, hH]; exact h4
  · intro e
    rw [p4, hs, hH] at e
    have e5 := h5 e
    rw [p1, p2, p3, hs, hV, hdur, hctr, hdv]
    have : psi S g b a = psiS S g b a ((g.node b).sess a) := rfl
    have m1 : mx g a b = max (cnt (g.ch b a) ((g.node a).sess b).owe (m :: rest)) (ifF ((g.node b).sess a)) := by
      unfold mx ifF; rw [hch]
    have m2 : mx g b a = max (cnt (m :: rest) ((g.node b).sess a).owe (g.ch b a)) (ifF ((g.node a).sess b)) := by
      unfold mx ifF; rw [hch]
    rw [this, m1, m2]; unfold psiS ifF at *; exact e5

theorem phi_eq (g : Sys Dev N) (a b : N) (m : Msg Dev) :
    phi g a b m = eAB (g.node a).st.V (Wt g a b) m + eBA (Wt g b a) m + mw m := rfl

theorem cnt_eq (l o c) : cnt (Dev := Dev) l o c = l.countP isWant + o.length + c.countP isAns := rfl

theorem nf_join {H o v : VC Dev} :
    (if vle H (vjoin o v) then 0 else 1) ≤ (if vle H o then 0 else 1) := by
  by_cases h1 : vle H (vjoin o v)
  · rw [if_pos h1]; exact Nat.zero_le _
  · rw [if_neg h1, if_neg (fun h2 => h1 (vle_trans h2 (vle_join_left _ _)))]

theorem dsum_join (V o v : VC Dev) : dsum S V (vjoin o v) ≤ dsum S V o := dsum_mono_right (vle_join_left _ _)

theorem osum_single (f : Set (Dot Dev) → ℕ) (w : Set (Dot Dev)) : osum f [w] = f w := by simp [osum]

theorem eO_ge (W w : Set (Dot Dev)) : 2 ≤ eO W w := by unfold eO; omega

set_option maxHeartbeats 2000000 in
/-- **Every delivery on the connection strictly decreases the measure.** -/
theorem deliver_dec {g : Sys Dev N} {a b : N} {m : Msg Dev} {rest : List (Msg Dev)} (sa : Bool)
    (hc : DCtx ev g a b S U) (hch : g.ch a b = m :: rest) :
    LexLt (mu S U (put ⟨g.node, chSet g.ch a b rest⟩ b a (recv ev (g.node b) a m sa).n
      (recv ev (g.node b) a m sa).out) a b) (mu S U g a b) := by
  have hI := hc.inv
  have hab := hc.hab
  have P := hI.pi a b; have Q := hI.pi b a; unfold PI at P Q; rw [hch] at P Q
  have hupa : ((g.node a).sess b).up = true := up_of_owe P (Or.inr (Or.inr (by simp)))
  have hupb : ((g.node b).sess a).up = true := P.sym ▸ hupa
  have hhel : (∀ v dg, m ≠ .hello v dg) → ((g.node b).sess a).hello = true := by
    intro h0; by_contra hh; rw [Bool.not_eq_true] at hh
    obtain ⟨v, dg, l, hl⟩ := P.head hupa hh
    cases hl; exact h0 v dg rfl
  have hmV : MV (g.node a).st.V m := hI.ha.msg a b m (by rw [hch]; exact List.mem_cons_self)
  have hmOk : MsgOk ev m := hI.ha.good.ch a b m (by rw [hch]; exact List.mem_cons_self)
  have hno : ∀ s : State Dev, vle s.V (g.node a).st.V →
      ¬ (g.node b).ctr < (vjoin (g.node b).st.V s.V) (g.node b).id := by
    intro s hs; have := hI.ha.idc b; have := hI.ha.idok b a; simp only [vjoin, not_lt]
    have := hs (g.node b).id; omega
  have hpipe := P.pipe
  have hRb := hI.ha.good.st b
  cases m with
  | hello v dg =>
    have hv : ¬ (g.node b).ctr < v (g.node b).id := by
      simp only [MV] at hmV; have := hmV (g.node b).id; have := hI.ha.idok b a; have := hI.ha.idc b; omega
    simp only [recv, if_neg hv]
    exact deliver_hello hc hch (by simp) (by split <;> rfl)
  | delta f s =>
    have hh := hhel (by simp)
    have hf : vle f (g.node b).st.V := by
      have := P.dl [] f s rest rfl; simpa [pend, vjoin_zero] using this
    have hsV : vle s.V (g.node a).st.V := hmV
    simp only [recv, show ((g.node b).sess a).hello = true from hh, Bool.true_eq_false, if_false, if_pos hf]
    obtain ⟨e1, e2, e3⟩ := afterApply_sess (n := { g.node b with st := delta ev (g.node b).st s f })
      (x := a) (vs := s.V) ⟨hupb, hh⟩ (hno s hsV)
    refine apply_cases hc hch rfl (by rw [e2]; rfl) s hsV (by rw [afterApply_st]; rfl)
      (by rw [afterApply_st]; exact vle_refl _)
      (by rw [afterApply_st]; exact Reach.delta hRb hmOk.1 hf hmOk.2) (fun hV hH hvers => ?_)
    refine deliver_node hc hch rfl (by rw [e2]; rfl) hV hH hvers (by rw [e1]; rfl) (by rw [e1]; rfl)
      (by rw [e1]; rfl) e3 nf_join (fun _ => ?_)
    rw [e2]
    have := dsum_join (S := S) (g.node b).st.V ((g.node b).sess a).opt s.V
    have := bi_le ((g.node b).sess a).ackOwed 2; have := bi_le ((g.node b).sess a).dirty 1
    simp only [psiS, ifF, phi_eq, lsum_nil, List.append_nil, cnt_eq, List.countP_cons, isWant, isAns,
      eAB, eBA, mw, bi, if_true, Bool.false_eq_true, if_false, add_zero, zero_add]
    omega
  | ack v dg =>
    simp only [recv]
    refine deliver_node hc hch rfl rfl rfl rfl rfl rfl rfl rfl (setSess_self _ _ _) ?_ (fun _ => ?_)
    · exact nf_join
    · have := dsum_join (S := S) (g.node b).st.V ((g.node b).sess a).opt v
      simp only [psiS, ifF, phi_eq, lsum_nil, List.append_nil, cnt_eq, List.countP_cons, isWant, isAns,
        eAB, eBA, mw, if_false, Bool.false_eq_true, add_zero, zero_add]
      omega
  | fullReq =>
    simp only [recv]
    rcases sendListing_eq (g.node b) a with ⟨hd, e⟩ | ⟨hd, e⟩ <;> rw [e]
    · refine deliver_node hc hch rfl (by rfl) rfl rfl rfl rfl rfl rfl (setSess_self _ _ _) ?_ (fun _ => ?_)
      · simp only; rw [if_pos (hRb.inv (ev := ev)).hle]; exact Nat.zero_le _
      · have := bi_le ((g.node b).sess a).dirty 1
        have h0 : dsum S (g.node b).st.V (g.node b).st.V = 0 := dsum_zero_of (vle_refl _)
        simp only [psiS, ifF, phi_eq, lsum_single, List.append_nil, cnt_eq, List.countP_cons,
          List.countP_append, List.countP_nil, isWant, isAns, eAB, eBA, mw, bi, if_true, if_false,
          Bool.false_eq_true, add_zero, zero_add, h0]
        split_ifs <;> omega
    · refine deliver_node hc hch rfl rfl rfl rfl rfl rfl rfl rfl (setSess_self _ _ _) (le_refl _) (fun _ => ?_)
      simp only [psiS, ifF, phi_eq, lsum_nil, List.append_nil, cnt_eq, List.countP_cons, isWant, isAns,
        eAB, eBA, mw, bi, if_true, if_false, Bool.false_eq_true, add_zero, zero_add]
      split_ifs <;> omega
  | want w =>
    simp only [recv]
    refine deliver_node hc hch rfl rfl rfl rfl rfl rfl rfl rfl (setSess_self _ _ _) (le_refl _) (fun _ => ?_)
    simp only [psiS, ifF, phi_eq, lsum_nil, List.append_nil, cnt_eq, List.countP_cons, isWant, isAns,
      eAB, eBA, mw, osum_append, osum_single, eO, List.length_append, List.length_singleton,
      if_true, if_false, Bool.false_eq_true, add_zero, zero_add]
    split_ifs <;> omega
  | listing s dg =>
    have hh := hhel (by simp)
    have hsV : vle s.V (g.node a).st.V := hmV
    have hsR : Reach ev s := hmOk
    simp only [recv]; rw [if_neg (show ¬ (((g.node b).sess a).hello = false) by rw [hh]; decide)]
    by_cases c1 : s.V = (g.node b).st.V
    · rw [if_pos c1, if_pos (lost_empty hRb hsR c1)]
      refine deliver_node (s' := { (g.node b).sess a with fullIn := none, ackOwed := true }) hc hch rfl rfl rfl
        rfl rfl rfl rfl rfl ?hs (le_refl _) (fun _ => ?_)
      case hs =>
        rw [owed_sess]; dsimp only; simp only [setSess_self]
        simp only [Ready, hupb, hh, and_self, ite_true]
      have := bi_le ((g.node b).sess a).ackOwed 2
      have := eF_le (g.node a).st.V ((g.node b).sess a).fullIn
      simp only [psiS, ifF, phi_eq, lsum_nil, List.append_nil, cnt_eq, List.countP_cons, isWant, isAns,
        eAB, eBA, mw, bi, eF, if_true, if_false, Bool.false_eq_true, add_zero, zero_add]
      split_ifs <;> omega
    rw [if_neg c1]
    by_cases c2 : wants (g.node b).st s = ∅
    · rw [if_pos c2]
      have hneed : needed (setSess (g.node b) a { (g.node b).sess a with fullIn := none }).st s ⊆ ∅ := by
        rw [← c2]; intro d hd; exact ⟨hd.1, hd.2.2⟩
      unfold finish; dsimp only; rw [if_pos hneed]
      set n0 := setSess (g.node b) a { (g.node b).sess a with fullIn := none }
      have hr0 : Ready (n0.sess a) := by simp only [n0, setSess_self]; exact ⟨hupb, hh⟩
      obtain ⟨e1, e2, e3⟩ := afterApply_sess (n := { n0 with st := full ev n0.st s }) (x := a) (vs := s.V) hr0
        (hno s hsV)
      have e3' : (afterApply { n0 with st := full ev n0.st s } a s.V).n.sess a =
          { (g.node b).sess a with fullIn := none, opt := vjoin ((g.node b).sess a).opt s.V, ackOwed := true, dirty := true } := by
        rw [e3]; simp [n0]
      refine apply_cases hc hch rfl (by rw [e2]; rfl) s hsV (by rw [afterApply_st]; rfl)
        (by rw [afterApply_st]; exact vle_join_left _ _)
        (by rw [afterApply_st]; exact Reach.full hRb hsR) (fun hV hH hvers => ?_)
      refine deliver_node hc hch rfl (by rw [e2]; rfl) hV hH hvers (by rw [e1]; rfl) (by rw [e1]; rfl)
        (by rw [e1]; rfl) e3' nf_join (fun _ => ?_)
      rw [e2]
      have := dsum_join (S := S) (g.node b).st.V ((g.node b).sess a).opt s.V
      have := bi_le ((g.node b).sess a).ackOwed 2; have := bi_le ((g.node b).sess a).dirty 1
      have := eF_le (g.node a).st.V ((g.node b).sess a).fullIn
      simp only [psiS, ifF, phi_eq, lsum_nil, List.append_nil, cnt_eq, List.countP_cons, isWant, isAns,
        eAB, eBA, mw, bi, eF, if_true, if_false, Bool.false_eq_true, add_zero, zero_add]
      split_ifs <;> omega
    · rw [if_neg c2]
      -- the want for a listing of `a`'s current state is the one `b` would send now
      have hfresh : s.V = (g.node a).st.V → wants (g.node b).st s = Wt g a b := by
        intro e; unfold Wt wants
        rw [SyncModel.converge hsR (hI.ha.good.st a) e]
      refine deliver_node hc hch rfl rfl rfl rfl rfl rfl rfl rfl (setSess_self _ _ _) (le_refl _) (fun _ => ?_)
      have := eF_le (g.node a).st.V ((g.node b).sess a).fullIn
      by_cases fr : s.V = (g.node a).st.V
      · have := hfresh fr
        simp only [psiS, ifF, phi_eq, lsum_single, cnt_eq, List.countP_cons, List.countP_append,
          List.countP_nil, isWant, isAns, eAB, eBA, mw, eF, this, fr, if_true, if_false,
          Bool.false_eq_true, add_zero, zero_add, reduceCtorEq]
        split_ifs <;> omega
      · simp only [psiS, ifF, phi_eq, lsum_single, cnt_eq, List.countP_cons, List.countP_append,
          List.countP_nil, isWant, isAns, eAB, eBA, mw, eF, fr, if_true, if_false,
          Bool.false_eq_true, add_zero, zero_add, reduceCtorEq]
        split_ifs <;> omega
  | data w =>
    have hh := hhel (by simp)
    simp only [recv]
    split
    · rename_i hfi
      refine deliver_node hc hch rfl rfl rfl rfl rfl rfl rfl rfl rfl (le_refl _) (fun _ => ?_)
      simp only [psiS, ifF, phi_eq, lsum_nil, List.append_nil, cnt_eq, List.countP_cons, isWant, isAns,
        eAB, eBA, mw, hfi, if_true, if_false, Bool.false_eq_true, add_zero, zero_add]
      split_ifs <;> omega
    · rename_i s hfi
      have hsV : vle s.V (g.node a).st.V := hI.ha.fib a b s hfi
      have hsR : Reach ev s := hI.ha.good.fi b a s hfi
      have hc1 : 1 ≤ cnt (g.ch b a) ((g.node a).sess b).owe (Msg.data w :: rest) := hpipe (by rw [hfi]; simp)
      simp only [cnt_eq, List.countP_cons, isAns, if_true] at hc1
      clear P Q hpipe hhel
      unfold finish; dsimp only
      split
      · rename_i hneed
        set n0 := setSess (g.node b) a { (g.node b).sess a with fullIn := none }
        have hr0 : Ready (n0.sess a) := by simp only [n0, setSess_self]; exact ⟨hupb, hh⟩
        obtain ⟨e1, e2, e3⟩ := afterApply_sess (n := { n0 with st := full ev n0.st s }) (x := a) (vs := s.V) hr0
          (hno s hsV)
        have e3' : (afterApply { n0 with st := full ev n0.st s } a s.V).n.sess a =
            { (g.node b).sess a with fullIn := none, opt := vjoin ((g.node b).sess a).opt s.V, ackOwed := true, dirty := true } := by
          rw [e3]; simp [n0]
        refine apply_cases hc hch rfl (by rw [e2]; rfl) s hsV (by rw [afterApply_st]; rfl)
          (by rw [afterApply_st]; exact vle_join_left _ _)
          (by rw [afterApply_st]; exact Reach.full hRb hsR) (fun hV hH hvers => ?_)
        refine deliver_node hc hch rfl (by rw [e2]; rfl) hV hH hvers (by rw [e1]; rfl) (by rw [e1]; rfl)
          (by rw [e1]; rfl) e3' nf_join (fun _ => ?_)
        rw [e2]
        have := dsum_join (S := S) (g.node b).st.V ((g.node b).sess a).opt s.V
        have := bi_le ((g.node b).sess a).ackOwed 2; have := bi_le ((g.node b).sess a).dirty 1
        simp only [psiS, ifF, phi_eq, lsum_nil, List.append_nil, cnt_eq, List.countP_cons, isWant, isAns,
          eAB, eBA, mw, bi, eF, hfi, if_true, if_false, Bool.false_eq_true, add_zero, zero_add,
          reduceCtorEq]
        split_ifs <;> omega
      · rename_i hneed
        -- Missing: the answer or the listing being fetched for is stale
        have hst : ¬ (s.V = (g.node a).st.V ∧ w = Wt g a b) := by
          rintro ⟨e1, e2⟩; apply hneed
          have hv := SyncModel.converge hsR (hI.ha.good.st a) e1
          intro d hd; rw [e2]; unfold Wt wants
          exact ⟨hv ▸ hd.1, hd.2.2⟩
        refine deliver_node hc hch rfl rfl rfl rfl rfl rfl rfl rfl (setSess_self _ _ _) (le_refl _) (fun _ => ?_)
        simp only [psiS, ifF, phi_eq, lsum_single, cnt_eq, List.countP_cons, List.countP_append,
          List.countP_nil, isWant, isAns, eAB, eBA, mw, eF, hfi, if_true, if_false,
          Bool.false_eq_true, add_zero, zero_add, reduceCtorEq]
        split_ifs <;> first | omega | exact absurd ⟨‹_›, ‹_›⟩ hst
  | gone =>
    simp only [recv]
    have hc1 : 1 ≤ cnt (g.ch b a) ((g.node a).sess b).owe (Msg.gone :: rest) := by
      unfold cnt; simp [List.countP_cons, isAns] <;> omega
    simp only [cnt_eq, List.countP_cons, isAns, if_true] at hc1
    refine deliver_node hc hch rfl rfl rfl rfl rfl rfl rfl rfl (setSess_self _ _ _) (le_refl _) (fun _ => ?_)
    have := eF_le (g.node a).st.V ((g.node b).sess a).fullIn
    simp only [psiS, ifF, phi_eq, lsum_single, cnt_eq, List.countP_cons, List.countP_append,
      List.countP_nil, isWant, isAns, eAB, eBA, mw, eF, if_true, if_false,
      Bool.false_eq_true, add_zero, zero_add, reduceCtorEq]
    split_ifs <;> omega

end Deliver

/-! ## Local steps of `a` towards `b` -/

section Local
variable {S : Finset Dev} {U : VC Dev}

/-- Own dots not durable. -/
noncomputable def dpen (n : Node Dev N) : ℕ := if n.dur = n.ctr then 0 else 2

@[simp] theorem dpen_setSess (n : Node Dev N) (y : N) (s : Sess Dev) : dpen (setSess n y s) = dpen n := rfl

/-- `a`'s session for `b` weighed as in `psi`, with `a`'s node `n`. -/
noncomputable def psiN (S : Finset Dev) (g : Sys Dev N) (a b : N) (n : Node Dev N) : ℕ :=
  osum (eO (Wt g a b)) (n.sess b).owe + bi (n.sess b).listingDue 9 + eF (g.node b).st.V (n.sess b).fullIn +
  bi (n.sess b).ackOwed 2 + bi (n.sess b).dirty 1 + bi (n.sess b).held 1 +
  dpen n + dsum S n.st.V n.dv + 4 * dsum S n.st.V (n.sess b).opt

theorem local_node {g : Sys Dev N} {a b : N} {n : Node Dev N} {out : List (Msg Dev)}
    (hc : DCtx ev g a b S U) (hV : n.st.V = (g.node a).st.V) (hH : n.st.H = (g.node a).st.H)
    (hvers : n.st.vers = (g.node a).st.vers) (hout : out.countP isHello = 0)
    (h4 : (if vle (g.node a).st.H (n.sess b).opt then 0 else 1) ≤
      (if vle (g.node a).st.H ((g.node a).sess b).opt then 0 else 1))
    (h5 : (if vle (g.node a).st.H (n.sess b).opt then 0 else 1) =
      (if vle (g.node a).st.H ((g.node a).sess b).opt then 0 else 1) →
      lsum (phi g a b) out + psiN S g a b n +
        4 * max (cnt (g.ch b a) (n.sess b).owe (g.ch a b ++ out)) (ifF ((g.node b).sess a)) +
        4 * max (cnt (g.ch a b ++ out) ((g.node b).sess a).owe (g.ch b a)) (ifF (n.sess b)) <
      psiN S g a b (g.node a) +
        4 * max (cnt (g.ch b a) ((g.node a).sess b).owe (g.ch a b)) (ifF ((g.node b).sess a)) +
        4 * max (cnt (g.ch a b) ((g.node b).sess a).owe (g.ch b a)) (ifF ((g.node a).sess b))) :
    LexLt (mu S U (put g a b n out) a b) (mu S U g a b) := by
  have hab := hc.hab
  set g' := put g a b n out with hg'
  have na : g'.node a = n := by rw [hg', put_node, if_pos rfl]
  have nb : g'.node b = g.node b := by rw [hg', put_node, if_neg (Ne.symm hab)]
  have cab : g'.ch a b = g.ch a b ++ out := by rw [hg', put_ch, if_pos ⟨rfl, rfl⟩]
  have cba : g'.ch b a = g.ch b a := by rw [hg', put_ch, if_neg (fun h => hab h.2)]
  have wab : Wt g' a b = Wt g a b := by unfold Wt wants; rw [na, nb, hvers]
  have wba : Wt g' b a = Wt g b a := by unfold Wt wants; rw [na, nb, hV]
  have pab : phi g' a b = phi g a b := by funext k; unfold phi; rw [wab, wba, na, hV]
  have pba : phi g' b a = phi g b a := by funext k; unfold phi; rw [wab, wba, nb]
  have sba : psi S g' b a = psi S g b a := by unfold psi; rw [wba, na, nb, hV]
  have sab : psi S g' a b = psiN S g a b n := by unfold psi psiN dpen; rw [wab, na, nb]
  have sab0 : psi S g a b = psiN S g a b (g.node a) := rfl
  have nba : nf g' b a = nf g b a := by unfold nf; rw [nb]
  have nab : nf g' a b = if vle (g.node a).st.H (n.sess b).opt then 0 else 1 := by unfold nf; rw [na, hH]
  have mab : mx g' a b = max (cnt (g.ch b a) (n.sess b).owe (g.ch a b ++ out)) (ifF ((g.node b).sess a)) := by
    unfold mx ifF; rw [na, nb, cab, cba]
  have mba : mx g' b a = max (cnt (g.ch a b ++ out) ((g.node b).sess a).owe (g.ch b a)) (ifF (n.sess b)) := by
    unfold mx ifF; rw [na, nb, cab, cba]
  have m0 : mx g a b = max (cnt (g.ch b a) ((g.node a).sess b).owe (g.ch a b)) (ifF ((g.node b).sess a)) := rfl
  have m1 : mx g b a = max (cnt (g.ch a b) ((g.node b).sess a).owe (g.ch b a)) (ifF ((g.node a).sess b)) := rfl
  have n0 : nf g a b = if vle (g.node a).st.H ((g.node a).sess b).opt then 0 else 1 := rfl
  unfold mu
  rw [W_split S g' a b, W_split S g a b, pab, pba, sba, sab, sab0, nba, nab, mab, mba, m0, m1, na, nb, cab, cba,
    hV, hH, lsum_append, n0]
  refine lex45 rfl ?_ rfl ?_ ?_
  · simp only [List.countP_append, hout]; simp
  · simp only; omega
  · intro e; simp only at e ⊢; have := h5 (by omega); omega

theorem psiN_eq (g : Sys Dev N) (a b : N) (n : Node Dev N) :
    psiN S g a b n = osum (eO (Wt g a b)) (n.sess b).owe + bi (n.sess b).listingDue 9 +
      eF (g.node b).st.V (n.sess b).fullIn + bi (n.sess b).ackOwed 2 + bi (n.sess b).dirty 1 +
      bi (n.sess b).held 1 + dpen n + dsum S n.st.V n.dv +
      4 * dsum S n.st.V (n.sess b).opt := rfl

theorem tick_dec {g : Sys Dev N} {a b : N} (hc : DCtx ev g a b S U)
    (hd : ((g.node a).sess b).dirty = true) (hdc : (g.node a).dur = (g.node a).ctr) :
    LexLt (mu S U (put g a b (tickRes (g.node a) b).n (tickRes (g.node a) b).out) a b) (mu S U g a b) := by
  have hSa : ∀ j, j ∉ S → (g.node a).st.V j = 0 := by
    intro j hj; have := hc.hS j hj; have := hc.Ua j; omega
  have hle := (hc.inv.ha.good.st a).inv.hle
  unfold tickRes; rw [if_neg (not_not.2 hdc)]
  by_cases c2 : ¬ vle (g.node a).st.H ((g.node a).sess b).opt
  · rw [if_pos c2]; unfold sendListing; rw [if_pos hdc]
    refine local_node hc rfl rfl rfl rfl ?_ ?_
    · simp only [setSess_self]; rw [if_pos hle, if_neg c2]; omega
    · intro e; simp only [setSess_self] at e; rw [if_pos hle, if_neg c2] at e; cases e
  rw [if_neg c2]; push Not at c2
  by_cases c3 : vle (g.node a).st.V ((g.node a).sess b).opt
  · rw [if_pos c3]
    refine local_node hc rfl rfl rfl rfl (by simp only [setSess_self]; exact le_refl _) (fun _ => ?_)
    simp only [psiN_eq, setSess_self, setSess_st, setSess_dur, setSess_ctr, setSess_dv, dpen_setSess, ifF, lsum_nil,
      List.append_nil, bi, hd, if_true, if_false, Bool.false_eq_true]
    omega
  · rw [if_neg c3]
    have hlt := dsum_raise hSa (vle_join_left ((g.node a).sess b).opt (g.node a).st.V)
      (vle_join_right _ _) c3
    refine local_node hc rfl rfl rfl rfl ?_ (fun _ => ?_)
    · simp only [setSess_self]; exact nf_join
    · simp only [psiN_eq, setSess_self, setSess_st, setSess_dur, setSess_ctr, setSess_dv, dpen_setSess, ifF, lsum_single,
        cnt_eq, List.countP_append, List.countP_cons, List.countP_nil, isWant, isAns, phi_eq, eAB, eBA, mw,
        bi, hd, if_true, if_false, Bool.false_eq_true, add_zero, zero_add, reduceCtorEq]
      split_ifs <;> omega

theorem serve_dec {g : Sys Dev N} {a b : N} (hc : DCtx ev g a b S U) {w : Set (Dot Dev)}
    {rest : List (Set (Dot Dev))} (ho : ((g.node a).sess b).owe = w :: rest) :
    LexLt (mu S U (put g a b (serveRes (g.node a) b w rest).n (serveRes (g.node a) b w rest).out) a b)
      (mu S U g a b) := by
  unfold serveRes
  have hW : w = Wt g a b → w ⊆ (g.node a).st.vers := by
    intro e; rw [e]; intro d hd; exact hd.1
  refine local_node hc rfl rfl rfl (by split <;> rfl) (by simp only [setSess_self]; exact le_refl _) (fun _ => ?_)
  simp only [psiN_eq, setSess_self, setSess_st, setSess_dur, setSess_ctr, setSess_dv, dpen_setSess, ifF, lsum_single, ho,
    cnt_eq, List.countP_append, List.countP_cons, List.countP_nil, List.length_cons, osum_cons, phi_eq, eO]
  by_cases hw : w ⊆ (g.node a).st.vers
  · rw [if_pos hw]
    simp only [isWant, isAns, eAB, eBA, mw, if_true, Bool.false_eq_true, if_false, add_zero, zero_add,
      reduceCtorEq]
    split_ifs <;> omega
  · rw [if_neg hw]
    have : w ≠ Wt g a b := fun e => hw (hW e)
    simp only [isWant, isAns, eAB, eBA, mw, if_true, Bool.false_eq_true, if_false, add_zero, zero_add,
      reduceCtorEq, this]
    split_ifs <;> omega

theorem listDue_dec {g : Sys Dev N} {a b : N} (hc : DCtx ev g a b S U)
    (hl : ((g.node a).sess b).listingDue = true) (hdc : (g.node a).dur = (g.node a).ctr) :
    LexLt (mu S U (put g a b (sendListing (g.node a) b).n (sendListing (g.node a) b).out) a b) (mu S U g a b) := by
  unfold sendListing; rw [if_pos hdc]
  have h0 : dsum S (g.node a).st.V (g.node a).st.V = 0 := dsum_zero_of (vle_refl _)
  refine local_node hc rfl rfl rfl rfl ?_ (fun _ => ?_)
  · simp only [setSess_self]; rw [if_pos (hc.inv.ha.good.st a).inv.hle]; omega
  · have := bi_le ((g.node a).sess b).dirty 1
    simp only [psiN_eq, setSess_self, setSess_st, setSess_dur, setSess_ctr, setSess_dv, dpen_setSess, ifF, lsum_single,
      cnt_eq, List.countP_append, List.countP_cons, List.countP_nil, isWant, isAns, phi_eq, eAB, eBA, mw,
      bi, hl, h0, if_true, if_false, Bool.false_eq_true, add_zero, zero_add, reduceCtorEq]
    split_ifs <;> omega

theorem ackDue_dec {g : Sys Dev N} {a b : N} (hc : DCtx ev g a b S U)
    (hk : ((g.node a).sess b).ackOwed = true) :
    LexLt (mu S U (put g a b (ackRes (g.node a) b).n (ackRes (g.node a) b).out) a b) (mu S U g a b) := by
  unfold ackRes
  refine local_node hc rfl rfl rfl rfl (by simp only [setSess_self]; exact le_refl _) (fun _ => ?_)
  simp only [psiN_eq, setSess_self, setSess_st, setSess_dur, setSess_ctr, setSess_dv, dpen_setSess, ifF, lsum_single,
    cnt_eq, List.countP_append, List.countP_cons, List.countP_nil, isWant, isAns, phi_eq, eAB, eBA, mw,
    bi, hk, if_true, if_false, Bool.false_eq_true, add_zero, zero_add, reduceCtorEq]
  omega

theorem unhold_dec {g : Sys Dev N} {a b : N} (hc : DCtx ev g a b S U)
    (hk : ((g.node a).sess b).held = true) :
    LexLt (mu S U (setNode g a (setSess (g.node a) b { (g.node a).sess b with held := false })) a b)
      (mu S U g a b) := by
  rw [setNode_eq_put g a b]
  refine local_node hc rfl rfl rfl rfl (by simp only [setSess_self]; exact le_refl _) (fun _ => ?_)
  simp only [psiN_eq, setSess_self, setSess_st, setSess_dur, setSess_ctr, setSess_dv, dpen_setSess, ifF, lsum_nil,
    List.append_nil, bi, hk, if_true, if_false, Bool.false_eq_true]
  omega

theorem durable_dec {g : Sys Dev N} {a b : N} (hc : DCtx ev g a b S U)
    (hk : (g.node a).dur ≠ (g.node a).ctr ∨ (g.node a).dv ≠ (g.node a).st.V) :
    LexLt (mu S U (setNode g a { g.node a with dur := (g.node a).ctr, dv := (g.node a).st.V }) a b)
      (mu S U g a b) := by
  rw [setNode_eq_put g a b]
  have h0 : dsum S (g.node a).st.V (g.node a).st.V = 0 := dsum_zero_of (vle_refl _)
  have hSa : ∀ j, j ∉ S → (g.node a).st.V j = 0 := by
    intro j hj; have := hc.hS j hj; have := hc.Ua j; omega
  have hdv : (g.node a).dv ≠ (g.node a).st.V → 0 < dsum S (g.node a).st.V (g.node a).dv := by
    intro hne
    have := dsum_raise hSa (hc.inv.ha.dvle a) (vle_refl _)
      (fun h => hne (funext fun j => Nat.le_antisymm (hc.inv.ha.dvle a j) (h j)))
    rw [h0] at this; exact this
  refine local_node hc rfl rfl rfl rfl (le_refl _) (fun _ => ?_)
  have e0 : dpen ({ g.node a with dur := (g.node a).ctr, dv := (g.node a).st.V } : Node Dev N) = 0 := by
    simp [dpen]
  have e1 : (g.node a).dur ≠ (g.node a).ctr → dpen (g.node a) = 2 := by intro h; simp [dpen, h]
  simp only [psiN_eq, ifF, lsum_nil, List.append_nil, h0, e0]
  rcases hk with hk | hk
  · have := e1 hk; omega
  · have := hdv hk; omega

end Local

/-! ## Steps of a quiet connection -/

section Quiet

/-- Reachable vectors have finite support. -/
theorem Reach.fin {s : State Dev} (h : Reach ev s) : ∃ S : Finset Dev, ∀ j, j ∉ S → s.V j = 0 := by
  induction h with
  | init => exact ⟨∅, fun _ _ => rfl⟩
  | @commit s i r p _ _ ih =>
    obtain ⟨S, hS⟩ := ih
    refine ⟨insert i S, fun j hj => ?_⟩
    rw [Finset.mem_insert, not_or] at hj
    show Function.update s.V i (s.V i + 1) j = 0
    rw [Function.update_of_ne hj.1]; exact hS j hj.2
  | prune _ _ ih => exact ih
  | delta _ _ _ _ iha ihb =>
    obtain ⟨S1, h1⟩ := iha; obtain ⟨S2, h2⟩ := ihb
    refine ⟨S1 ∪ S2, fun j hj => ?_⟩
    rw [Finset.mem_union, not_or] at hj
    show max _ _ = 0; rw [h1 j hj.1, h2 j hj.2]; rfl
  | full _ _ iha ihb =>
    obtain ⟨S1, h1⟩ := iha; obtain ⟨S2, h2⟩ := ihb
    refine ⟨S1 ∪ S2, fun j hj => ?_⟩
    rw [Finset.mem_union, not_or] at hj
    show max _ _ = 0; rw [h1 j hj.1, h2 j hj.2]; rfl

variable (x y : N)

/-- Steps of the connection `x`–`y`. -/
def PairLbl : Lbl Dev Rec N → Prop
  | .deliver a b _ _ => (a = x ∧ b = y) ∨ (a = y ∧ b = x)
  | .tick a b => (a = x ∧ b = y) ∨ (a = y ∧ b = x)
  | .serve a b => (a = x ∧ b = y) ∨ (a = y ∧ b = x)
  | .listDue a b => (a = x ∧ b = y) ∨ (a = y ∧ b = x)
  | .ackDue a b => (a = x ∧ b = y) ∨ (a = y ∧ b = x)
  | .unhold a b => (a = x ∧ b = y) ∨ (a = y ∧ b = x)
  | .durable a => a = x ∨ a = y
  | .prune a _ => a = x ∨ a = y
  | _ => False

/-- Steps of other devices (touching neither `x` nor `y`). -/
def Away : Lbl Dev Rec N → Prop
  | .commit a _ _ => a ≠ x ∧ a ≠ y
  | .prune a _ => a ≠ x ∧ a ≠ y
  | .durable a => a ≠ x ∧ a ≠ y
  | .rotate a _ => a ≠ x ∧ a ≠ y
  | .up a b => a ≠ x ∧ a ≠ y ∧ b ≠ x ∧ b ≠ y
  | .down a b => a ≠ x ∧ a ≠ y ∧ b ≠ x ∧ b ≠ y
  | .tick a b => a ≠ x ∧ a ≠ y ∧ b ≠ x ∧ b ≠ y
  | .serve a b => a ≠ x ∧ a ≠ y ∧ b ≠ x ∧ b ≠ y
  | .listDue a b => a ≠ x ∧ a ≠ y ∧ b ≠ x ∧ b ≠ y
  | .ackDue a b => a ≠ x ∧ a ≠ y ∧ b ≠ x ∧ b ≠ y
  | .stall a b => a ≠ x ∧ a ≠ y ∧ b ≠ x ∧ b ≠ y
  | .hold a b => a ≠ x ∧ a ≠ y ∧ b ≠ x ∧ b ≠ y
  | .unhold a b => a ≠ x ∧ a ≠ y ∧ b ≠ x ∧ b ≠ y
  | .deliver a b _ _ => a ≠ x ∧ a ≠ y ∧ b ≠ x ∧ b ≠ y

/-- What the measure and the useful steps of `x`–`y` read of a device. -/
structure NodeEq (n n' : Node Dev N) (z : N) : Prop where
  V : n'.st.V = n.st.V
  H : n'.st.H = n.st.H
  vers : n'.st.vers = n.st.vers
  dur : n'.dur = n.dur
  ctr : n'.ctr = n.ctr
  dv : n'.dv = n.dv
  need : n'.need = n.need
  sess : n'.sess z = n.sess z

theorem NodeEq.rfl' (n : Node Dev N) (z : N) : NodeEq n n z := ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

theorem NodeEq.trans' {n1 n2 n3 : Node Dev N} {z : N} (h1 : NodeEq n1 n2 z) (h2 : NodeEq n2 n3 z) :
    NodeEq n1 n3 z :=
  ⟨h2.V.trans h1.V, h2.H.trans h1.H, h2.vers.trans h1.vers, h2.dur.trans h1.dur, h2.ctr.trans h1.ctr,
    h2.dv.trans h1.dv, h2.need.trans h1.need, h2.sess.trans h1.sess⟩

/-- The connection's view is unchanged. -/
structure PVeq (g g' : Sys Dev N) : Prop where
  nx : NodeEq (g.node x) (g'.node x) y
  ny : NodeEq (g.node y) (g'.node y) x
  cxy : g'.ch x y = g.ch x y
  cyx : g'.ch y x = g.ch y x

theorem PVeq.refl (g : Sys Dev N) : PVeq x y g g := ⟨NodeEq.rfl' _ _, NodeEq.rfl' _ _, rfl, rfl⟩

theorem PVeq.trans {g1 g2 g3 : Sys Dev N} (h1 : PVeq x y g1 g2) (h2 : PVeq x y g2 g3) : PVeq x y g1 g3 :=
  ⟨h1.nx.trans' h2.nx, h1.ny.trans' h2.ny, h2.cxy.trans h1.cxy, h2.cyx.trans h1.cyx⟩

theorem mu_congr {S : Finset Dev} {U : VC Dev} {g g' : Sys Dev N} (h : PVeq x y g g') :
    mu S U g' x y = mu S U g x y := by
  have wxy : Wt g' x y = Wt g x y := by unfold Wt wants; rw [h.ny.V, h.nx.vers]
  have wyx : Wt g' y x = Wt g y x := by unfold Wt wants; rw [h.nx.V, h.ny.vers]
  unfold mu X M nf
  rw [wxy, wyx, h.cxy, h.cyx, h.nx.V, h.ny.V, h.nx.H, h.ny.H, h.nx.sess, h.ny.sess, h.nx.dur, h.ny.dur,
    h.nx.ctr, h.ny.ctr, h.nx.dv, h.ny.dv]

/-! ## Fairness (H6) -/

/-- Classes of steps of the connection: a delivery in either direction, a
delta timer, serving owed wants, a due listing, an ack after the flush, the
end of a hold, a flush. -/
inductive Cls (N : Type) where
  | dlv (a b : N)
  | tick (a b : N)
  | serve (a b : N)
  | listDue (a b : N)
  | ackDue (a b : N)
  | unhold (a b : N)
  | durable (a : N)

def InCls : Cls N → Lbl Dev Rec N → Prop
  | .dlv a b, .deliver a' b' _ _ => a' = a ∧ b' = b
  | .tick a b, .tick a' b' => a' = a ∧ b' = b
  | .serve a b, .serve a' b' => a' = a ∧ b' = b
  | .listDue a b, .listDue a' b' => a' = a ∧ b' = b
  | .ackDue a b, .ackDue a' b' => a' = a ∧ b' = b
  | .unhold a b, .unhold a' b' => a' = a ∧ b' = b
  | .durable a, .durable a' => a' = a
  | _, _ => False

/-- When a step of the class would make progress. -/
def Useful (g : Sys Dev N) : Cls N → Prop
  | .dlv a b => g.ch a b ≠ []
  | .tick a b => Ready ((g.node a).sess b) ∧ ((g.node a).sess b).dirty = true ∧
      ((g.node a).sess b).fullOut = none ∧ ((g.node a).sess b).held = false ∧ (g.node a).dur = (g.node a).ctr
  | .serve a b => ((g.node a).sess b).owe ≠ [] ∧ (g.node a).dur = (g.node a).ctr
  | .listDue a b => ((g.node a).sess b).listingDue = true ∧ (g.node a).dur = (g.node a).ctr
  | .ackDue a b => Ready ((g.node a).sess b) ∧ ((g.node a).sess b).ackOwed = true ∧
      vle (g.node a).need (g.node a).dv
  | .unhold a b => ((g.node a).sess b).held = true
  | .durable a => (g.node a).dur ≠ (g.node a).ctr ∨ (g.node a).dv ≠ (g.node a).st.V

def PairCls : Cls N → Prop
  | .dlv a b | .tick a b | .serve a b | .listDue a b | .ackDue a b | .unhold a b =>
      (a = x ∧ b = y) ∨ (a = y ∧ b = x)
  | .durable a => a = x ∨ a = y

variable (ev) in
/-- **H6 (weak fairness)**: a step of the connection that stays useful is
eventually taken (messages are delivered, the delta timer fires, the flush
happens, a hold ends). -/
def Fair (e : ℕ → Sys Dev N) : Prop :=
  ∀ c, PairCls x y c → ∀ k, (∀ j, k ≤ j → Useful (e j) c) →
    ∃ j, k ≤ j ∧ ∃ l, InCls c l ∧ LStep ev l (e j) (e (j + 1))

theorem Useful.congr {g g' : Sys Dev N} {c : Cls N} (hc : PairCls x y c) (h : PVeq x y g g')
    (hu : Useful g c) : Useful g' c := by
  have nd : ∀ a b, (a = x ∧ b = y) ∨ (a = y ∧ b = x) → NodeEq (g.node a) (g'.node a) b := by
    rintro a b (⟨rfl, rfl⟩ | ⟨rfl, rfl⟩)
    · exact h.nx
    · exact h.ny
  cases c with
  | dlv a b =>
    rcases hc with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩
    · simp only [Useful] at hu ⊢; rw [h.cxy]; exact hu
    · simp only [Useful] at hu ⊢; rw [h.cyx]; exact hu
  | tick a b => have e := nd a b hc; simp only [Useful] at hu ⊢; rw [e.sess, e.dur, e.ctr]; exact hu
  | serve a b => have e := nd a b hc; simp only [Useful] at hu ⊢; rw [e.sess, e.dur, e.ctr]; exact hu
  | listDue a b => have e := nd a b hc; simp only [Useful] at hu ⊢; rw [e.sess, e.dur, e.ctr]; exact hu
  | ackDue a b => have e := nd a b hc; simp only [Useful] at hu ⊢; rw [e.sess, e.need, e.dv]; exact hu
  | unhold a b => have e := nd a b hc; simp only [Useful] at hu ⊢; rw [e.sess]; exact hu
  | durable a =>
    have e : NodeEq (g.node a) (g'.node a) (if a = x then y else x) := by
      rcases hc with rfl | rfl
      · rw [if_pos rfl]; exact h.nx
      · by_cases hax : a = x
        · subst hax; rw [if_pos rfl]; exact h.nx
        · rw [if_neg hax]; exact h.ny
    simp only [Useful] at hu ⊢; rw [e.dur, e.ctr, e.dv, e.V]; exact hu

/-- **Not stuck, as classes**: a busy connection has a useful step. -/
theorem busy_useful {g : Sys Dev N} (hI : Inv2 ev g) (hb : Busy g x y) :
    ∃ c, PairCls x y c ∧ Useful g c := by
  have side : ∀ a b, (a = x ∧ b = y) ∨ (a = y ∧ b = x) → BusyN g a b → ∃ c, PairCls x y c ∧ Useful g c := by
    intro a b hab h
    have ha : a = x ∨ a = y := by rcases hab with ⟨rfl, -⟩ | ⟨rfl, -⟩ <;> simp
    by_cases hd : (g.node a).dur ≠ (g.node a).ctr ∨ (g.node a).dv ≠ (g.node a).st.V
    · exact ⟨.durable a, ha, hd⟩
    push Not at hd
    obtain ⟨hd1, hd2⟩ := hd
    rcases h with h | h | h | ⟨h1, h2⟩ | h | h | ⟨h1, h2, h3⟩
    · exact absurd hd1 h
    · exact absurd hd2 h
    · exact ⟨.unhold a b, hab, h⟩
    · exact ⟨.ackDue a b, hab, h2, h1, by rw [hd2]; exact hI.ha.needle a⟩
    · exact ⟨.serve a b, hab, h, hd1⟩
    · exact ⟨.listDue a b, hab, h, hd1⟩
    · cases hh : ((g.node a).sess b).held
      · exact ⟨.tick a b, hab, h1, h2, h3, hh, hd1⟩
      · exact ⟨.unhold a b, hab, hh⟩
  rcases hb with h | h | h | h
  · exact ⟨.dlv x y, Or.inl ⟨rfl, rfl⟩, h⟩
  · exact ⟨.dlv y x, Or.inr ⟨rfl, rfl⟩, h⟩
  · exact side x y (Or.inl ⟨rfl, rfl⟩) h
  · exact side y x (Or.inr ⟨rfl, rfl⟩) h

end Quiet

section Steps
variable {S : Finset Dev} {U : VC Dev} {x y : N}

theorem deliverSys_put {g : Sys Dev N} (hI : Inv2 ev g) {a b : N} {m : Msg Dev} {rest : List (Msg Dev)}
    (hch : g.ch a b = m :: rest) (sa : Bool) (d : Dev) :
    deliverSys g a b rest (recv ev (g.node b) a m sa) d =
      put ⟨g.node, chSet g.ch a b rest⟩ b a (recv ev (g.node b) a m sa).n (recv ev (g.node b) a m sa).out := by
  unfold deliverSys; dsimp only; rw [hI.ha.no_rot hch sa]; rfl

theorem pv_nodes {g g' : Sys Dev N} (hx : g'.node x = g.node x) (hy : g'.node y = g.node y)
    (h1 : g'.ch x y = g.ch x y) (h2 : g'.ch y x = g.ch y x) : PVeq x y g g' := by
  refine ⟨?_, ?_, h1, h2⟩ <;> [rw [hx]; rw [hy]] <;> exact NodeEq.rfl' _ _

theorem sess_held_eq (s : Sess Dev) (h : s.held = false) : { s with held := false } = s := by
  cases s; simp_all

/-- Dropping a tomb that raises the horizon lowers the measure. -/
theorem prune_dec {g : Sys Dev N} {a b : N} (hc : DCtx ev g a b S U) {t : Dot Dev}
    (ht : t ∈ (g.node a).st.tombs) (hne : raiseOver (g.node a).st.H t ≠ (g.node a).st.H) :
    LexLt (mu S U (setNode g a { g.node a with st := prune (g.node a).st t }) a b) (mu S U g a b) := by
  have hab := hc.hab
  have na : (setNode g a { g.node a with st := prune (g.node a).st t }).node a =
      { g.node a with st := prune (g.node a).st t } := by rw [setNode_node, if_pos rfl]
  have nb : (setNode g a { g.node a with st := prune (g.node a).st t }).node b = g.node b := by
    rw [setNode_node, if_neg (Ne.symm hab)]
  have hR := Reach.prune (hc.inv.ha.good.st a) ht
  have hSa : ∀ j, j ∉ S → (g.node a).st.V j = 0 := by
    intro j hj; have := hc.hS j hj; have := hc.Ua j; omega
  have hle : vle (g.node a).st.H (raiseOver (g.node a).st.H t) := by
    intro j; unfold raiseOver; by_cases hj : j = t.dev
    · subst hj; simp
    · simp [Function.update_of_ne hj]
  refine lex3 ?_ ?_ ?_
  · simp only [mu]; rw [na, nb]; rfl
  · simp only [mu]; rfl
  · simp only [mu]; rw [na, nb]
    have := dsum_grow hSa hle (hR.inv (ev := ev)).hle hne
    show dsum S (g.node a).st.V (raiseOver (g.node a).st.H t) + _ < _
    omega

theorem dctx_swap {g : Sys Dev N} {a b : N} (h : DCtx ev g a b S U) : DCtx ev g b a S U :=
  ⟨h.inv, Ne.symm h.hab, h.hS, h.Ub, h.Ua⟩

/-- A step of the class decreases the measure when the class is useful. -/
theorem useful_dec {g g' : Sys Dev N} (hc : DCtx ev g x y S U) {c : Cls N} (hpc : PairCls x y c)
    (hu : Useful g c) {l : Lbl Dev Rec N} (hin : InCls c l) (hs : LStep ev l g g') :
    LexLt (mu S U g' x y) (mu S U g x y) := by
  have hI := hc.inv
  -- the decrease for an ordered pair `(a, b)` of the connection, as `mu g x y`
  have orient : ∀ a b, (a = x ∧ b = y) ∨ (a = y ∧ b = x) →
      (∀ (h : DCtx ev g a b S U), LexLt (mu S U g' a b) (mu S U g a b)) → LexLt (mu S U g' x y) (mu S U g x y) := by
    rintro a b (⟨rfl, rfl⟩ | ⟨rfl, rfl⟩) h
    · exact h hc
    · have := h (dctx_swap hc); rwa [mu_symm S U g', mu_symm S U g] at this
  cases c with
  | dlv a b =>
    cases hs with
    | @deliver _ a' b' m rest sa d hab hch hd =>
      obtain ⟨rfl, rfl⟩ := hin
      refine orient a' b' hpc (fun h => ?_)
      rw [deliverSys_put hI hch]; exact deliver_dec sa h hch
    | _ => simp [InCls] at hin
  | tick a b =>
    cases hs with
    | @tick _ a' b' hr hd hfo hh =>
      obtain ⟨rfl, rfl⟩ := hin
      exact orient a' b' hpc (fun h => tick_dec h hd hu.2.2.2.2)
    | _ => simp [InCls] at hin
  | serve a b =>
    cases hs with
    | @serve _ a' b' w rest ho hd =>
      obtain ⟨rfl, rfl⟩ := hin
      exact orient a' b' hpc (fun h => serve_dec h ho)
    | _ => simp [InCls] at hin
  | listDue a b =>
    cases hs with
    | @listDue _ a' b' hl hd =>
      obtain ⟨rfl, rfl⟩ := hin
      exact orient a' b' hpc (fun h => listDue_dec h hl hd)
    | _ => simp [InCls] at hin
  | ackDue a b =>
    cases hs with
    | @ackDue _ a' b' hr hk hn =>
      obtain ⟨rfl, rfl⟩ := hin
      exact orient a' b' hpc (fun h => ackDue_dec h hk)
    | _ => simp [InCls] at hin
  | unhold a b =>
    cases hs with
    | @unhold _ a' b' =>
      obtain ⟨rfl, rfl⟩ := hin
      exact orient a' b' hpc (fun h => unhold_dec h hu)
    | _ => simp [InCls] at hin
  | durable a =>
    cases hs with
    | @durable _ a' =>
      cases hin
      rcases hpc with h | h
      · rw [h] at hu ⊢; exact durable_dec hc hu
      · rw [h] at hu orient ⊢; exact orient y x (Or.inr ⟨rfl, rfl⟩) (fun h' => durable_dec h' hu)
    | _ => simp [InCls] at hin

end Steps

section Exec
variable {S : Finset Dev} {U : VC Dev} {x y : N}

/-- On allowed steps, `x` and `y` only learn from each other. -/
theorem qstep_V {g g' : Sys Dev N} (hI : Inv2 ev g) {l : Lbl Dev Rec N} (hs : LStep ev l g g')
    (hl : PairLbl x y l ∨ Away x y l) {z : N} (hz : z = x ∨ z = y) :
    vle (g'.node z).st.V (vjoin (g.node x).st.V (g.node y).st.V) := by
  have base : vle (g.node z).st.V (vjoin (g.node x).st.V (g.node y).st.V) := by
    rcases hz with rfl | rfl
    · exact vle_join_left _ _
    · exact vle_join_right _ _
  have same : (g'.node z).st.V = (g.node z).st.V → vle (g'.node z).st.V (vjoin (g.node x).st.V (g.node y).st.V) :=
    fun h => h ▸ base
  have putS : ∀ a b (n : Node Dev N) out, n.st.V = (g.node a).st.V → ((put g a b n out).node z).st.V = (g.node z).st.V := by
    intro a b n out h; rw [put_node]; split
    · subst_vars; rw [h]
    · rfl
  have setS : ∀ a (n : Node Dev N), n.st.V = (g.node a).st.V → ((setNode g a n).node z).st.V = (g.node z).st.V := by
    intro a n h; rw [setNode_node]; split
    · subst_vars; rw [h]
    · rfl
  cases hs with
  | @commit _ a r p _ _ =>
    simp only [PairLbl, Away] at hl
    rcases hl with hl | ⟨h1, h2⟩
    · exact hl.elim
    · apply same; rw [setNode_node, if_neg (by rcases hz with rfl | rfl <;> [exact Ne.symm h1; exact Ne.symm h2])]
  | @prune _ a t _ => exact same (setS _ _ rfl)
  | @durable _ a => exact same (setS _ _ rfl)
  | @up _ a b _ _ _ => apply same; simp only [upSys]; split
                       · subst_vars; rfl
                       · split <;> (subst_vars; rfl)
  | @down _ a b => apply same; simp only [downSys]; split
                   · subst_vars; rfl
                   · split <;> (subst_vars; rfl)
  | @rotate _ a d _ => apply same; simp only [rotSys]; split
                       · subst_vars; rfl
                       · rfl
  | @tick _ a b _ _ _ _ => exact same (putS _ _ _ _ (by rw [tick_st]))
  | @serve _ a b w rest _ _ => exact same (putS _ _ _ _ rfl)
  | @listDue _ a b _ _ => exact same (putS _ _ _ _ (by rw [sendListing_st]))
  | @ackDue _ a b _ _ _ => exact same (putS _ _ _ _ rfl)
  | @stall _ a b _ => exact same (putS _ _ _ _ rfl)
  | @hold _ a b _ => exact same (setS _ _ rfl)
  | @unhold _ a b => exact same (setS _ _ rfl)
  | @deliver _ a b m rest sa d hab hch _ =>
    rw [deliverSys_put hI hch]
    have hV := (recv_NR' hI.ha hch sa).V2
    rw [put_node]; split
    · rename_i hzb; subst hzb
      simp only [PairLbl, Away] at hl
      rcases hl with (⟨rfl, rfl⟩ | ⟨rfl, rfl⟩) | ⟨-, -, h3, h4⟩
      · intro j; have := hV j; simp only [vjoin] at this ⊢; omega
      · intro j; have := hV j; simp only [vjoin] at this ⊢; omega
      · rcases hz with rfl | rfl
        · exact absurd rfl h3
        · exact absurd rfl h4
    · exact base

theorem qstep {g g' : Sys Dev N} (hc : DCtx ev g x y S U) {l : Lbl Dev Rec N} (hs : LStep ev l g g')
    (hl : PairLbl x y l ∨ Away x y l) : LexLt (mu S U g' x y) (mu S U g x y) ∨ PVeq x y g g' := by
  have hI := hc.inv
  have hxy := hc.hab
  have ne : ∀ {a : N}, a ≠ x → a ≠ y → g'.node x = g.node x ∧ g'.node y = g.node y → True := fun _ _ _ => trivial
  rcases hl with hl | hl
  · cases hs with
    | @deliver _ a b m rest sa d hab hch hd =>
      exact Or.inl (useful_dec hc (c := .dlv a b) (l := .deliver a b sa d) hl (by simp only [Useful, hch]; simp) ⟨rfl, rfl⟩
        (LStep.deliver hab hch hd))
    | @tick _ a b hr hdi hfo hh =>
      by_cases hdc : (g.node a).dur = (g.node a).ctr
      · exact Or.inl (useful_dec hc (c := .tick a b) (l := .tick a b) hl ⟨hr, hdi, hfo, hh, hdc⟩ ⟨rfl, rfl⟩
          (LStep.tick hr hdi hfo hh))
      · right
        have e : tickRes (g.node a) b = ⟨g.node a, [], false⟩ := by unfold tickRes; rw [if_pos hdc]
        rw [e]; simp only
        refine pv_nodes ?_ ?_ ?_ ?_
        · rw [put_node]; split <;> (subst_vars; rfl)
        · rw [put_node]; split <;> (subst_vars; rfl)
        · rw [put_ch]; split
          · rename_i h; obtain ⟨rfl, rfl⟩ := h; rw [List.append_nil]
          · rfl
        · rw [put_ch]; split
          · rename_i h; obtain ⟨rfl, rfl⟩ := h; rw [List.append_nil]
          · rfl
    | @serve _ a b w rest ho hd =>
      exact Or.inl (useful_dec hc (c := .serve a b) (l := .serve a b) hl ⟨by rw [ho]; simp, hd⟩ ⟨rfl, rfl⟩ (LStep.serve ho hd))
    | @listDue _ a b hld hd =>
      exact Or.inl (useful_dec hc (c := .listDue a b) (l := .listDue a b) hl ⟨hld, hd⟩ ⟨rfl, rfl⟩ (LStep.listDue hld hd))
    | @ackDue _ a b hr hk hn =>
      exact Or.inl (useful_dec hc (c := .ackDue a b) (l := .ackDue a b) hl ⟨hr, hk, hn⟩ ⟨rfl, rfl⟩ (LStep.ackDue hr hk hn))
    | @unhold _ a b =>
      cases hh : ((g.node a).sess b).held
      · right
        rw [sess_held_eq _ hh]
        have e : setSess (g.node a) b ((g.node a).sess b) = g.node a := by
          simp only [setSess, Function.update_eq_self]
        rw [e]
        refine pv_nodes ?_ ?_ rfl rfl
        · rw [setNode_node]; split <;> (subst_vars; rfl)
        · rw [setNode_node]; split <;> (subst_vars; rfl)
      · exact Or.inl (useful_dec hc (c := .unhold a b) (l := .unhold a b) hl hh ⟨rfl, rfl⟩ LStep.unhold)
    | @durable _ a =>
      by_cases hk : (g.node a).dur ≠ (g.node a).ctr ∨ (g.node a).dv ≠ (g.node a).st.V
      · exact Or.inl (useful_dec hc (c := .durable a) (l := .durable a) hl hk rfl LStep.durable)
      · right; push Not at hk
        have nd : ∀ z w, NodeEq (g.node z)
            ((setNode g a { g.node a with dur := (g.node a).ctr, dv := (g.node a).st.V }).node z) w := by
          intro z w; rw [setNode_node]; split
          · subst_vars; exact ⟨rfl, rfl, rfl, hk.1.symm, rfl, hk.2.symm, rfl, rfl⟩
          · exact NodeEq.rfl' _ _
        exact ⟨nd x y, nd y x, rfl, rfl⟩
    | @prune _ a t ht =>
      by_cases hH : raiseOver (g.node a).st.H t = (g.node a).st.H
      · right
        have nd : ∀ z w, NodeEq (g.node z) ((setNode g a { g.node a with st := prune (g.node a).st t }).node z) w := by
          intro z w; rw [setNode_node]; split
          · subst_vars; exact ⟨rfl, hH, rfl, rfl, rfl, rfl, rfl, rfl⟩
          · exact NodeEq.rfl' _ _
        exact ⟨nd x y, nd y x, rfl, rfl⟩
      · left
        rcases hl with rfl | rfl
        · exact prune_dec hc ht hH
        · have := prune_dec (dctx_swap hc) ht hH
          rwa [mu_symm S U (setNode g a _), mu_symm S U g] at this
    | _ => simp [PairLbl] at hl
  · right
    have far : ∀ z, z ≠ x → z ≠ y → ∀ (n : Node Dev N), PVeq x y g (setNode g z n) := by
      intro z h1 h2 n
      exact pv_nodes (by rw [setNode_node, if_neg (Ne.symm h1)]) (by rw [setNode_node, if_neg (Ne.symm h2)]) rfl rfl
    have farP : ∀ (G : Sys Dev N) a b, a ≠ x → a ≠ y → ∀ (n : Node Dev N) out, PVeq x y G (put G a b n out) := by
      intro G a b h1 h2 n out
      refine pv_nodes (by rw [put_node, if_neg (Ne.symm h1)]) (by rw [put_node, if_neg (Ne.symm h2)]) ?_ ?_
      · rw [put_ch, if_neg (fun h => h1 h.1.symm)]
      · rw [put_ch, if_neg (fun h => h2 h.1.symm)]
    cases hs with
    | @commit _ a r p _ _ => exact far a hl.1 hl.2 _
    | @prune _ a t _ => exact far a hl.1 hl.2 _
    | @durable _ a => exact far a hl.1 hl.2 _
    | @hold _ a b _ => exact far a hl.1 hl.2.1 _
    | @unhold _ a b => exact far a hl.1 hl.2.1 _
    | @tick _ a b _ _ _ _ => exact farP g a b hl.1 hl.2.1 _ _
    | @serve _ a b w rest _ _ => exact farP g a b hl.1 hl.2.1 _ _
    | @listDue _ a b _ _ => exact farP g a b hl.1 hl.2.1 _ _
    | @ackDue _ a b _ _ _ => exact farP g a b hl.1 hl.2.1 _ _
    | @stall _ a b _ => exact farP g a b hl.1 hl.2.1 _ _
    | @up _ a b _ _ _ =>
      obtain ⟨h1, h2, h3, h4⟩ := hl
      refine pv_nodes ?_ ?_ ?_ ?_ <;> simp only [upSys] <;>
        simp [Ne.symm h1, Ne.symm h2, Ne.symm h3, Ne.symm h4, h1, h2, h3, h4]
    | @down _ a b =>
      obtain ⟨h1, h2, h3, h4⟩ := hl
      refine pv_nodes ?_ ?_ ?_ ?_ <;> simp only [downSys] <;>
        simp [Ne.symm h1, Ne.symm h2, Ne.symm h3, Ne.symm h4, h1, h2, h3, h4]
    | @rotate _ a d _ =>
      obtain ⟨h1, h2⟩ := hl
      have nd : ∀ z w, z ≠ a → w ≠ a → NodeEq (g.node z) ((rotSys g a d).node z) w := by
        intro z w hz hw; simp only [rotSys, if_neg hz]
        exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, by rw [setSess_sess, if_neg hw]⟩
      refine ⟨nd x y (Ne.symm h1) (Ne.symm h2), nd y x (Ne.symm h2) (Ne.symm h1), ?_, ?_⟩ <;>
        simp only [rotSys] <;> rw [if_neg (by rintro (h | h) <;> simp_all)]
    | @deliver _ a b m rest sa d hab hch _ =>
      obtain ⟨h1, h2, h3, h4⟩ := hl
      have p1 := farP ⟨g.node, chSet g.ch a b rest⟩ b a h3 h4 (recv ev (g.node b) a m sa).n
        (recv ev (g.node b) a m sa).out
      have p0 : PVeq x y g ⟨g.node, chSet g.ch a b rest⟩ := by
        refine pv_nodes rfl rfl ?_ ?_ <;> simp only [chSet_apply] <;>
          rw [if_neg (by rintro ⟨h, -⟩; simp_all)]
      have p2 := PVeq.trans x y p0 p1
      unfold deliverSys; dsimp only; split
      · refine PVeq.trans x y p2 ?_
        have nd : ∀ z w, z ≠ b → w ≠ b → ∀ (G : Sys Dev N), NodeEq (G.node z) ((rotSys G b d).node z) w := by
          intro z w hz hw G; simp only [rotSys, if_neg hz]
          exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, by rw [setSess_sess, if_neg hw]⟩
        refine ⟨nd x y (Ne.symm h3) (Ne.symm h4) _, nd y x (Ne.symm h4) (Ne.symm h3) _, ?_, ?_⟩ <;>
          simp only [rotSys] <;> rw [if_neg (by rintro (h | h) <;> simp_all)]
      · exact p2

end Exec

/-! ## Y2 -/

section Main
variable {x y : N}

/-- **Y2 (the engine makes progress), current code.** Two devices `x`, `y`
whose connection stays up (`hup`), whose every step is a step of the
connection or of other devices (`hstep`: no commit, rotation, stall, hold or
contact with a third device on `x`'s or `y`'s side), starting from any
reachable state, under weak fairness of the connection's steps (H6, `hfair`):
the two replicas reach equal vectors and equal version sets. -/
theorem quiet_progress (e : ℕ → Sys Dev N) (h0 : SReach2 ev (e 0)) (hxy : x ≠ y)
    (hstep : ∀ k, ∃ l, LStep ev l (e k) (e (k + 1)) ∧ (PairLbl x y l ∨ Away x y l))
    (hup : ∀ k, (((e k).node x).sess y).up = true)
    (hfair : Fair ev x y e) :
    ∃ k, ((e k).node x).st.V = ((e k).node y).st.V ∧ ((e k).node x).st.vers = ((e k).node y).st.vers := by
  have hR : ∀ k, SReach2 ev (e k) := by
    intro k; induction k with
    | zero => exact h0
    | succ k ih => obtain ⟨l, hs, -⟩ := hstep k; exact SReach2.step ih ⟨l, hs⟩
  obtain ⟨S1, hS1⟩ := Reach.fin ((h0.reach x))
  obtain ⟨S2, hS2⟩ := Reach.fin ((h0.reach y))
  set S := S1 ∪ S2
  set U := vjoin ((e 0).node x).st.V ((e 0).node y).st.V
  have hS : ∀ j, j ∉ S → U j = 0 := by
    intro j hj; rw [Finset.mem_union, not_or] at hj
    show max _ _ = 0; rw [hS1 j hj.1, hS2 j hj.2]; rfl
  have hU : ∀ k, vle ((e k).node x).st.V U ∧ vle ((e k).node y).st.V U := by
    intro k; induction k with
    | zero => exact ⟨vle_join_left _ _, vle_join_right _ _⟩
    | succ k ih =>
      obtain ⟨l, hs, hl⟩ := hstep k
      have hI := (hR k).inv2
      exact ⟨vle_trans (qstep_V hI hs hl (Or.inl rfl)) (join_vle ih.1 ih.2),
        vle_trans (qstep_V hI hs hl (Or.inr rfl)) (join_vle ih.1 ih.2)⟩
  have hc : ∀ k, DCtx ev (e k) x y S U := fun k => ⟨(hR k).inv2, hxy, hS, (hU k).1, (hU k).2⟩
  have done : ∀ k, ((e k).node x).st.V = ((e k).node y).st.V →
      ∃ k, ((e k).node x).st.V = ((e k).node y).st.V ∧ ((e k).node x).st.vers = ((e k).node y).st.vers :=
    fun k h => ⟨k, h, (hR k).converge h⟩
  -- the measure, along the execution
  have step := fun k => qstep (hc k) (hstep k).choose_spec.1 (hstep k).choose_spec.2
  suffices H : ∀ m k, mu S U (e k) x y = m → ∃ k', k ≤ k' ∧ ((e k').node x).st.V = ((e k').node y).st.V by
    obtain ⟨k', -, hk⟩ := H _ 0 rfl; exact done k' hk
  intro m
  induction m using lexLt_wf.induction with
  | h m IH =>
  intro k hk
  by_cases heq : ((e k).node x).st.V = ((e k).node y).st.V
  · exact ⟨k, le_refl _, heq⟩
  have hbusy : Busy (e k) x y := by
    by_contra hn; exact heq (not_stuck (hc k).inv (hup k) hn)
  obtain ⟨c, hpc, hu⟩ := busy_useful x y (hc k).inv hbusy
  -- no decrease from `k` on: the view stays, so `c` stays useful, and fairness takes it
  by_cases hd : ∃ j, k ≤ j ∧ LexLt (mu S U (e (j + 1)) x y) (mu S U (e j) x y)
  · classical
    let j0 := Nat.find hd
    have hj0 : k ≤ j0 ∧ LexLt (mu S U (e (j0 + 1)) x y) (mu S U (e j0) x y) := Nat.find_spec hd
    have stay : ∀ i, k ≤ i → i ≤ j0 → mu S U (e i) x y = m := by
      intro i hki hij
      induction i, hki using Nat.le_induction with
      | base => exact hk
      | succ i hki ih =>
        have hlt : i < j0 := hij
        have hnd : ¬ (k ≤ i ∧ LexLt (mu S U (e (i + 1)) x y) (mu S U (e i) x y)) := Nat.find_min hd hlt
        rcases step i with h | h
        · exact absurd ⟨hki, h⟩ hnd
        · rw [mu_congr x y h]; exact ih (le_of_lt hlt)
    have hm : LexLt (mu S U (e (j0 + 1)) x y) m := by rw [← stay j0 hj0.1 (le_refl _)]; exact hj0.2
    obtain ⟨k', hk', h⟩ := IH _ hm (j0 + 1) rfl
    exact ⟨k', by omega, h⟩
  · push Not at hd
    have pv : ∀ j, k ≤ j → PVeq x y (e k) (e j) := by
      intro j hkj
      induction j, hkj using Nat.le_induction with
      | base => exact PVeq.refl x y _
      | succ j hkj ih =>
        rcases step j with h | h
        · exact absurd h (hd j hkj)
        · exact PVeq.trans x y ih h
    obtain ⟨j, hkj, l, hin, hs⟩ := hfair c hpc k (fun j hkj => Useful.congr x y hpc (pv j hkj) hu)
    exact absurd (useful_dec (hc j) hpc (Useful.congr x y hpc (pv j hkj) hu) hin hs) (hd j hkj)

end Main

end Engine2
end SyncModel
