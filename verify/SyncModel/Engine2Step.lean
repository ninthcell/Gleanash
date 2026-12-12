import SyncModel.Engine2Pair

/-!
# Engine2: every step keeps the connection invariants

`Inv2` = `HA` (honesty, ids) + `PI` for every ordered pair + no session with
oneself + `DueN` on every device. `LStep.inv2`: every step keeps it;
`SReach2.inv2`: every reachable state has it. Corollaries used by the progress
proof: `no_gap` (the delta at the head of a channel is applied), the hello of
an open connection is processed before anything else on it.
-/

namespace SyncModel
namespace Engine2

open Classical
open SyncModel.Engine (Msg pend IsDelta StoreStep MsgOk StOk needed wants chSet chSet_apply
  vle_join_mono pend_append split_app vjoin_zero)
set_option linter.unusedSectionVars false

variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] {ev : Dot Dev → Event Dev Rec}

variable (ev) in
structure Inv2 (g : Sys Dev N) : Prop where
  ha : HA ev g
  pi : ∀ a b, PI g a b
  self : ∀ a, ((g.node a).sess a).up = false
  due : ∀ a, DueN (g.node a)

/-! ## Session-level helpers -/

theorem PIp.sess0 (Va Vb nb : VC Dev) : PIp ([] : List (Msg Dev)) [] sess0 sess0 Va Vb nb where
  sym := rfl
  down := fun _ => ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
  head := fun h => by cases h
  dl := fun l1 f s l2 h => by
    have : (l1 ++ Msg.delta f s :: l2).length = 0 := by rw [← h]; rfl
    simp at this
  bel := ⟨fun _ j => Nat.zero_le _, fun L h => by cases h⟩
  pipe := fun h => absurd rfl h
  fo := fun L h => by cases h

