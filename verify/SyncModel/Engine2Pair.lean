import SyncModel.Engine2Inv

/-!
# Engine2: the invariants of one connection

For every ordered pair `a → b` (`PI g a b`), in every reachable state:
- `sym`, `down`, `self`: a connection is up on both ends or on neither; a
  session that is not up has nothing in flight, owes nothing, has no listing
  out or being fetched, owes no ack; nobody has a session with itself.
- `head`: while `b` has not processed `a`'s hello, it is at the head of `a → b`.
- `dl` (`no_gap`): every delta in flight from `a` was made for a vector `b`
  covers once the deltas ahead of it are applied.
- `bel`: `a`'s belief about `b` is below what `b` has or will have from the
  deltas in flight (joined with its outstanding listing, if any).
- `pipe`: while `b` fetches for a listing of `a` (`full_in`), a `full_want`,
  an owed want at `a`, or an answer (`full_data` / `full_gone`) is in flight.
- `fo` (release of an outstanding listing): while `a`'s listing is out
  (`full_out = L`), either the last listing in `a → b` is `L`, or `b` is
  fetching for `L`, or `b` owes an ack with `ack_need ≥ L` (it applied `L`),
  or an ack `≥ L`, a hello or a `full_req` is in flight back, or `a` has the
  listing due. With A1 (an ack shows the durable vector, sent once it covers
  `ack_need`) this is what makes an outstanding listing end.
`DueN` (per device): a ready session with no delta due believes the peer has
my whole vector.
-/

namespace SyncModel
namespace Engine2

open Classical
open SyncModel.Engine (Msg pend IsDelta StoreStep MsgOk StOk needed wants chSet chSet_apply
  vle_join_mono pend_append split_app vjoin_zero)
set_option linter.unusedSectionVars false

variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] {ev : Dot Dev → Event Dev Rec}

def isWant : Msg Dev → Bool
  | .want _ => true
  | _ => false

def isAns : Msg Dev → Bool
  | .data _ => true
  | .gone => true
  | _ => false

/-- Outstanding fetch traffic for `b`'s fetch from `a`: wants in `b → a`, wants
owed at `a`, answers in `a → b`. -/
def cnt (cba : List (Msg Dev)) (owe : List (Set (Dot Dev))) (cab : List (Msg Dev)) : Nat :=
  cba.countP isWant + owe.length + cab.countP isAns

/-- The vector of the last listing in a channel. -/
def lastL : List (Msg Dev) → Option (VC Dev)
  | [] => none
  | m :: l => (lastL l).or (match m with | .listing s _ => some s.V | _ => none)

theorem lastL_append (l1 l2 : List (Msg Dev)) : lastL (l1 ++ l2) = (lastL l2).or (lastL l1) := by
  induction l1 with
  | nil => simp [lastL]
  | cons m l ih => simp only [List.cons_append, lastL, ih, Option.or_assoc]

def IsL : Msg Dev → Prop
  | .listing _ _ => True
  | _ => False

theorem lastL_nol {l : List (Msg Dev)} (h : ∀ m ∈ l, ¬ IsL m) : lastL l = none := by
  induction l with
  | nil => rfl
  | cons m l ih =>
    simp only [lastL, ih (fun k hk => h k (List.mem_cons_of_mem _ hk)), Option.none_or]
    cases m with
    | listing s dg => exact absurd trivial (h _ List.mem_cons_self)
    | _ => rfl

theorem lastL_append_nol (l1 : List (Msg Dev)) {l2 : List (Msg Dev)} (h : ∀ m ∈ l2, ¬ IsL m) :
    lastL (l1 ++ l2) = lastL l1 := by
  rw [lastL_append, lastL_nol h, Option.none_or]

/-- The ways an outstanding listing `L` of `a` still ends (see the header). -/
def Zf (cba : List (Msg Dev)) (sa sb : Sess Dev) (needb L : VC Dev) : Prop :=
  (∃ m ∈ cba, (∃ v dg, m = .hello v dg) ∨ m = .fullReq ∨ (∃ v dg, m = .ack v dg ∧ vle L v)) ∨
  sa.listingDue = true ∨
  (∃ s, sb.fullIn = some s ∧ s.V = L) ∨
  (sb.ackOwed = true ∧ vle L needb)

def FOk (cab cba : List (Msg Dev)) (sa sb : Sess Dev) (needb L : VC Dev) : Prop :=
  lastL cab = some L ∨ (lastL cab = none ∧ Zf cba sa sb needb L)

/-- `a`'s belief about `b` is below `W` (as `EngineProgress.BelOk`). -/
def BelOk (s : Sess Dev) (W : VC Dev) : Prop :=
  (s.fullOut = none → vle s.opt W) ∧ ∀ L, s.fullOut = some L → vle s.opt (vjoin L W)

theorem BelOk.mono {s : Sess Dev} {W W' : VC Dev} (h : BelOk s W) (hw : vle W W') : BelOk s W' :=
  ⟨fun h1 => vle_trans (h.1 h1) hw, fun L h1 => vle_trans (h.2 L h1) (vle_join_mono (vle_refl _) hw)⟩

/-- The invariant of the connection `a → b`, in terms of its parts. -/
structure PIp (cab cba : List (Msg Dev)) (sa sb : Sess Dev) (Va Vb needb : VC Dev) : Prop where
  sym : sa.up = sb.up
  down : sa.up = false → cab = [] ∧ sa.owe = [] ∧ sa.listingDue = false ∧ sa.fullIn = none ∧
    sa.fullOut = none ∧ sa.ackOwed = false
  head : sa.up = true → sb.hello = false → ∃ v dg l, cab = .hello v dg :: l
  dl : ∀ l1 f s l2, cab = l1 ++ .delta f s :: l2 → vle f (vjoin Vb (pend l1))
  bel : BelOk sa (vjoin Vb (pend cab))
  pipe : sb.fullIn ≠ none → 1 ≤ cnt cba sa.owe cab
  fo : ∀ L, sa.fullOut = some L → FOk cab cba sa sb needb L

def PI (g : Sys Dev N) (a b : N) : Prop :=
  PIp (g.ch a b) (g.ch b a) ((g.node a).sess b) ((g.node b).sess a) (g.node a).st.V (g.node b).st.V
    (g.node b).need

/-- A ready session with no delta due believes the peer has my whole vector. -/
def DueN (n : Node Dev N) : Prop :=
  ∀ z, Ready (n.sess z) → (n.sess z).dirty = false → vle n.st.V (n.sess z).opt

/-! ## Frames: what a step does to the sessions it does not handle -/

/-- `s'` is `s` up to `dirty` / `ackOwed` being raised (`fwd`, `owed`). -/
structure Fr (s s' : Sess Dev) : Prop where
  up : s'.up = s.up
  hello : s'.hello = s.hello
  opt : s'.opt = s.opt
  fullOut : s'.fullOut = s.fullOut
  listingDue : s'.listingDue = s.listingDue
  fullIn : s'.fullIn = s.fullIn
  owe : s'.owe = s.owe
  ack : s'.ackOwed = true → s.ackOwed = true ∨ s.up = true
  ack' : s.ackOwed = true → s'.ackOwed = true

theorem Fr.refl (s : Sess Dev) : Fr s s := ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, Or.inl, id⟩

theorem Fr.trans {s1 s2 s3 : Sess Dev} (h1 : Fr s1 s2) (h2 : Fr s2 s3) : Fr s1 s3 :=
  ⟨h2.up.trans h1.up, h2.hello.trans h1.hello, h2.opt.trans h1.opt, h2.fullOut.trans h1.fullOut,
    h2.listingDue.trans h1.listingDue, h2.fullIn.trans h1.fullIn, h2.owe.trans h1.owe,
    fun h => (h2.ack h).elim h1.ack (fun h => Or.inr (h1.up ▸ h)), fun h => h2.ack' (h1.ack' h)⟩

theorem Fr.fwd (n : Node Dev N) (z : N) : Fr (n.sess z) ((fwd n).sess z) := by
  rw [fwd_sess]; split
  · exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, Or.inl, id⟩
  · exact Fr.refl _

theorem Fr.owed (n : Node Dev N) (z : N) : Fr (n.sess z) ((owed n).sess z) := by
  rw [owed_sess]; split
  · rename_i h; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, fun _ => Or.inr h.1, fun _ => rfl⟩
  · exact Fr.refl _