/-- All sessions `Fr`-change, vectors and `ack_need` grow, channels stay. -/
theorem PI.allFrame {g g' : Sys Dev N} (h : ∀ a b, PI g a b)
    (hs : ∀ a b, Fr ((g.node a).sess b) ((g'.node a).sess b))
    (hV : ∀ a, vle (g.node a).st.V (g'.node a).st.V) (hn : ∀ a, vle (g.node a).need (g'.node a).need)
    (hch : g'.ch = g.ch) : ∀ a b, PI g' a b :=
  fun a b => PI.frame (h a b) (hs a b) (hs b a) (hV b) (hn b) (by rw [hch]) (by rw [hch])

/-- A session that only changed fields `Fr` ignores. -/
theorem Fr.of_eq {s s' : Sess Dev} (h1 : s'.up = s.up) (h2 : s'.hello = s.hello) (h3 : s'.opt = s.opt)
    (h4 : s'.fullOut = s.fullOut) (h5 : s'.listingDue = s.listingDue) (h6 : s'.fullIn = s.fullIn)
    (h7 : s'.owe = s.owe) (h8 : s'.ackOwed = s.ackOwed) : Fr s s' :=
  ⟨h1, h2, h3, h4, h5, h6, h7, fun h => Or.inl (h8 ▸ h), fun h => h8 ▸ h⟩

theorem DueN.setSess {n : Node Dev N} (h : DueN n) {y : N} {s : Sess Dev}
    (hs : Ready s → s.dirty = false → vle n.st.V s.opt) : DueN (setSess n y s) := by
  intro z h1 h2; rw [setSess_sess] at h1 h2 ⊢; split at h1
  · rw [if_pos ‹_›] at h2 ⊢; exact hs h1 h2
  · rw [if_neg ‹_›] at h2 ⊢; exact h z h1 h2

theorem DueN.fwd (n : Node Dev N) : DueN (fwd n) := by
  intro z h1 h2; rw [fwd_sess] at h1 h2 ⊢
  split at h2
  · cases h2
  · rename_i hr; exact absurd (by rw [if_neg hr] at h1; exact h1) hr

theorem DueN.owed {n : Node Dev N} (h : DueN n) : DueN (owed n) := by
  intro z h1 h2; rw [owed_sess] at h1 h2 ⊢; split at h1
  · rename_i hr; rw [if_pos hr] at h2 ⊢; exact h z hr h2
  · rename_i hr; rw [if_neg hr] at h2 ⊢; exact h z h1 h2

/-! ## Local steps of `x` towards `y` -/

theorem put_eq (g : Sys Dev N) (x y : N) (n : Node Dev N) (out : List (Msg Dev)) :
    (put g x y n out).node x = n := by rw [put_node, if_pos rfl]

theorem Inv2.local {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} (hup : ((g.node x).sess y).up = true)
    {s' : Sess Dev} {out : List (Msg Dev)}
    (hHA : HA ev (put g x y (setSess (g.node x) y s') out))
    (hsu : s'.up = true)
    (h1 : PIp (g.ch x y ++ out) (g.ch y x) s' ((g.node y).sess x) (g.node x).st.V (g.node y).st.V
      (g.node y).need)
    (h2 : PIp (g.ch y x) (g.ch x y ++ out) ((g.node y).sess x) s' (g.node y).st.V (g.node x).st.V
      (g.node x).need)
    (hdue : Ready s' → s'.dirty = false → vle (g.node x).st.V s'.opt) :
    Inv2 ev (put g x y (setSess (g.node x) y s') out) := by
  have hxy : x ≠ y := fun h => by subst h; rw [hI.self x] at hup; cases hup
  have hny : (put g x y (setSess (g.node x) y s') out).node y = g.node y := by
    rw [put_node, if_neg (Ne.symm hxy)]
  refine ⟨hHA, ?_, ?_, ?_⟩
  · refine PI.update hxy hI.pi ?_ ?_ ?_ ?_ ?_ ?_
    · rw [put_eq]; exact ⟨fun z hz => by rw [setSess_sess, if_neg hz]; exact Fr.refl _, vle_refl _, vle_refl _⟩
    · rw [hny]; exact FrN.refl _ _
    · intro z hz _; rw [put_node, if_neg hz]
    · intro a b h _; rw [put_ch, if_neg h]
    · unfold PI; rw [put_eq, hny, put_ch, if_pos ⟨rfl, rfl⟩, put_ch, if_neg (fun h => hxy h.1.symm),
        setSess_self]; exact h1
    · unfold PI; rw [put_eq, hny, put_ch, if_neg (fun h => hxy h.1.symm), put_ch, if_pos ⟨rfl, rfl⟩,
        setSess_self]; exact h2
  · intro a; rw [put_node]; split
    · subst_vars; rw [setSess_sess, if_neg hxy]; exact hI.self _
    · exact hI.self a
  · intro a; rw [put_node]; split
    · subst_vars; exact (hI.due a).setSess hdue
    · exact hI.due a

/-- The `a → b` side of a local step that keeps `up`, `opt`, `fullOut`,
`listingDue` and only moves owed wants into answers. -/
theorem PIp.selfApp {cab cba : List (Msg Dev)} {sa sb sa' : Sess Dev} {Va Vb nb : VC Dev}
    (h : PIp cab cba sa sb Va Vb nb) {out : List (Msg Dev)} (hnd : ∀ m ∈ out, ¬ IsDelta m)
    (hnl : ∀ m ∈ out, ¬ IsL m) (hup : sa.up = true) (h1 : sa'.up = sa.up) (h2 : sa'.opt = sa.opt)
    (h3 : sa'.fullOut = sa.fullOut) (h4 : sa'.listingDue = sa.listingDue)
    (hc : cnt cba sa.owe cab ≤ cnt cba sa'.owe (cab ++ out)) : PIp (cab ++ out) cba sa' sb Va Vb nb := by
  have h' := h.app hnd hnl hup
  exact {
    sym := h1.trans h.sym
    down := fun h0 => by rw [h1, hup] at h0; cases h0
    head := fun hu => h'.head (h1 ▸ hu)
    dl := h'.dl
    bel := by unfold BelOk; rw [h2, h3]; exact h'.bel
    pipe := fun hf => le_trans (h.pipe hf) hc
    fo := by
      intro L hL; rw [h3] at hL
      rcases h'.fo L hL with e | ⟨e, z⟩
      · exact Or.inl e
      · refine Or.inr ⟨e, ?_⟩
        rcases z with z | z | z
        · exact Or.inl z
        · exact Or.inr (Or.inl (h4 ▸ z))
        · exact Or.inr (Or.inr z) }

theorem sendListing_eq (n : Node Dev N) (y : N) :
    (n.dur = n.ctr ∧ sendListing n y = ⟨setSess n y { n.sess y with fullOut := some n.st.V, opt := n.st.V, dirty := false, listingDue := false }, [.listing n.st none], false⟩) ∨
    (n.dur ≠ n.ctr ∧ sendListing n y = ⟨setSess n y { n.sess y with listingDue := true }, [], false⟩) := by
  unfold sendListing; split
  · exact Or.inl ⟨‹_›, rfl⟩
  · exact Or.inr ⟨‹_›, rfl⟩

/-- The `a → b` side after `a` sends its listing (or makes it due). -/
theorem PIp.listing {cab cba : List (Msg Dev)} {sa sb : Sess Dev} {Va Vb nb : VC Dev} {st : State Dev}
    (h : PIp cab cba sa sb Va Vb nb) (hup : sa.up = true) (hV : st.V = Va) :
    PIp (cab ++ [.listing st none]) cba { sa with fullOut := some Va, opt := Va, dirty := false, listingDue := false } sb Va Vb nb where
  sym := h.sym
  down := fun h0 => by simp only at h0; rw [hup] at h0; cases h0
  head := fun hu hh => by
    obtain ⟨v, dg, l, hl⟩ := h.head hup hh; exact ⟨v, dg, l ++ _, by rw [hl]; rfl⟩
  dl := by
    intro l1 f s l2 hc
    rcases split_app hc.symm with ⟨r, hr⟩ | ⟨c, hc1, hc2⟩
    · exact h.dl l1 f s r hr
    · cases c with
      | nil => simp at hc2
      | cons a c => simp at hc2
  bel := ⟨fun h0 => (by cases h0), fun L hL => (by cases hL; exact vle_join_left _ _)⟩
  pipe := fun hf => le_trans (h.pipe hf) (by unfold cnt; dsimp only; rw [List.countP_append]; omega)
  fo := by
    intro L hL; cases hL; left
    rw [lastL_append]; simp [lastL, hV]

theorem PIp.due {cab cba : List (Msg Dev)} {sa sb : Sess Dev} {Va Vb nb : VC Dev}
    (h : PIp cab cba sa sb Va Vb nb) (hup : sa.up = true) :
    PIp (cab ++ []) cba { sa with listingDue := true } sb Va Vb nb := by
  rw [List.append_nil]
  exact {
    sym := h.sym
    down := fun h0 => by simp only at h0; rw [hup] at h0; cases h0
    head := h.head
    dl := h.dl
    bel := h.bel
    pipe := h.pipe
    fo := by
      intro L hL
      rcases h.fo L hL with e | ⟨e, -⟩
      · exact Or.inl e
      · exact Or.inr ⟨e, Or.inr (Or.inl rfl)⟩ }

theorem LStep.tick_inv {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} (hr : Ready ((g.node x).sess y))
    (hd : ((g.node x).sess y).dirty = true) (hfo : ((g.node x).sess y).fullOut = none)
    (hHA : HA ev (put g x y (tickRes (g.node x) y).n (tickRes (g.node x) y).out)) :
    Inv2 ev (put g x y (tickRes (g.node x) y).n (tickRes (g.node x) y).out) := by
  have P := hI.pi x y; have Q := hI.pi y x
  unfold PI at P Q
  set n := g.node x with hn
  have hup := hr.1
  unfold tickRes at hHA ⊢
  by_cases c1 : n.dur ≠ n.ctr
  · rw [if_pos c1] at hHA ⊢
    have e : n = setSess n y (n.sess y) := by
      simp only [setSess, Function.update_eq_self]
    have e2 : (g.ch x y ++ []) = g.ch x y := List.append_nil _
    rw [e] at hHA ⊢
    refine hI.local hup hHA hup (by rw [e2]; exact P) (by rw [e2]; exact Q) (fun _ h => by rw [hd] at h; cases h)
  rw [if_neg c1] at hHA ⊢
  push Not at c1
  by_cases c2 : ¬ vle n.st.H (n.sess y).opt
  · rw [if_pos c2] at hHA ⊢
    unfold sendListing at hHA ⊢; rw [if_pos c1] at hHA ⊢
    refine hI.local hup hHA hup (P.listing hup rfl) ?_ (fun _ _ => vle_refl _)
    exact Q.peer _ rfl rfl (Or.inl rfl) (Or.inl rfl)
  rw [if_neg c2] at hHA ⊢
  by_cases c3 : vle n.st.V (n.sess y).opt
  · rw [if_pos c3] at hHA ⊢
    have e2 : (g.ch x y ++ []) = g.ch x y := List.append_nil _
    refine hI.local hup hHA hup ?_ ?_ (fun _ _ => c3)
    · exact P.selfApp (out := []) (by simp) (by simp) hup rfl rfl rfl rfl (by rw [e2])
    · exact Q.peer _ rfl rfl (Or.inl rfl) (Or.inl rfl)
  rw [if_neg c3] at hHA ⊢
  refine hI.local hup hHA hup ?_ ?_ (fun _ _ => vle_join_right _ _)
  · have hbel := P.bel.1 hfo
    exact {
      sym := P.sym
      down := fun h0 => by simp only at h0; rw [hup] at h0; cases h0
      head := fun hu hh => by
        obtain ⟨v, dg, l, hl⟩ := P.head hup hh; exact ⟨v, dg, l ++ _, by rw [hl]; rfl⟩
      dl := by
        intro l1 f s l2 hc
        rcases split_app hc.symm with ⟨r, hr'⟩ | ⟨c, hc1, hc2⟩
        · exact P.dl l1 f s r hr'
        · cases c with
          | nil =>
            simp only [List.nil_append, List.cons.injEq, Msg.delta.injEq] at hc2
            obtain ⟨⟨rfl, rfl⟩, -⟩ := hc2
            rw [hc1, List.append_nil]; exact hbel
          | cons a c => simp at hc2
      bel := by
        refine ⟨fun _ => ?_, fun L h => (by simp only at h; rw [hfo] at h; cases h)⟩
        rw [pend_append]
        simp only [pend, vjoin_zero]
        exact join_vle (vle_trans hbel (vle_join_mono (vle_refl _) (vle_join_left _ _)))
          (fun j => by simp only [vjoin]; omega)
      pipe := fun hf => le_trans (P.pipe hf) (by unfold cnt; rw [List.countP_append]; simp [isAns])
      fo := fun L h => by simp only at h; rw [hfo] at h; cases h }
  · exact Q.peer _ rfl rfl (Or.inl rfl) (Or.inl rfl)

theorem up_of_owe {cab cba : List (Msg Dev)} {sa sb : Sess Dev} {Va Vb nb : VC Dev}
    (h : PIp cab cba sa sb Va Vb nb) (hne : sa.owe ≠ [] ∨ sa.listingDue = true ∨ cab ≠ []) :
    sa.up = true := by
  cases hu : sa.up
  · obtain ⟨h1, h2, h3, -⟩ := h.down hu
    rcases hne with e | e | e
    · exact absurd h2 e
    · rw [h3] at e; cases e
    · exact absurd h1 e
  · rfl

theorem DueN.congr {n n' : Node Dev N} (h : DueN n) (hV : n'.st.V = n.st.V) (hs : n'.sess = n.sess) :
    DueN n' := by intro z; rw [hV, hs]; exact h z

theorem Inv2.serve {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} {w : Set (Dot Dev)}
    {rest : List (Set (Dot Dev))} (ho : ((g.node x).sess y).owe = w :: rest)
    (hHA : HA ev (put g x y (serveRes (g.node x) y w rest).n (serveRes (g.node x) y w rest).out)) :
    Inv2 ev (put g x y (serveRes (g.node x) y w rest).n (serveRes (g.node x) y w rest).out) := by
  have P := hI.pi x y; have Q := hI.pi y x; unfold PI at P Q
  have hup := up_of_owe P (Or.inl (by rw [ho]; simp))
  unfold serveRes at hHA ⊢
  refine hI.local hup hHA hup ?_ (Q.peer _ rfl rfl (Or.inl rfl) (Or.inl rfl)) (fun h1 h2 => hI.due x y h1 h2)
  refine P.selfApp (by intro m hm; simp only [List.mem_singleton] at hm; subst hm; split <;> simp [IsDelta])
    (by intro m hm; simp only [List.mem_singleton] at hm; subst hm; split <;> simp [IsL]) hup rfl rfl rfl rfl ?_
  unfold cnt; dsimp only; rw [ho, List.countP_append]
  simp only [List.length_cons]
  have : List.countP isAns [if w ⊆ (g.node x).st.vers then Msg.data w else Msg.gone] = 1 := by
    split <;> rfl
  omega

theorem Inv2.listDue {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} (hl : ((g.node x).sess y).listingDue = true)
    (hd : (g.node x).dur = (g.node x).ctr)
    (hHA : HA ev (put g x y (sendListing (g.node x) y).n (sendListing (g.node x) y).out)) :
    Inv2 ev (put g x y (sendListing (g.node x) y).n (sendListing (g.node x) y).out) := by
  have P := hI.pi x y; have Q := hI.pi y x; unfold PI at P Q
  have hup := up_of_owe P (Or.inr (Or.inl hl))
  unfold sendListing at hHA ⊢; rw [if_pos hd] at hHA ⊢
  exact hI.local hup hHA hup (P.listing hup rfl) (Q.peer _ rfl rfl (Or.inl rfl) (Or.inl rfl))
    (fun _ _ => vle_refl _)

theorem Inv2.ackDue {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} (hr : Ready ((g.node x).sess y))
    (hn : vle (g.node x).need (g.node x).dv)
    (hHA : HA ev (put g x y (ackRes (g.node x) y).n (ackRes (g.node x) y).out)) :
    Inv2 ev (put g x y (ackRes (g.node x) y).n (ackRes (g.node x) y).out) := by
  have P := hI.pi x y; have Q := hI.pi y x; unfold PI at P Q
  unfold ackRes at hHA ⊢
  refine hI.local hr.1 hHA hr.1 ?_ ?_ (fun h1 h2 => hI.due x y h1 h2)
  · refine P.selfApp (by simp [IsDelta]) (by simp [IsL]) hr.1 rfl rfl rfl rfl ?_
    unfold cnt; dsimp only; rw [List.countP_append]; omega
  · exact Q.peer _ rfl rfl (Or.inl rfl) (Or.inr ⟨rfl, _, none, List.mem_singleton_self _, hn⟩)

theorem Inv2.stall {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} (hup : ((g.node x).sess y).up = true)
    (hHA : HA ev (put g x y (stallRes (g.node x) y).n (stallRes (g.node x) y).out)) :
    Inv2 ev (put g x y (stallRes (g.node x) y).n (stallRes (g.node x) y).out) := by
  have P := hI.pi x y; have Q := hI.pi y x; unfold PI at P Q
  unfold stallRes at hHA ⊢
  refine hI.local hup hHA hup ?_ ?_ (fun h1 h2 => hI.due x y h1 h2)
  · refine P.selfApp (by simp [IsDelta]) (by simp [IsL]) hup rfl rfl rfl rfl ?_
    unfold cnt; dsimp only; rw [List.countP_append]; omega
  · exact Q.peer _ rfl rfl (Or.inr ⟨rfl, _, none, List.mem_singleton_self _⟩) (Or.inl rfl)

theorem Inv2.setNode {g : Sys Dev N} (hI : Inv2 ev g) {x : N} {n : Node Dev N}
    (hHA : HA ev (setNode g x n)) (hs : ∀ z, Fr ((g.node x).sess z) (n.sess z))
    (hV : vle (g.node x).st.V n.st.V) (hn : vle (g.node x).need n.need) (hd : DueN n) :
    Inv2 ev (setNode g x n) := by
  refine ⟨hHA, PI.allFrame hI.pi ?_ ?_ ?_ rfl, ?_, ?_⟩
  · intro a b; rw [setNode_node]; split
    · subst_vars; exact hs b
    · exact Fr.refl _
  · intro a; rw [setNode_node]; split
    · subst_vars; exact hV
    · exact vle_refl _
  · intro a; rw [setNode_node]; split
    · subst_vars; exact hn
    · exact vle_refl _
  · intro a; rw [setNode_node]; split
    · subst_vars; rw [(hs a).up]; exact hI.self a
    · exact hI.self a
  · intro a; rw [setNode_node]; split
    · subst_vars; exact hd
    · exact hI.due a

theorem Inv2.up {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} (hxy : x ≠ y)
    (h1 : ((g.node x).sess y).up = false) (h2 : ((g.node y).sess x).up = false)
    (hHA : HA ev (upSys g x y)) : Inv2 ev (upSys g x y) := by
  have nx : (upSys g x y).node x = setSess (g.node x) y { up := true } := by simp [upSys]
  have ny : (upSys g x y).node y = setSess (g.node y) x { up := true } := by
    simp [upSys, Ne.symm hxy]
  have mk : ∀ (dv : VC Dev) (Va Vb nb : VC Dev) (cba : List (Msg Dev)),
      (∀ m ∈ cba, ∃ v dg, m = Msg.hello v dg) →
      PIp [Msg.hello dv none] cba ({ up := true } : Sess Dev) { up := true } Va Vb nb := by
    intro dv Va Vb nb cba hc
    exact {
      sym := rfl
      down := fun h => by cases h
      head := fun _ _ => ⟨dv, none, [], rfl⟩
      dl := fun l1 f s l2 h => by
        cases l1 with
        | nil => simp at h
        | cons a l => cases l <;> simp at h
      bel := ⟨fun _ j => Nat.zero_le _, fun L h => by cases h⟩
      pipe := fun h => absurd rfl h
      fo := fun L h => by cases h }
  refine ⟨hHA, ?_, ?_, ?_⟩
  · refine PI.update hxy hI.pi ?_ ?_ ?_ ?_ ?_ ?_
    · rw [nx]; exact ⟨fun z hz => by rw [setSess_sess, if_neg hz]; exact Fr.refl _, vle_refl _, vle_refl _⟩
    · rw [ny]; exact ⟨fun z hz => by rw [setSess_sess, if_neg hz]; exact Fr.refl _, vle_refl _, vle_refl _⟩
    · intro z hz hz'; simp [upSys, hz, hz']
    · intro a b e1 e2; simp only [upSys]; rw [if_neg e1, if_neg e2]
    · unfold PI; rw [nx, ny, setSess_self, setSess_self]
      simp only [upSys, true_and, if_pos, Ne.symm hxy, false_and, if_false]
      exact mk _ _ _ _ _ (by intro m hm; simp only [List.mem_singleton] at hm; exact ⟨_, _, hm⟩)
    · unfold PI; rw [nx, ny, setSess_self, setSess_self]
      simp only [upSys, hxy, Ne.symm hxy, false_and, if_false, and_self, if_true]
      exact mk _ _ _ _ _ (by intro m hm; simp only [List.mem_singleton] at hm; exact ⟨_, _, hm⟩)
  · intro a; simp only [upSys]; split
    · subst_vars; rw [setSess_sess, if_neg hxy]; exact hI.self _
    · split
      · subst_vars; rw [setSess_sess, if_neg (Ne.symm hxy)]; exact hI.self _
      · exact hI.self a
  · intro a; simp only [upSys]; split
    · subst_vars; exact (hI.due _).setSess (fun h _ => by cases h.2)
    · split
      · subst_vars; exact (hI.due _).setSess (fun h _ => by cases h.2)
      · exact hI.due a

theorem PI.reset {g : Sys Dev N} {a b : N} (h1 : (g.node a).sess b = sess0) (h2 : (g.node b).sess a = sess0)
    (h3 : g.ch a b = []) (h4 : g.ch b a = []) : PI g a b := by
  unfold PI; rw [h1, h2, h3, h4]; exact PIp.sess0 _ _ _

theorem Inv2.down {g : Sys Dev N} (hI : Inv2 ev g) (x y : N) (hHA : HA ev (downSys g x y)) :
    Inv2 ev (downSys g x y) := by
  have hnode : ∀ z, (downSys g x y).node z =
      if z = x then setSess (g.node x) y sess0 else if z = y then setSess (g.node y) x sess0 else g.node z :=
    fun z => rfl
  have hs : ∀ a b, ((downSys g x y).node a).sess b =
      if (a = x ∧ b = y) ∨ (a = y ∧ b = x) then sess0 else (g.node a).sess b := by
    intro a b; rw [hnode]
    by_cases ha : a = x
    · subst ha; rw [if_pos rfl, setSess_sess]
      by_cases hb : b = y
      · subst hb; simp
      · rw [if_neg hb]; by_cases hab : a = y ∧ b = a
        · exact absurd (hab.2.trans hab.1) hb
        · rw [if_neg (by tauto)]
    · rw [if_neg ha]; by_cases ha' : a = y
      · subst ha'; rw [if_pos rfl, setSess_sess]
        by_cases hb : b = x
        · subst hb; simp
        · rw [if_neg hb, if_neg (by tauto)]
      · rw [if_neg ha', if_neg (by tauto)]
  have hc : ∀ a b, (downSys g x y).ch a b = if (a = x ∧ b = y) ∨ (a = y ∧ b = x) then [] else g.ch a b :=
    fun a b => rfl
  have hV : ∀ z, ((downSys g x y).node z).st = (g.node z).st ∧ ((downSys g x y).node z).need = (g.node z).need := by
    intro z; rw [hnode]; split
    · subst_vars; exact ⟨rfl, rfl⟩
    · split <;> (subst_vars; exact ⟨rfl, rfl⟩)
  refine ⟨hHA, fun a b => ?_, fun a => ?_, fun a => ?_⟩
  · by_cases e : (a = x ∧ b = y) ∨ (a = y ∧ b = x)
    · refine PI.reset (by rw [hs, if_pos e]) (by rw [hs, if_pos (by tauto)]) (by rw [hc, if_pos e])
        (by rw [hc, if_pos (by tauto)])
    · have e' : ¬ ((b = x ∧ a = y) ∨ (b = y ∧ a = x)) := by tauto
      refine PI.frame (hI.pi a b) (by rw [hs, if_neg e]; exact Fr.refl _) (by rw [hs, if_neg e']; exact Fr.refl _)
        (by rw [(hV b).1]; exact vle_refl _) (by rw [(hV b).2]; exact vle_refl _)
        (by rw [hc, if_neg e]) (by rw [hc, if_neg e'])
  · rw [hs]; split
    · rfl
    · exact hI.self a
  · intro z h1 h2; rw [hs] at h1 h2 ⊢; rw [(hV a).1]
    split at h1
    · exact absurd h1.1 (by simp [sess0])
    · rw [if_neg ‹_›] at h2 ⊢; exact hI.due a z h1 h2

theorem Inv2.rot {g : Sys Dev N} (hI : Inv2 ev g) (x : N) (d : Dev) (hHA : HA ev (rotSys g x d)) :
    Inv2 ev (rotSys g x d) := by
  have hs : ∀ a b, ((rotSys g x d).node a).sess b = if a = x ∨ b = x then sess0 else (g.node a).sess b := by
    intro a b; simp only [rotSys]; split
    · simp [*]
    · rw [setSess_sess]; split
      · simp [*]
      · rw [if_neg (by tauto)]
  have hc : ∀ a b, (rotSys g x d).ch a b = if a = x ∨ b = x then [] else g.ch a b := fun a b => rfl
  have hV : ∀ z, ((rotSys g x d).node z).st = (g.node z).st ∧ ((rotSys g x d).node z).need = (g.node z).need := by
    intro z; simp only [rotSys]; split
    · subst_vars; exact ⟨rfl, rfl⟩
    · exact ⟨rfl, rfl⟩
  refine ⟨hHA, fun a b => ?_, fun a => ?_, fun a => ?_⟩
  · by_cases e : a = x ∨ b = x
    · exact PI.reset (by rw [hs, if_pos e]) (by rw [hs, if_pos (by tauto)]) (by rw [hc, if_pos e])
        (by rw [hc, if_pos (by tauto)])
    · have e' : ¬ (b = x ∨ a = x) := by tauto
      exact PI.frame (hI.pi a b) (by rw [hs, if_neg e]; exact Fr.refl _) (by rw [hs, if_neg e']; exact Fr.refl _)
        (by rw [(hV b).1]; exact vle_refl _) (by rw [(hV b).2]; exact vle_refl _)
        (by rw [hc, if_neg e]) (by rw [hc, if_neg e'])
  · rw [hs]; split
    · rfl
    · exact hI.self a
  · intro z h1 h2; rw [hs] at h1 h2 ⊢; rw [(hV a).1]
    split at h1
    · exact absurd h1.1 (by simp [sess0])
    · rw [if_neg ‹_›] at h2 ⊢; exact hI.due a z h1 h2

/-! ## Delivery -/

theorem PIp.recvP {m : Msg Dev} {rest cyx out : List (Msg Dev)} {sx sy s' : Sess Dev}
    {Vx Vy V'y ny n'y : VC Dev}
    (P : PIp (m :: rest) cyx sx sy Vx Vy ny) (hupx : sx.up = true)
    (hup : s'.up = sy.up) (hhe : s'.hello = true) (hV : vle (vjoin Vy (pend [m])) V'y)
    (hpipe : s'.fullIn ≠ none → 1 ≤ cnt (cyx ++ out) sx.owe rest)
    (hfo : ∀ L, sx.fullOut = some L → FOk rest (cyx ++ out) sx s' n'y L) :
    PIp rest (cyx ++ out) sx s' Vx V'y n'y where
  sym := P.sym.trans hup.symm
  down := fun h => by rw [hupx] at h; cases h
  head := fun _ h => by rw [hhe] at h; cases h
  dl := by
    intro l1 f s l2 hc
    have := P.dl (m :: l1) f s l2 (by rw [hc]; rfl)
    refine vle_trans this ?_
    have e : pend (m :: l1) = vjoin (pend [m]) (pend l1) := pend_append [m] l1
    rw [e]; intro j; have := hV j; simp only [vjoin] at this ⊢; omega
  bel := by
    refine P.bel.mono ?_
    have e : pend (m :: rest) = vjoin (pend [m]) (pend rest) := pend_append [m] rest
    rw [e]; intro j; have := hV j; simp only [vjoin] at this ⊢; omega
  pipe := hpipe
  fo := hfo

theorem PIp.recvQ {m : Msg Dev} {rest cyx out : List (Msg Dev)} {sx sy s' : Sess Dev}
    {Vx Vy V'y nx : VC Dev}
    (Q : PIp cyx (m :: rest) sy sx Vy Vx nx) (hupy : sy.up = true) (hup : s'.up = sy.up)
    (hnd : ∀ k ∈ out, ¬ IsDelta k)
    (howe : cnt (m :: rest) sy.owe cyx ≤ cnt rest s'.owe (cyx ++ out))
    (hbel : BelOk s' (vjoin Vx (pend cyx)))
    (hfo : ∀ L, s'.fullOut = some L → FOk (cyx ++ out) rest s' sx nx L) :
    PIp (cyx ++ out) rest s' sx V'y Vx nx where
  sym := hup.trans Q.sym
  down := fun h => by rw [hup, hupy] at h; cases h
  head := by
    intro _ h; obtain ⟨v, dg, l, hl⟩ := Q.head hupy h; exact ⟨v, dg, l ++ out, by rw [hl]; rfl⟩
  dl := by
    intro l1 f s l2 hc
    rcases split_app hc.symm with ⟨r, hr⟩ | ⟨c, hc1, hc2⟩
    · exact Q.dl l1 f s r hr
    · exact absurd trivial (hnd (.delta f s) (by rw [hc2]; simp))
  bel := by rw [pend_append, pend_nd hnd, vjoin_zero]; exact hbel
  pipe := fun hf => le_trans (Q.pipe hf) howe
  fo := hfo

def IsW : Msg Dev → Prop
  | .hello _ _ => True
  | .fullReq => True
  | .ack _ _ => True
  | _ => False

/-- `x`'s outstanding listing, `m` from `x` delivered, not a listing; `y` keeps
what it is fetching (or finishes it into an ack owed / a `full_req` back). -/
theorem FOk.keepP {m : Msg Dev} {rest cyx out : List (Msg Dev)} {sx sy s' : Sess Dev} {ny n'y L : VC Dev}
    (h : FOk (m :: rest) cyx sx sy ny L) (hm : ¬ IsL m) (hn : vle ny n'y)
    (hfi : ∀ s, sy.fullIn = some s → s.V = L →
      (s'.fullIn = some s) ∨ (s'.ackOwed = true ∧ vle L n'y) ∨ Msg.fullReq ∈ out)
    (hack : sy.ackOwed = true → s'.ackOwed = true) :
    FOk rest (cyx ++ out) sx s' n'y L := by
  have e : lastL (m :: rest) = lastL rest := by
    simp only [lastL]; cases m <;> simp_all [IsL]
  unfold FOk at h ⊢; rw [e] at h
  rcases h with h | ⟨h1, h2⟩
  · exact Or.inl h
  · refine Or.inr ⟨h1, ?_⟩
    rcases h2 with ⟨k, hk, hw⟩ | h2 | ⟨s, h2, h3⟩ | ⟨h2, h3⟩
    · exact Or.inl ⟨k, List.mem_append_left _ hk, hw⟩
    · exact Or.inr (Or.inl h2)
    · rcases hfi s h2 h3 with e | e | e
      · exact Or.inr (Or.inr (Or.inl ⟨s, e, h3⟩))
      · exact Or.inr (Or.inr (Or.inr e))
      · exact Or.inl ⟨_, List.mem_append_right _ e, Or.inr (Or.inl rfl)⟩
    · exact Or.inr (Or.inr (Or.inr ⟨hack h2, vle_trans h3 hn⟩))

/-- `y`'s outstanding listing, `m` from `x` delivered, `m` not a hello, `full_req`
or ack (those are handled where `fullOut` changes). -/
theorem FOk.keepQ {m : Msg Dev} {rest cyx out : List (Msg Dev)} {sx sy s' : Sess Dev} {nx L : VC Dev}
    (h : FOk cyx (m :: rest) sy sx nx L) (hm : ¬ IsW m) (hnl : ∀ k ∈ out, ¬ IsL k)
    (hld : sy.listingDue = true → s'.listingDue = true) :
    FOk (cyx ++ out) rest s' sx nx L := by
  unfold FOk at h ⊢; rw [lastL_append_nol cyx hnl]
  rcases h with h | ⟨h1, h2⟩
  · exact Or.inl h
  · refine Or.inr ⟨h1, ?_⟩
    rcases h2 with ⟨k, hk, hw⟩ | h2 | h2 | h2
    · rcases List.mem_cons.1 hk with rfl | hk
      · rcases hw with ⟨v, dg, rfl⟩ | rfl | ⟨v, dg, rfl, -⟩ <;> exact absurd trivial hm
      · exact Or.inl ⟨k, hk, hw⟩
    · exact Or.inr (Or.inl (hld h2))
    · exact Or.inr (Or.inr (Or.inl h2))
    · exact Or.inr (Or.inr (Or.inr h2))

theorem cnt_cons_nw {m : Msg Dev} (hm : isWant m = false) (rest : List (Msg Dev)) (o : List (Set (Dot Dev)))
    (c : List (Msg Dev)) : cnt (m :: rest) o c = cnt rest o c := by
  unfold cnt; rw [List.countP_cons]; simp [hm]

theorem cnt_cab_cons_na {m : Msg Dev} (hm : isAns m = false) (cba : List (Msg Dev)) (o : List (Set (Dot Dev)))
    (rest : List (Msg Dev)) : cnt cba o (m :: rest) = cnt cba o rest := by
  unfold cnt; rw [List.countP_cons]; simp [hm]

/-- Applying `vs` from `x` at `y` (a delta or a full reconcile): the session
for `x` after `after_apply`. -/
theorem afterApply_sess {n : Node Dev N} {x : N} {vs : VC Dev} (hr : Ready (n.sess x))
    (hno : ¬ n.ctr < n.st.V n.id) :
    (afterApply n x vs).n = fwd (owed { setSess n x { n.sess x with opt := vjoin (n.sess x).opt vs } with need := vjoin n.need vs }) ∧ (afterApply n x vs).out = [] ∧
    ((afterApply n x vs).n.sess x) = { n.sess x with opt := vjoin (n.sess x).opt vs, ackOwed := true, dirty := true } := by
  unfold afterApply; dsimp only; rw [if_neg (by simpa using hno)]
  refine ⟨rfl, rfl, ?_⟩
  rw [fwd_sess, owed_sess]; simp only [setSess_self]
  simp [Ready, hr.1, hr.2]

theorem afterApply_fr {n : Node Dev N} {x : N} {vs : VC Dev} (hno : ¬ n.ctr < n.st.V n.id) (z : N) (hz : z ≠ x) :
    Fr (n.sess z) ((afterApply n x vs).n.sess z) := by
  unfold afterApply; dsimp only; rw [if_neg (by simpa using hno)]
  refine Fr.trans ?_ (Fr.fwd _ z)
  refine Fr.trans ?_ (Fr.owed _ z)
  show Fr (n.sess z) ((setSess n x _).sess z)
  rw [setSess_sess, if_neg hz]; exact Fr.refl _

theorem DueN.afterApply {n : Node Dev N} {x : N} {vs : VC Dev} (hno : ¬ n.ctr < n.st.V n.id) :
    DueN (afterApply n x vs).n := by
  unfold SyncModel.Engine2.afterApply; dsimp only; rw [if_neg (by simpa using hno)]; exact DueN.fwd _

theorem BelOk.join {s s' : Sess Dev} {W v : VC Dev} (h : BelOk s W) (h1 : s'.opt = vjoin s.opt v)
    (h2 : s'.fullOut = s.fullOut) (hv : vle v W) : BelOk s' W := by
  refine ⟨fun h0 => ?_, fun L h0 => ?_⟩
  · rw [h2] at h0; rw [h1]; exact join_vle (h.1 h0) hv
  · rw [h2] at h0; rw [h1]; exact join_vle (h.2 L h0) (vle_trans hv (vle_join_right _ _))

theorem BelOk.same {s s' : Sess Dev} {W : VC Dev} (h : BelOk s W) (h1 : s'.opt = s.opt)
    (h2 : s'.fullOut = s.fullOut) : BelOk s' W := by
  unfold BelOk; rw [h1, h2]; exact h

/-- What delivering one message does, in the form `Inv2` needs. -/
structure DOK (g : Sys Dev N) (x y : N) (rest : List (Msg Dev)) (r : Res Dev N) : Prop where
  fr : ∀ z, z ≠ x → Fr ((g.node y).sess z) (r.n.sess z)
  V : vle (g.node y).st.V r.n.st.V
  need : vle (g.node y).need r.n.need
  P : PIp rest (g.ch y x ++ r.out) ((g.node x).sess y) (r.n.sess x) (g.node x).st.V r.n.st.V r.n.need
  Q : PIp (g.ch y x ++ r.out) rest (r.n.sess x) ((g.node x).sess y) r.n.st.V (g.node x).st.V (g.node x).need
  due : DueN r.n

theorem Inv2.deliver_of {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} {rest : List (Msg Dev)} {r : Res Dev N}
    (hxy : x ≠ y) (hHA : HA ev (put ⟨g.node, chSet g.ch x y rest⟩ y x r.n r.out))
    (h : DOK g x y rest r) : Inv2 ev (put ⟨g.node, chSet g.ch x y rest⟩ y x r.n r.out) := by
  have nx : (put ⟨g.node, chSet g.ch x y rest⟩ y x r.n r.out).node x = g.node x := by
    rw [put_node, if_neg hxy]
  have ny : (put ⟨g.node, chSet g.ch x y rest⟩ y x r.n r.out).node y = r.n := by rw [put_node, if_pos rfl]
  have cxy : (put ⟨g.node, chSet g.ch x y rest⟩ y x r.n r.out).ch x y = rest := by
    rw [put_ch, if_neg (fun h => hxy h.1)]; simp only [chSet_apply, and_self, if_true]
  have cyx : (put ⟨g.node, chSet g.ch x y rest⟩ y x r.n r.out).ch y x = g.ch y x ++ r.out := by
    rw [put_ch, if_pos ⟨rfl, rfl⟩]; simp only [chSet_apply]; rw [if_neg (fun h => hxy h.1.symm)]
  refine ⟨hHA, ?_, ?_, ?_⟩
  · refine PI.update (Ne.symm hxy) (x := y) (y := x) hI.pi ?_ ?_ ?_ ?_ ?_ ?_
    · rw [ny]; exact ⟨h.fr, h.V, h.need⟩
    · rw [nx]; exact FrN.refl _ _
    · intro z h1 h2; rw [put_node, if_neg h1]
    · intro a b e1 e2; rw [put_ch, if_neg e1]; simp only [chSet_apply]; rw [if_neg e2]
    · unfold PI; rw [ny, nx, cyx, cxy]; exact h.Q
    · unfold PI; rw [ny, nx, cyx, cxy]; exact h.P
  · intro a; rw [put_node]; split
    · subst_vars; rw [(h.fr a (Ne.symm hxy)).up]; exact hI.self a
    · exact hI.self a
  · intro a; rw [put_node]; split
    · subst_vars; exact h.due
    · exact hI.due a

theorem dok_set {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} {rest out : List (Msg Dev)} {s' : Sess Dev}
    (hP : PIp rest (g.ch y x ++ out) ((g.node x).sess y) s' (g.node x).st.V (g.node y).st.V (g.node y).need)
    (hQ : PIp (g.ch y x ++ out) rest s' ((g.node x).sess y) (g.node y).st.V (g.node x).st.V (g.node x).need)
    (hD : Ready s' → s'.dirty = false → vle (g.node y).st.V s'.opt) :
    DOK g x y rest ⟨setSess (g.node y) x s', out, false⟩ where
  fr z hz := by simp only; rw [setSess_sess, if_neg hz]; exact Fr.refl _
  V := vle_refl _
  need := vle_refl _
  P := by simp only [setSess_self, setSess_st, setSess_need]; exact hP
  Q := by simp only [setSess_self, setSess_st]; exact hQ
  due := (hI.due y).setSess hD

macro "cnt_tac" : tactic => `(tactic| (unfold cnt; (try dsimp only); (try split_ifs) <;> simp [List.countP_cons, List.countP_append, isWant, isAns] <;> omega))

/-- Applying a full reconcile of `s` (from `x`) at `y`, the parts `DOK` needs. -/
theorem full_parts {g : Sys Dev N} {x y : N} {s : State Dev} (hh : Ready ((g.node y).sess x))
    (hno : ¬ (g.node y).ctr < (vjoin (g.node y).st.V s.V) (g.node y).id) :
    let r := afterApply { setSess (g.node y) x { (g.node y).sess x with fullIn := none } with
        st := full ev (setSess (g.node y) x { (g.node y).sess x with fullIn := none }).st s } x s.V
    r.out = [] ∧ r.n.sess x = { (g.node y).sess x with fullIn := none, opt := vjoin ((g.node y).sess x).opt s.V, ackOwed := true, dirty := true } ∧ r.n.st.V = vjoin (g.node y).st.V s.V ∧
      r.n.need = vjoin (g.node y).need s.V ∧ (∀ z, z ≠ x → Fr ((g.node y).sess z) (r.n.sess z)) ∧ DueN r.n := by
  intro r
  set n0 := setSess (g.node y) x { (g.node y).sess x with fullIn := none }
  have hr0 : Ready (n0.sess x) := by simp only [n0, setSess_self]; exact hh
  have hno' : ¬ ({ n0 with st := full ev (setSess (g.node y) x { (g.node y).sess x with fullIn := none }).st s } : Node Dev N).ctr <
      ({ n0 with st := full ev (setSess (g.node y) x { (g.node y).sess x with fullIn := none }).st s } : Node Dev N).st.V
        ({ n0 with st := full ev (setSess (g.node y) x { (g.node y).sess x with fullIn := none }).st s } : Node Dev N).id := hno
  obtain ⟨e1, e2, e3⟩ := afterApply_sess (n := { n0 with st := full ev (setSess (g.node y) x { (g.node y).sess x with fullIn := none }).st s }) (x := x)
    (vs := s.V) hr0 hno'
  refine ⟨e2, by rw [e3]; simp [n0], by simp only [r]; rw [afterApply_st]; rfl, by simp only [r]; rw [e1]; rfl,
    fun z hz => ?_, DueN.afterApply (n := { n0 with st := full ev (setSess (g.node y) x { (g.node y).sess x with fullIn := none }).st s }) (vs := s.V) hno'⟩
  refine Fr.trans ?_ (afterApply_fr (n := { n0 with st := full ev (setSess (g.node y) x { (g.node y).sess x with fullIn := none }).st s }) (vs := s.V) hno' z hz)
  show Fr _ (n0.sess z); simp only [n0, setSess_sess, if_neg hz]; exact Fr.refl _

theorem Inv2.dok {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} {m : Msg Dev} {rest : List (Msg Dev)}
    (hxy : x ≠ y) (hch : g.ch x y = m :: rest) (sa : Bool) : DOK g x y rest (recv ev (g.node y) x m sa) := by
  have P := hI.pi x y; have Q := hI.pi y x; unfold PI at P Q; rw [hch] at P Q
  have hupx : ((g.node x).sess y).up = true := up_of_owe P (Or.inr (Or.inr (by simp)))
  have hupy : ((g.node y).sess x).up = true := P.sym ▸ hupx
  have hhel : ¬ IsW m ∨ (∀ v dg, m ≠ .hello v dg) → ((g.node y).sess x).hello = true := by
    intro h0; by_contra hh; rw [Bool.not_eq_true] at hh
    obtain ⟨v, dg, l, hl⟩ := P.head hupx hh
    cases hl; rcases h0 with h0 | h0
    · exact h0 trivial
    · exact h0 v dg rfl
  have hmV : MV (g.node x).st.V m := hI.ha.msg x y m (by rw [hch]; exact List.mem_cons_self)
  have hmOk : MsgOk ev m := hI.ha.good.ch x y m (by rw [hch]; exact List.mem_cons_self)
  have hidc := hI.ha.idc y
  have hidok := hI.ha.idok y x
  have hready : ∀ (_ : ((g.node y).sess x).hello = true), Ready ((g.node y).sess x) := fun h => ⟨hupy, h⟩
  have hno : ∀ s : State Dev, vle s.V (g.node x).st.V →
      ¬ (g.node y).ctr < (vjoin (g.node y).st.V s.V) (g.node y).id := by
    intro s hs; simp only [vjoin, not_lt]; have := hs (g.node y).id; omega
  cases m with
  | hello v dg =>
    have hv : ¬ (g.node y).ctr < v (g.node y).id := by simp only [MV] at hmV; have := hmV (g.node y).id; omega
    simp only [recv, if_neg hv]
    refine dok_set hI ?_ ?_ (fun _ h => by cases h)
    · refine P.recvP hupx rfl rfl (by simp [pend, vjoin_zero]; exact vle_refl _) ?_ ?_
      · intro hf; refine le_trans (P.pipe hf) ?_; cnt_tac
      · intro L hL; exact FOk.keepP (P.fo L hL) (by simp [IsL]) (vle_refl _)
          (fun s h1 _ => Or.inl h1) id
    · refine Q.recvQ hupy rfl ?_ ?_ ?_ ?_
      · intro k hk; split at hk
        · simp only [List.mem_singleton] at hk; subst hk; simp [IsDelta]
        · simp at hk
      · split <;> cnt_tac
      · exact ⟨fun _ => vle_trans hmV (vle_join_left _ _), fun L h => by cases h⟩
      · intro L h; cases h
  | delta f s =>
    have hh := hhel (Or.inl (by simp [IsW]))
    have hf : vle f (g.node y).st.V := by
      have := P.dl [] f s rest rfl; simpa [pend, vjoin_zero] using this
    have hsV : vle s.V (g.node x).st.V := hmV
    simp only [recv, show ((g.node y).sess x).hello = true from hh, Bool.true_eq_false, if_false, if_pos hf]
    have hno' : ¬ ({ g.node y with st := delta ev (g.node y).st s f } : Node Dev N).ctr <
        ({ g.node y with st := delta ev (g.node y).st s f } : Node Dev N).st.V
          ({ g.node y with st := delta ev (g.node y).st s f } : Node Dev N).id := hno s hsV
    obtain ⟨e1, e2, e3⟩ := afterApply_sess (n := { g.node y with st := delta ev (g.node y).st s f })
      (x := x) (vs := s.V) (hready hh) hno'
    have hVe : (afterApply { g.node y with st := delta ev (g.node y).st s f } x s.V).n.st.V =
        vjoin (g.node y).st.V s.V := by rw [afterApply_st]; rfl
    have hne : (afterApply { g.node y with st := delta ev (g.node y).st s f } x s.V).n.need =
        vjoin (g.node y).need s.V := by rw [e1]; rfl
    refine ⟨afterApply_fr (n := { g.node y with st := delta ev (g.node y).st s f }) (vs := s.V) hno', ?_, ?_,
      ?_, ?_, DueN.afterApply (n := { g.node y with st := delta ev (g.node y).st s f }) (vs := s.V) hno'⟩
    · rw [hVe]; exact vle_join_left _ _
    · rw [hne]; exact vle_join_left _ _
    · rw [e2, e3, hVe, hne]
      refine P.recvP (out := []) hupx rfl hh ?_ ?_ ?_
      · simp only [pend, vjoin_zero]; exact vle_refl _
      · intro hf'; refine le_trans (P.pipe hf') ?_; cnt_tac
      · intro L hL
        exact FOk.keepP (out := []) (P.fo L hL) (by simp [IsL]) (vle_join_left _ _)
          (fun s' h1 _ => Or.inl h1) (fun _ => rfl)
    · rw [e2, e3, hVe]
      refine Q.recvQ hupy rfl (by simp) ?_ (BelOk.join Q.bel rfl rfl (vle_trans hsV (vle_join_left _ _))) ?_
      · cnt_tac
      · intro L hL; exact FOk.keepQ (Q.fo L hL) (by simp [IsW]) (by simp) id
  | ack v dg =>
    have hvV : vle v (g.node x).st.V := hmV
    simp only [recv]
    refine dok_set hI ?_ ?_ (fun h1 h2 => vle_trans (hI.due y x h1 h2) (vle_join_left _ _))
    · refine P.recvP hupx rfl (hhel (Or.inr (by simp))) (by simp [pend, vjoin_zero]; exact vle_refl _) ?_ ?_
      · intro hf; refine le_trans (P.pipe hf) ?_; cnt_tac
      · intro L hL; exact FOk.keepP (P.fo L hL) (by simp [IsL]) (vle_refl _)
          (fun s h1 _ => Or.inl h1) id
    · refine Q.recvQ hupy rfl (by simp) ?_ ?_ ?_
      · cnt_tac
      · refine ⟨fun h0 => ?_, fun L h0 => ?_⟩
        · simp only at h0 ⊢
          split at h0
          · rename_i hex; obtain ⟨L, hL, hLv⟩ := hex
            exact join_vle (vle_trans (Q.bel.2 L hL) (join_vle (vle_trans hLv (vle_trans hvV (vle_join_left _ _)))
              (vle_refl _))) (vle_trans hvV (vle_join_left _ _))
          · exact join_vle (Q.bel.1 h0) (vle_trans hvV (vle_join_left _ _))
        · simp only at h0 ⊢
          split at h0
          · cases h0
          · exact join_vle (Q.bel.2 L h0) (vle_trans hvV (vle_trans (vle_join_left _ _) (vle_join_right _ _)))
      · intro L hL; simp only at hL; split at hL
        · cases hL
        · rename_i hnot
          have h1 := Q.fo L hL
          unfold FOk at h1 ⊢; rw [List.append_nil]
          rcases h1 with h1 | ⟨h1, h2⟩
          · exact Or.inl h1
          · refine Or.inr ⟨h1, ?_⟩
            rcases h2 with ⟨k, hk, hw⟩ | h2 | h2 | h2
            · rcases List.mem_cons.1 hk with rfl | hk
              · rcases hw with ⟨v', dg', e⟩ | e | ⟨v', dg', e, hl⟩
                · cases e
                · cases e
                · cases e; exact absurd ⟨L, hL, hl⟩ hnot
              · exact Or.inl ⟨k, hk, hw⟩
            · exact Or.inr (Or.inl h2)
            · exact Or.inr (Or.inr (Or.inl h2))
            · exact Or.inr (Or.inr (Or.inr h2))
  | fullReq =>
    simp only [recv]
    rcases sendListing_eq (g.node y) x with ⟨hd, e⟩ | ⟨hd, e⟩ <;> rw [e]
    · refine dok_set hI ?_ ?_ (fun _ _ => vle_refl _)
      · refine P.recvP hupx rfl (hhel (Or.inr (by simp))) (by simp [pend, vjoin_zero]; exact vle_refl _) ?_ ?_
        · intro hf; refine le_trans (P.pipe hf) ?_; cnt_tac
        · intro L hL; exact FOk.keepP (P.fo L hL) (by simp [IsL]) (vle_refl _)
            (fun s h1 _ => Or.inl h1) id
      · have := Q.listing hupy (st := (g.node y).st) rfl
        exact {
          sym := this.sym
          down := this.down
          head := this.head
          dl := this.dl
          bel := this.bel
          pipe := fun hf => le_trans (Q.pipe hf) (by cnt_tac)
          fo := by
            intro L hL; cases hL; left; rw [lastL_append]; simp [lastL] }
    · refine dok_set hI ?_ ?_ (fun h1 h2 => hI.due y x h1 h2)
      · refine P.recvP hupx rfl (hhel (Or.inr (by simp))) (by simp [pend, vjoin_zero]; exact vle_refl _) ?_ ?_
        · intro hf; refine le_trans (P.pipe hf) ?_; cnt_tac
        · intro L hL; exact FOk.keepP (P.fo L hL) (by simp [IsL]) (vle_refl _)
            (fun s h1 _ => Or.inl h1) id
      · refine Q.recvQ hupy rfl (by simp) ?_ (BelOk.same Q.bel rfl rfl) ?_
        · cnt_tac
        · intro L hL
          unfold FOk; rw [List.append_nil]
          rcases Q.fo L hL with h1 | ⟨h1, -⟩
          · exact Or.inl h1
          · exact Or.inr ⟨h1, Or.inr (Or.inl rfl)⟩
  | listing s dg =>
    have hh := hhel (Or.inr (by simp))
    have hsV : vle s.V (g.node x).st.V := hmV
    have hsR : Reach ev s := hmOk
    simp only [recv]; rw [if_neg (show ¬ (((g.node y).sess x).hello = false) by rw [hh]; decide)]
    have hlast : ∀ L, ((g.node x).sess y).fullOut = some L →
        lastL rest = some L ∨ (lastL rest = none ∧ s.V = L) := by
      intro L hL
      rcases P.fo L hL with h1 | ⟨h1, -⟩
      · simp only [lastL] at h1
        cases e : lastL rest with
        | none => rw [e] at h1; simp at h1; exact Or.inr ⟨rfl, h1⟩
        | some L' => rw [e] at h1; simp at h1; exact Or.inl (by rw [h1])
      · simp [lastL] at h1
    by_cases c1 : s.V = (g.node y).st.V
    · rw [if_pos c1, if_pos (lost_empty (hI.ha.good.st y) hsR c1)]
      have hr' := hready hh
      have e3 : (owed { setSess (g.node y) x { (g.node y).sess x with fullIn := none } with
          need := vjoin (g.node y).need s.V }).sess x = { (g.node y).sess x with fullIn := none, ackOwed := true } := by
        rw [owed_sess]; simp [Ready, hr'.1, hr'.2]
      refine ⟨fun z hz => ?_, vle_refl _, vle_join_left _ _, ?_, ?_, ?_⟩
      · refine Fr.trans ?_ (Fr.owed _ z)
        show Fr _ ((setSess (g.node y) x _).sess z); rw [setSess_sess, if_neg hz]; exact Fr.refl _
      · dsimp only; rw [e3]
        refine P.recvP (out := []) hupx rfl hh (by simp [pend, vjoin_zero]; exact vle_refl _)
          (fun hf => absurd rfl hf) ?_
        intro L hL; unfold FOk
        rcases hlast L hL with h1 | ⟨h1, h2⟩
        · exact Or.inl h1
        · refine Or.inr ⟨h1, Or.inr (Or.inr (Or.inr ⟨rfl, ?_⟩))⟩
          rw [← h2]; exact vle_join_right _ _
      · dsimp only; rw [e3]
        refine Q.recvQ hupy rfl (by simp) ?_ (BelOk.same Q.bel rfl rfl) ?_
        · cnt_tac
        · intro L hL; exact FOk.keepQ (Q.fo L hL) (by simp [IsW]) (by simp) id
      · dsimp only
        exact DueN.owed (DueN.congr ((hI.due y).setSess (y := x) (s := { (g.node y).sess x with fullIn := none })
          (fun h1 h2 => hI.due y x h1 h2)) rfl rfl)
    rw [if_neg c1]
    by_cases c2 : wants (g.node y).st s = ∅
    · rw [if_pos c2]
      have hneed : needed (setSess (g.node y) x { (g.node y).sess x with fullIn := none }).st s ⊆ ∅ := by
        rw [← c2]; intro d hd; exact ⟨hd.1, hd.2.2⟩
      unfold finish; dsimp only; rw [if_pos hneed]
      obtain ⟨e2, e3, hVe, hne, hfr, hdue⟩ := full_parts (ev := ev) (s := s) (hready hh) (hno s hsV)
      refine ⟨hfr, ?_, ?_, ?_, ?_, hdue⟩
      · rw [hVe]; exact vle_join_left _ _
      · rw [hne]; exact vle_join_left _ _
      · rw [e2, e3, hVe, hne]
        refine P.recvP (out := []) hupx rfl hh (by simp [pend, vjoin_zero]; exact vle_join_left _ _)
          (fun hf => absurd rfl hf) ?_
        intro L hL; unfold FOk
        rcases hlast L hL with h1 | ⟨h1, h2⟩
        · exact Or.inl h1
        · refine Or.inr ⟨h1, Or.inr (Or.inr (Or.inr ⟨rfl, ?_⟩))⟩
          rw [← h2]; exact vle_join_right _ _
      · rw [e2, e3, hVe]
        refine Q.recvQ hupy rfl (by simp) ?_ (BelOk.join Q.bel rfl rfl (vle_trans hsV (vle_join_left _ _))) ?_
        · cnt_tac
        · intro L hL; exact FOk.keepQ (Q.fo L hL) (by simp [IsW]) (by simp) id
    · rw [if_neg c2]
      refine dok_set hI ?_ ?_ (fun h1 h2 => hI.due y x h1 h2)
      · refine P.recvP hupx rfl hh (by simp [pend, vjoin_zero]; exact vle_refl _) ?_ ?_
        · intro _; cnt_tac
        · intro L hL; unfold FOk
          rcases hlast L hL with h1 | ⟨h1, h2⟩
          · exact Or.inl h1
          · exact Or.inr ⟨h1, Or.inr (Or.inr (Or.inl ⟨s, rfl, h2⟩))⟩
      · refine Q.recvQ hupy rfl (by simp [IsDelta]) ?_ (BelOk.same Q.bel rfl rfl) ?_
        · cnt_tac
        · intro L hL; exact FOk.keepQ (Q.fo L hL) (by simp [IsW]) (by simp [IsL]) id
  | want w =>
    simp only [recv]
    refine dok_set hI ?_ ?_ (fun h1 h2 => hI.due y x h1 h2)
    · refine P.recvP hupx rfl (hhel (Or.inr (by simp))) (by simp [pend, vjoin_zero]; exact vle_refl _) ?_ ?_
      · intro hf; refine le_trans (P.pipe hf) ?_; cnt_tac
      · intro L hL; exact FOk.keepP (P.fo L hL) (by simp [IsL]) (vle_refl _)
          (fun s h1 _ => Or.inl h1) id
    · refine Q.recvQ hupy rfl (by simp) ?_ (BelOk.same Q.bel rfl rfl) ?_
      · cnt_tac
      · intro L hL; exact FOk.keepQ (Q.fo L hL) (by simp [IsW]) (by simp) id
  | data w =>
    have hh := hhel (Or.inr (by simp))
    simp only [recv]
    split
    · rename_i hfi
      refine ⟨fun z _ => Fr.refl _, vle_refl _, vle_refl _, ?_, ?_, hI.due y⟩
      · refine P.recvP (out := []) hupx rfl hh (by simp [pend, vjoin_zero]; exact vle_refl _)
          (fun hf => absurd hfi hf) ?_
        intro L hL
        exact FOk.keepP (out := []) (P.fo L hL) (by simp [IsL]) (vle_refl _)
          (fun s h1 _ => by rw [hfi] at h1; cases h1) id
      · refine Q.recvQ hupy rfl (by simp) ?_ (BelOk.same Q.bel rfl rfl) ?_
        · cnt_tac
        · intro L hL; exact FOk.keepQ (Q.fo L hL) (by simp [IsW]) (by simp) id
    · rename_i s hfi
      have hsV : vle s.V (g.node x).st.V := hI.ha.fib x y s hfi
      unfold finish; dsimp only
      split
      · obtain ⟨e2, e3, hVe, hne, hfr, hdue⟩ := full_parts (ev := ev) (s := s) (hready hh) (hno s hsV)
        refine ⟨hfr, ?_, ?_, ?_, ?_, hdue⟩
        · rw [hVe]; exact vle_join_left _ _
        · rw [hne]; exact vle_join_left _ _
        · rw [e2, e3, hVe, hne]
          refine P.recvP (out := []) hupx rfl hh (by simp [pend, vjoin_zero]; exact vle_join_left _ _)
            (fun hf => absurd rfl hf) ?_
          intro L hL
          exact FOk.keepP (out := []) (P.fo L hL) (by simp [IsL]) (vle_join_left _ _)
            (fun s' h1 h2 => by
              rw [hfi] at h1; cases h1
              exact Or.inr (Or.inl ⟨rfl, by rw [← h2]; exact vle_join_right _ _⟩))
            (fun _ => rfl)
        · rw [e2, e3, hVe]
          refine Q.recvQ hupy rfl (by simp) ?_ (BelOk.join Q.bel rfl rfl (vle_trans hsV (vle_join_left _ _))) ?_
          · cnt_tac
          · intro L hL; exact FOk.keepQ (Q.fo L hL) (by simp [IsW]) (by simp) id
      · refine dok_set hI ?_ ?_ (fun h1 h2 => hI.due y x h1 h2)
        · refine P.recvP hupx rfl hh (by simp [pend, vjoin_zero]; exact vle_refl _)
            (fun hf => absurd rfl hf) ?_
          intro L hL
          exact FOk.keepP (P.fo L hL) (by simp [IsL]) (vle_refl _)
            (fun s' _ _ => Or.inr (Or.inr (List.mem_singleton_self _))) id
        · refine Q.recvQ hupy rfl (by simp [IsDelta]) ?_ (BelOk.same Q.bel rfl rfl) ?_
          · cnt_tac
          · intro L hL; exact FOk.keepQ (Q.fo L hL) (by simp [IsW]) (by simp [IsL]) id
  | gone =>
    simp only [recv]
    refine dok_set hI ?_ ?_ (fun h1 h2 => hI.due y x h1 h2)
    · refine P.recvP hupx rfl (hhel (Or.inr (by simp))) (by simp [pend, vjoin_zero]; exact vle_refl _)
        (fun hf => absurd rfl hf) ?_
      intro L hL
      exact FOk.keepP (P.fo L hL) (by simp [IsL]) (vle_refl _)
        (fun s' _ _ => Or.inr (Or.inr (List.mem_singleton_self _))) id
    · refine Q.recvQ hupy rfl (by simp [IsDelta]) ?_ (BelOk.same Q.bel rfl rfl) ?_
      · cnt_tac
      · intro L hL; exact FOk.keepQ (Q.fo L hL) (by simp [IsW]) (by simp [IsL]) id

theorem Inv2.sessOnly {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} {s : Sess Dev}
    (hHA : HA ev (Engine2.setNode g x (setSess (g.node x) y s))) (hfr : Fr ((g.node x).sess y) s)
    (hd : Ready s → s.dirty = false → vle (g.node x).st.V s.opt) :
    Inv2 ev (Engine2.setNode g x (setSess (g.node x) y s)) :=
  hI.setNode hHA (fun z => by rw [setSess_sess]; split
                              · subst_vars; exact hfr
                              · exact Fr.refl _)
    (vle_refl _) (vle_refl _) ((hI.due x).setSess hd)

theorem LStep.inv2 {g g' : Sys Dev N} {l : Lbl Dev Rec N} (hI : Inv2 ev g) (hs : LStep ev l g g') :
    Inv2 ev g' := by
  have hHA := hs.ha hI.ha
  cases hs with
  | @commit _ x r p hV hev =>
    exact hI.setNode hHA (fun z => Fr.fwd _ z) (vle_update _ _) (vle_refl _) (DueN.fwd _)
  | @prune _ x t ht =>
    exact hI.setNode hHA (fun z => Fr.refl _) (vle_refl _) (vle_refl _) (DueN.congr (hI.due x) rfl rfl)
  | @durable _ x =>
    exact hI.setNode hHA (fun z => Fr.refl _) (vle_refl _) (vle_refl _) (DueN.congr (hI.due x) rfl rfl)
  | @up _ x y hxy h1 h2 => exact hI.up hxy h1 h2 hHA
  | @down _ x y => exact hI.down x y hHA
  | @rotate _ x d hd => exact hI.rot x d hHA
  | @tick _ x y hr hd hfo _ => exact LStep.tick_inv hI hr hd hfo hHA
  | @serve _ x y w rest ho _ => exact hI.serve ho hHA
  | @listDue _ x y hl hd => exact hI.listDue hl hd hHA
  | @ackDue _ x y hr _ hn => exact hI.ackDue hr hn hHA
  | @stall _ x y hu => exact hI.stall hu hHA
  | @hold _ x y _ =>
    exact hI.sessOnly hHA (Fr.of_eq rfl rfl rfl rfl rfl rfl rfl rfl) (fun h1 h2 => hI.due x y h1 h2)
  | @unhold _ x y =>
    exact hI.sessOnly hHA (Fr.of_eq rfl rfl rfl rfl rfl rfl rfl rfl) (fun h1 h2 => hI.due x y h1 h2)
  | @deliver _ x y m rest sa d hxy hch hd =>
    have hrot := hI.ha.no_rot hch sa
    unfold deliverSys at hHA ⊢; dsimp only at hHA ⊢
    rw [hrot] at hHA ⊢; simp only [Bool.false_eq_true, ite_false] at hHA ⊢
    exact hI.deliver_of hxy hHA (hI.dok hxy hch sa)

theorem sys0_inv2 (i : N → Dev) (hi : Function.Injective i) : Inv2 ev (sys0 i : Sys Dev N) :=
  ⟨sys0_HA i hi, fun a b => PI.reset rfl rfl rfl rfl, fun _ => rfl, fun _ z h => by cases h.1⟩

/-- Every reachable state has all the connection invariants. -/
theorem SReach2.inv2 {g : Sys Dev N} (h : SReach2 ev g) : Inv2 ev g := by
  induction h with
  | init i hi => exact sys0_inv2 i hi
  | step _ hs ih => obtain ⟨l, hs⟩ := hs; exact hs.inv2 ih

/-- **`no_gap` (current code)**: the delta at the head of a channel is applied:
its receiver has processed the sender's hello and covers its `for`. -/
theorem Inv2.no_gap {g : Sys Dev N} (hI : Inv2 ev g) {x y : N} {f : VC Dev} {s : State Dev}
    {rest : List (Msg Dev)} (h : g.ch x y = .delta f s :: rest) :
    ((g.node y).sess x).hello = true ∧ vle f (g.node y).st.V := by
  have P := hI.pi x y; unfold PI at P
  have hup : ((g.node x).sess y).up = true := up_of_owe P (Or.inr (Or.inr (by rw [h]; simp)))
  refine ⟨?_, ?_⟩
  · by_contra hh; rw [Bool.not_eq_true] at hh
    obtain ⟨v, dg, l, hl⟩ := P.head hup hh; rw [h] at hl; cases hl
  · have := P.dl [] f s rest h; simpa [pend, vjoin_zero] using this

end Engine2
end SyncModel