/-- Node `n'` is `n` with sessions other than `x` only `Fr`-changed, the
vector and `ack_need` grown. -/
structure FrN (n n' : Node Dev N) (x : N) : Prop where
  sess : ∀ z, z ≠ x → Fr (n.sess z) (n'.sess z)
  V : vle n.st.V n'.st.V
  need : vle n.need n'.need

theorem FrN.refl (n : Node Dev N) (x : N) : FrN n n x := ⟨fun _ _ => Fr.refl _, vle_refl _, vle_refl _⟩

theorem PIp.frame {cab cba : List (Msg Dev)} {sa sb sa' sb' : Sess Dev} {Va Vb needb Va' Vb' needb' : VC Dev}
    (h : PIp cab cba sa sb Va Vb needb) (ha : Fr sa sa') (hb : Fr sb sb')
    (hVb : vle Vb Vb') (hneed : vle needb needb') : PIp cab cba sa' sb' Va' Vb' needb' where
  sym := by rw [ha.up, hb.up]; exact h.sym
  down := by
    intro hu; rw [ha.up] at hu
    obtain ⟨h1, h2, h3, h4, h5, h6⟩ := h.down hu
    refine ⟨h1, ha.owe ▸ h2, ha.listingDue ▸ h3, ha.fullIn ▸ h4, ha.fullOut ▸ h5, ?_⟩
    cases hk : sa'.ackOwed
    · rfl
    · rcases ha.ack hk with h' | h'
      · rw [h6] at h'; cases h'
      · rw [hu] at h'; cases h'
  head := by intro h1 h2; rw [ha.up] at h1; rw [hb.hello] at h2; exact h.head h1 h2
  dl := fun l1 f s l2 hc => vle_trans (h.dl l1 f s l2 hc) (vle_join_mono hVb (vle_refl _))
  bel := by
    have := h.bel.mono (vle_join_mono hVb (vle_refl (pend cab)))
    unfold BelOk at this ⊢; rw [ha.opt, ha.fullOut]; exact this
  pipe := by intro hf; rw [hb.fullIn] at hf; rw [ha.owe]; exact h.pipe hf
  fo := by
    intro L hL; rw [ha.fullOut] at hL
    rcases h.fo L hL with h1 | ⟨h1, h2⟩
    · exact Or.inl h1
    · refine Or.inr ⟨h1, ?_⟩
      rcases h2 with h2 | h2 | h2 | ⟨h2, h3⟩
      · exact Or.inl h2
      · exact Or.inr (Or.inl (ha.listingDue ▸ h2))
      · exact Or.inr (Or.inr (Or.inl (hb.fullIn ▸ h2)))
      · exact Or.inr (Or.inr (Or.inr ⟨hb.ack' h2, vle_trans h3 hneed⟩))

/-- Every pair not handled by a step keeps its invariant. -/
theorem PI.frame {g g' : Sys Dev N} {a b : N} (h : PI g a b)
    (ha : Fr ((g.node a).sess b) ((g'.node a).sess b)) (hb : Fr ((g.node b).sess a) ((g'.node b).sess a))
    (hVb : vle (g.node b).st.V (g'.node b).st.V) (hneed : vle (g.node b).need (g'.node b).need)
    (hab : g'.ch a b = g.ch a b) (hba : g'.ch b a = g.ch b a) : PI g' a b := by
  unfold PI; rw [hab, hba]; exact PIp.frame h ha hb hVb hneed

/-- Every pair keeps its invariant when only the connection `x`–`y` is handled:
other sessions of `x` and `y` only `Fr`-change, vectors and `ack_need` grow,
other channels stay. -/
theorem PI.update {g g' : Sys Dev N} {x y : N} (hxy : x ≠ y) (h : ∀ a b, PI g a b)
    (hx : FrN (g.node x) (g'.node x) y) (hy : FrN (g.node y) (g'.node y) x)
    (ho : ∀ z, z ≠ x → z ≠ y → g'.node z = g.node z)
    (hch : ∀ a b, ¬ (a = x ∧ b = y) → ¬ (a = y ∧ b = x) → g'.ch a b = g.ch a b)
    (h1 : PI g' x y) (h2 : PI g' y x) : ∀ a b, PI g' a b := by
  have fr : ∀ a b, ¬ (a = x ∧ b = y) → ¬ (a = y ∧ b = x) →
      Fr ((g.node a).sess b) ((g'.node a).sess b) := by
    intro a b h1 h2
    by_cases ha : a = x
    · subst ha; exact hx.sess b (fun hb => h1 ⟨rfl, hb⟩)
    · by_cases ha' : a = y
      · subst ha'; exact hy.sess b (fun hb => h2 ⟨rfl, hb⟩)
      · rw [ho a ha ha']; exact Fr.refl _
  have gr : ∀ b, vle (g.node b).st.V (g'.node b).st.V ∧ vle (g.node b).need (g'.node b).need := by
    intro b
    by_cases hb : b = x
    · subst hb; exact ⟨hx.V, hx.need⟩
    · by_cases hb' : b = y
      · subst hb'; exact ⟨hy.V, hy.need⟩
      · rw [ho b hb hb']; exact ⟨vle_refl _, vle_refl _⟩
  intro a b
  by_cases e1 : a = x ∧ b = y
  · obtain ⟨rfl, rfl⟩ := e1; exact h1
  by_cases e2 : a = y ∧ b = x
  · obtain ⟨rfl, rfl⟩ := e2; exact h2
  exact PI.frame (h a b) (fr a b e1 e2) (fr b a (fun h => e2 ⟨h.2, h.1⟩) (fun h => e1 ⟨h.2, h.1⟩))
    (gr b).1 (gr b).2 (hch a b e1 e2) (hch b a (fun h => e2 ⟨h.2, h.1⟩) (fun h => e1 ⟨h.2, h.1⟩))

theorem cnt_app_left (l out : List (Msg Dev)) (o : List (Set (Dot Dev))) (c : List (Msg Dev)) :
    cnt l o c ≤ cnt (l ++ out) o c := by
  unfold cnt; rw [List.countP_append]; omega

theorem pend_cons_nd {m : Msg Dev} (h : ¬ IsDelta m) (l : List (Msg Dev)) : pend (m :: l) = pend l := by
  cases m with
  | delta f s => exact absurd trivial h
  | _ => rfl

theorem pend_nd {l : List (Msg Dev)} (h : ∀ m ∈ l, ¬ IsDelta m) : pend l = vzero :=
  SyncModel.Engine.pend_nodelta h

/-- Appending messages without deltas or listings to `a → b`. -/
theorem PIp.app {cab cba : List (Msg Dev)} {sa sb : Sess Dev} {Va Vb nb : VC Dev}
    (h : PIp cab cba sa sb Va Vb nb) {out : List (Msg Dev)} (hnd : ∀ m ∈ out, ¬ IsDelta m)
    (hnl : ∀ m ∈ out, ¬ IsL m) (hup : sa.up = true) : PIp (cab ++ out) cba sa sb Va Vb nb where
  sym := h.sym
  down := by intro h'; rw [hup] at h'; cases h'
  head := by
    intro h1 h2; obtain ⟨v, dg, l, hl⟩ := h.head h1 h2; exact ⟨v, dg, l ++ out, by rw [hl]; rfl⟩
  dl := by
    intro l1 f s l2 hc
    rcases split_app hc.symm with ⟨r, hr⟩ | ⟨c, hc1, hc2⟩
    · exact h.dl l1 f s r hr
    · exact absurd trivial (hnd (.delta f s) (by rw [hc2]; simp))
  bel := by rw [pend_append, pend_nd hnd, vjoin_zero]; exact h.bel
  pipe := fun hf => le_trans (h.pipe hf) (by unfold cnt; rw [List.countP_append]; omega)
  fo := by
    intro L hL; unfold FOk; rw [lastL_append_nol cab hnl]; exact h.fo L hL

/-- The other direction: `b → a` gets messages, `b`'s session for `a` changes
only in ways that keep `a`'s outstanding listing ending. -/
theorem PIp.peer {cab cba : List (Msg Dev)} {sa sb sb' : Sess Dev} {Va Vb nb : VC Dev}
    (h : PIp cab cba sa sb Va Vb nb) (out : List (Msg Dev))
    (hup : sb'.up = sb.up) (hhe : sb'.hello = sb.hello)
    (hfi : sb'.fullIn = sb.fullIn ∨ (sb'.fullIn = none ∧ ∃ v dg, Msg.hello v dg ∈ out))
    (hack : sb'.ackOwed = sb.ackOwed ∨ (sb'.ackOwed = false ∧ ∃ v dg, Msg.ack v dg ∈ out ∧ vle nb v)) :
    PIp cab (cba ++ out) sa sb' Va Vb nb where
  sym := h.sym.trans hup.symm
  down := h.down
  head := by intro h1 h2; rw [hhe] at h2; exact h.head h1 h2
  dl := h.dl
  bel := h.bel
  pipe := by
    intro hf
    have : sb.fullIn ≠ none := by
      rcases hfi with e | ⟨e, -⟩
      · rw [← e]; exact hf
      · exact absurd e hf
    exact le_trans (h.pipe this) (cnt_app_left _ _ _ _)
  fo := by
    intro L hL
    rcases h.fo L hL with h1 | ⟨h1, h2⟩
    · exact Or.inl h1
    · refine Or.inr ⟨h1, ?_⟩
      rcases h2 with ⟨m, hm, hw⟩ | h2 | ⟨s, h2, h3⟩ | ⟨h2, h3⟩
      · exact Or.inl ⟨m, List.mem_append_left _ hm, hw⟩
      · exact Or.inr (Or.inl h2)
      · rcases hfi with e | ⟨-, v, dg, hv⟩
        · exact Or.inr (Or.inr (Or.inl ⟨s, e ▸ h2, h3⟩))
        · exact Or.inl ⟨_, List.mem_append_right _ hv, Or.inl ⟨v, dg, rfl⟩⟩
      · rcases hack with e | ⟨-, v, dg, hv, hnv⟩
        · exact Or.inr (Or.inr (Or.inr ⟨e ▸ h2, h3⟩))
        · exact Or.inl ⟨_, List.mem_append_right _ hv, Or.inr (Or.inr ⟨v, dg, rfl, vle_trans h3 hnv⟩)⟩

end Engine2
end SyncModel
