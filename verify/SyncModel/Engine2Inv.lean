import SyncModel.Engine2

/-!
# Engine2: honest messages, fresh ids, no rotation in an honest system

`HA` (an invariant of every reachable state of `Engine2.lean`'s model):
- every message from `a` shows at most `a`'s current vector (hello/ack: the
  durable vector `dv ≤ V`; delta/listing: the state it was made from); a
  listing being fetched for shows at most its sender's vector; an outstanding
  listing (`fullOut`) is at most the sender's vector;
- `dv ≤ V`, `need ≤ V` (`ack_need` only holds applied vectors);
- device ids are distinct, a device's own entry is its counter, and nobody
  has seen more of a device's id than it issued.

`SReach2.no_rot`: so no message in an honest system makes its receiver rotate
(the `NeedRotation` / hello check paths are for copied or rolled-back stores).
-/

namespace SyncModel
namespace Engine2

open Classical
open SyncModel.Engine (Msg pend IsDelta StoreStep MsgOk StOk needed wants chSet chSet_apply vle_join_mono)
set_option linter.unusedSectionVars false

variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] {ev : Dot Dev → Event Dev Rec}

/-- What a message from a sender with vector `V` may show. -/
def MV (V : VC Dev) : Msg Dev → Prop
  | .hello v _ => vle v V
  | .ack v _ => vle v V
  | .delta _ s => vle s.V V
  | .listing s _ => vle s.V V
  | _ => True

theorem MV.mono {V V' : VC Dev} (h : vle V V') {m : Msg Dev} (hm : MV V m) : MV V' m := by
  cases m <;> simp only [MV] at hm ⊢ <;> first | exact vle_trans hm h | trivial

variable (ev) in
structure HA (g : Sys Dev N) : Prop where
  good : Good ev g
  idc : ∀ a, (g.node a).st.V (g.node a).id = (g.node a).ctr
  durle : ∀ a, (g.node a).dur ≤ (g.node a).ctr
  dvle : ∀ a, vle (g.node a).dv (g.node a).st.V
  needle : ∀ a, vle (g.node a).need (g.node a).st.V
  idne : ∀ a b, a ≠ b → (g.node a).id ≠ (g.node b).id
  idok : ∀ a b, (g.node b).st.V (g.node a).id ≤ (g.node a).ctr
  msg : ∀ a b, ∀ m ∈ g.ch a b, MV (g.node a).st.V m
  fib : ∀ a b s, ((g.node b).sess a).fullIn = some s → vle s.V (g.node a).st.V
  fob : ∀ a b L, ((g.node a).sess b).fullOut = some L → vle L (g.node a).st.V

/-- What handling one input does to a device, seen from `HA`. `W`: a bound
on what the input carries. -/
structure NR (n : Node Dev N) (x : N) (W : VC Dev) (r : Res Dev N) : Prop where
  rot : r.rot = false
  id : r.n.id = n.id
  ctr : r.n.ctr = n.ctr
  dur : r.n.dur = n.dur
  dv : r.n.dv = n.dv
  V1 : vle n.st.V r.n.st.V
  V2 : vle r.n.st.V (vjoin n.st.V W)
  need : vle r.n.need (vjoin n.need r.n.st.V)
  out : ∀ m ∈ r.out, MV r.n.st.V m
  fib : ∀ z s, (r.n.sess z).fullIn = some s → (n.sess z).fullIn = some s ∨ (z = x ∧ vle s.V W)
  fob : ∀ z L, (r.n.sess z).fullOut = some L → (n.sess z).fullOut = some L ∨ L = r.n.st.V

theorem vle_vjoin_self {v w : VC Dev} (h : vle w v) : vle (vjoin v w) v := join_vle (vle_refl _) h

section NRlemmas

theorem NR.refl {n : Node Dev N} {x : N} {W : VC Dev} {out : List (Msg Dev)} (ho : ∀ m ∈ out, MV n.st.V m) :
    NR n x W ⟨n, out, false⟩ :=
  ⟨rfl, rfl, rfl, rfl, rfl, vle_refl _, vle_join_left _ _, vle_join_left _ _, ho,
    fun _ _ h => Or.inl h, fun _ _ h => Or.inl h⟩

theorem NR.same {n : Node Dev N} {W : VC Dev} {s : Sess Dev} {x : N} {out : List (Msg Dev)}
    (hs1 : ∀ b, s.fullIn = some b → (n.sess x).fullIn = some b ∨ vle b.V W)
    (hs2 : ∀ L, s.fullOut = some L → (n.sess x).fullOut = some L ∨ L = n.st.V)
    (ho : ∀ m ∈ out, MV n.st.V m) :
    NR n x W ⟨setSess n x s, out, false⟩ := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, vle_refl _, vle_join_left _ _, vle_join_left _ _, ho, ?_, ?_⟩
  · intro z b h; simp only [setSess_sess] at h; split at h
    · subst_vars; exact (hs1 b h).imp (fun h => h) (fun h => ⟨rfl, h⟩)
    · exact Or.inl h
  · intro z L h; simp only [setSess_sess] at h; split at h
    · subst_vars; exact hs2 L h
    · exact Or.inl h

theorem NR.sendListing (n : Node Dev N) (W : VC Dev) (y : N) : NR n y W (sendListing n y) := by
  unfold SyncModel.Engine2.sendListing; split
  · refine NR.same (fun b h => Or.inl h) (fun L h => by cases h; exact Or.inr rfl) ?_
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact vle_refl _
  · exact NR.same (fun b h => Or.inl h) (fun L h => Or.inl h) (by simp)

theorem fwd_fullIn (n : Node Dev N) (z : N) : ((fwd n).sess z).fullIn = (n.sess z).fullIn := by
  rw [fwd_sess]; split <;> rfl
theorem owed_fullIn (n : Node Dev N) (z : N) : ((owed n).sess z).fullIn = (n.sess z).fullIn := by
  rw [owed_sess]; split <;> rfl
theorem fwd_fullOut (n : Node Dev N) (z : N) : ((fwd n).sess z).fullOut = (n.sess z).fullOut := by
  rw [fwd_sess]; split <;> rfl
theorem owed_fullOut (n : Node Dev N) (z : N) : ((owed n).sess z).fullOut = (n.sess z).fullOut := by
  rw [owed_sess]; split <;> rfl

/-- Applying a state `b` (delta or full) whose vector is below `W`. -/
theorem NR.afterApply {n : Node Dev N} {W : VC Dev} {x : N} (st' : State Dev) (vs : VC Dev)
    (hidc : n.st.V n.id = n.ctr) (hW : W n.id ≤ n.ctr) (hvs : vle vs W)
    (hV : st'.V = vjoin n.st.V vs)
    (hfx : ∀ z b, ({ n with st := st' }.sess z).fullIn = some b → (n.sess z).fullIn = some b ∨ (z = x ∧ vle b.V W)) :
    NR n x W (afterApply { n with st := st' } x vs) := by
  have hno : ¬ ({ n with st := st' } : Node Dev N).ctr < (st'.V n.id) := by
    simp only [hV, vjoin, not_lt]; have := hvs n.id; omega
  unfold SyncModel.Engine2.afterApply; dsimp only
  rw [if_neg (by simpa using hno)]
  refine ⟨rfl, rfl, rfl, rfl, rfl, ?_, ?_, ?_, by simp, ?_, ?_⟩
  · simp only [fwd_st, owed_st, setSess_st, hV]; exact vle_join_left _ _
  · simp only [fwd_st, owed_st, setSess_st, hV]; exact vle_join_mono (vle_refl _) hvs
  · simp only [fwd_st, owed_st, fwd_need, owed_need, setSess_st, setSess_need, hV]
    exact join_vle (vle_join_left _ _) (vle_trans (vle_join_right _ _) (vle_join_right _ _))
  · intro z b h; rw [fwd_fullIn, owed_fullIn] at h; simp only [setSess_sess] at h
    split at h
    · subst_vars; exact hfx _ b h
    · exact hfx z b h
  · intro z L h; rw [fwd_fullOut, owed_fullOut] at h; simp only [setSess_sess] at h
    split at h
    · subst_vars; exact Or.inl h
    · exact Or.inl h

theorem vle_join_mono' {a b c d : VC Dev} (h1 : vle a c) (h2 : vle b d) : vle (vjoin a b) (vjoin c d) :=
  fun j => by simp only [vjoin]; have := h1 j; have := h2 j; omega

theorem NR.finish {n : Node Dev N} {W : VC Dev} {x : N} {b : State Dev} (w : Set (Dot Dev))
    (hidc : n.st.V n.id = n.ctr) (hW : W n.id ≤ n.ctr) (hb : vle b.V W)
    (hfx : ∀ z c, (n.sess z).fullIn = some c → z ≠ x → (n.sess z).fullIn = some c ∨ vle c.V W) :
    NR n x W (finish ev n x b w) := by
  unfold SyncModel.Engine2.finish; dsimp only
  split
  · have := NR.afterApply (n := setSess n x { n.sess x with fullIn := none }) (W := W) (x := x)
      (full ev n.st b) b.V hidc hW hb rfl (hfx := by
        intro z c h; simp only [setSess_sess] at h ⊢; split at h
        · cases h
        · rename_i hz; rw [if_neg hz]; exact Or.inl h)
    refine ⟨this.rot, this.id, this.ctr, this.dur, this.dv, this.V1, this.V2, this.need, this.out, ?_, ?_⟩
    · intro z c h; rcases this.fib z c h with h | h
      · simp only [setSess_sess] at h; split at h
        · cases h
        · exact Or.inl h
      · exact Or.inr h
    · intro z L h; rcases this.fob z L h with h | h
      · simp only [setSess_sess] at h; split at h
        · subst_vars; exact Or.inl h
        · exact Or.inl h
      · exact Or.inr h
  · refine NR.same (fun c h => by cases h) (fun L h => Or.inl h) ?_
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial

theorem recv_NR {n : Node Dev N} {W : VC Dev} (x : N) {m : Msg Dev} (sa : Bool)
    (hidc : n.st.V n.id = n.ctr) (hW : W n.id ≤ n.ctr) (hm : MV W m) (hdv : vle n.dv n.st.V)
    (hfi : ∀ b, (n.sess x).fullIn = some b → vle b.V W) :
    NR n x W (recv ev n x m sa) := by
  cases m with
  | hello v dg =>
    simp only [recv]
    have hv : ¬ n.ctr < v n.id := by have := hm n.id; omega
    rw [if_neg hv]
    refine NR.same (fun b h => Or.inl h) (fun L h => by cases h) ?_
    intro m hm; split at hm
    · simp only [List.mem_singleton] at hm; subst hm; exact hdv
    · simp at hm
  | delta f b =>
    simp only [recv]
    split
    · exact NR.refl (by simp)
    · split
      · exact NR.afterApply (delta ev n.st b f) b.V hidc hW hm rfl (fun z c h => Or.inl h)
      · refine NR.refl ?_
        intro m hm; split at hm
        · simp only [List.mem_singleton] at hm; subst hm; exact hdv
        · simp at hm
  | ack v dg =>
    simp only [recv]
    refine NR.same (fun c h => Or.inl h) (fun L h => ?_) (by simp)
    split at h
    · cases h
    · exact Or.inl h
  | fullReq => simp only [recv]; exact NR.sendListing n W x
  | listing b dg =>
    simp only [recv]
    split
    · exact NR.refl (by simp)
    · split
      · split
        · refine ⟨rfl, rfl, rfl, rfl, rfl, vle_refl _, vle_join_left _ _, ?_, by simp, ?_, ?_⟩
          · simp only [owed_need, owed_st, setSess_st]; rename_i h1 _
            exact join_vle (vle_join_left _ _) (by rw [h1]; exact vle_join_right _ _)
          · intro z c h; rw [owed_fullIn] at h; simp only [setSess_sess] at h; split at h
            · cases h
            · exact Or.inl h
          · intro z L h; rw [owed_fullOut] at h; simp only [setSess_sess] at h; split at h
            · subst_vars; exact Or.inl h
            · exact Or.inl h
        · exact NR.refl (by simp)
      · split
        · exact NR.finish ∅ hidc hW hm (fun z c h _ => Or.inl h)
        · refine NR.same (fun c h => by cases h; exact Or.inr hm) (fun L h => Or.inl h) ?_
          intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial
  | want w =>
    simp only [recv]; exact NR.same (fun c h => Or.inl h) (fun L h => Or.inl h) (by simp)
  | data w =>
    simp only [recv]
    split
    · exact NR.refl (by simp)
    · rename_i b hb
      exact NR.finish w hidc hW (hfi b hb) (fun z c h _ => Or.inl h)
  | gone =>
    simp only [recv]
    refine NR.same (fun c h => by cases h) (fun L h => Or.inl h) ?_
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial

end NRlemmas

theorem NR.tick (n : Node Dev N) (W : VC Dev) (y : N) : NR n y W (tickRes n y) := by
  unfold tickRes; split
  · exact NR.refl (by simp)
  · split
    · exact NR.sendListing n W y
    · split
      · exact NR.same (fun b h => Or.inl h) (fun L h => Or.inl h) (by simp)
      · refine NR.same (fun b h => Or.inl h) (fun L h => Or.inl h) ?_
        intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact vle_refl _

/-- The common shape of every step but `up`, `down`, `rotate`, `commit`, `durable`. -/
theorem HA.putNR {g : Sys Dev N} (hg : HA ev g) {x y : N} {r : Res Dev N} {W : VC Dev}
    {chs : N → N → List (Msg Dev)}
    (hgood : Good ev (put ⟨g.node, chs⟩ x y r.n r.out))
    (hchs : ∀ a b, ∀ m ∈ chs a b, m ∈ g.ch a b)
    (hr : NR (g.node x) y W r)
    (hW : ∀ a, W (g.node a).id ≤ (g.node a).ctr)
    (hWy : vle W (g.node y).st.V) :
    HA ev (put ⟨g.node, chs⟩ x y r.n r.out) := by
  have hV' : ∀ j, r.n.st.V j ≤ max ((g.node x).st.V j) (W j) := fun j => hr.V2 j
  have grow : ∀ z, vle (g.node z).st.V ((put ⟨g.node, chs⟩ x y r.n r.out).node z).st.V := by
    intro z; rw [put_node]; split
    · subst_vars; exact hr.V1
    · exact vle_refl _
  refine ⟨hgood, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro a; rw [put_node]; split
    · subst_vars; rw [hr.id, hr.ctr]
      have h1 := hr.V1 (g.node a).id; have h2 := hV' (g.node a).id
      have h3 := hg.idc a; have h4 := hW a; omega
    · exact hg.idc a
  · intro a; rw [put_node]; split
    · subst_vars; rw [hr.dur, hr.ctr]; exact hg.durle a
    · exact hg.durle a
  · intro a; rw [put_node]; split
    · subst_vars; rw [hr.dv]; exact vle_trans (hg.dvle a) hr.V1
    · exact hg.dvle a
  · intro a; rw [put_node]; split
    · subst_vars
      exact vle_trans hr.need (join_vle (vle_trans (hg.needle a) hr.V1) (vle_refl _))
    · exact hg.needle a
  · intro a b hab
    have hid : ∀ z, ((put ⟨g.node, chs⟩ x y r.n r.out).node z).id = (g.node z).id := by
      intro z; rw [put_node]; split
      · subst_vars; exact hr.id
      · rfl
    rw [hid, hid]; exact hg.idne a b hab
  · intro a b
    have hida : ((put ⟨g.node, chs⟩ x y r.n r.out).node a).id = (g.node a).id ∧
        ((put ⟨g.node, chs⟩ x y r.n r.out).node a).ctr = (g.node a).ctr := by
      rw [put_node]; split
      · subst_vars; exact ⟨hr.id, hr.ctr⟩
      · exact ⟨rfl, rfl⟩
    rw [hida.1, hida.2, put_node]; split
    · subst_vars; have := hV' (g.node a).id; have := hg.idok a b; have := hW a; omega
    · exact hg.idok a b
  · intro a b m hm
    rw [put_ch] at hm
    split at hm
    · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
      rcases List.mem_append.1 hm with hm | hm
      · exact (hg.msg a b m (hchs a b m hm)).mono (grow a)
      · have : (put ⟨g.node, chs⟩ a b r.n r.out).node a = r.n := by rw [put_node, if_pos rfl]
        rw [this]; exact hr.out m hm
    · exact (hg.msg a b m (hchs a b m hm)).mono (grow a)
  · intro a b s hs
    rw [put_node] at hs; split at hs
    · subst_vars
      rcases hr.fib a s hs with h | ⟨rfl, h⟩
      · exact vle_trans (hg.fib a _ s h) (grow a)
      · exact vle_trans (vle_trans h hWy) (grow _)
    · exact vle_trans (hg.fib a b s hs) (grow a)
  · intro a b L hL
    rw [put_node] at hL; rw [put_node]; split at hL
    · subst_vars; rw [if_pos rfl]
      rcases hr.fob b L hL with h | h
      · exact vle_trans (hg.fob _ b L h) hr.V1
      · rw [h]; exact vle_refl _
    · rename_i ha; rw [if_neg ha]; exact hg.fob a b L hL

theorem HA.putLocal {g : Sys Dev N} (hg : HA ev g) {x y : N} {r : Res Dev N}
    (hgood : Good ev (put g x y r.n r.out)) (hr : NR (g.node x) y vzero r) :
    HA ev (put g x y r.n r.out) :=
  hg.putNR (chs := g.ch) hgood (fun _ _ _ h => h) hr (fun _ => Nat.zero_le _) (fun _ => Nat.zero_le _)

theorem setNode_eq_put (g : Sys Dev N) (x y : N) (n : Node Dev N) :
    setNode g x n = put g x y n [] := by
  simp only [setNode, put, List.append_nil]; congr 1; funext a b; rw [chSet_apply]; split
  · rename_i h; obtain ⟨rfl, rfl⟩ := h; rfl
  · rfl

theorem HA.setNodeSess {g : Sys Dev N} (hg : HA ev g) {x y : N} {s : Sess Dev}
    (hgood : Good ev (setNode g x (setSess (g.node x) y s)))
    (hs1 : s.fullIn = ((g.node x).sess y).fullIn) (hs2 : s.fullOut = ((g.node x).sess y).fullOut) :
    HA ev (setNode g x (setSess (g.node x) y s)) := by
  rw [setNode_eq_put g x y] at hgood ⊢
  exact hg.putLocal (r := ⟨setSess (g.node x) y s, [], false⟩) hgood
    (NR.same (fun b h => Or.inl (hs1 ▸ h)) (fun L h => Or.inl (hs2 ▸ h)) (by simp))

theorem sys0_HA (i : N → Dev) (hi : Function.Injective i) : HA ev (sys0 i : Sys Dev N) where
  good := good_sys0 i
  idc _ := rfl
  durle _ := Nat.le_refl _
  dvle _ := vle_refl _
  needle _ := vle_refl _
  idne a b h := fun e => h (hi e)
  idok _ _ := Nat.zero_le _
  msg _ _ _ h := by cases h
  fib _ _ _ h := by cases h
  fob _ _ _ h := by cases h

theorem recv_NR' {g : Sys Dev N} (hg : HA ev g) {x y : N} {m : Msg Dev} {rest : List (Msg Dev)}
    (hch : g.ch x y = m :: rest) (sa : Bool) :
    NR (g.node y) x (g.node x).st.V (recv ev (g.node y) x m sa) :=
  recv_NR x sa (hg.idc y) (hg.idok y x) (hg.msg x y m (by rw [hch]; exact List.mem_cons_self))
    (hg.dvle y) (fun b h => hg.fib x y b h)

/-- **No rotation in an honest system**: no delivered message makes its
receiver rotate. -/
theorem HA.no_rot {g : Sys Dev N} (hg : HA ev g) {x y : N} {m : Msg Dev} {rest : List (Msg Dev)}
    (hch : g.ch x y = m :: rest) (sa : Bool) : (recv ev (g.node y) x m sa).rot = false :=
  (recv_NR' hg hch sa).rot

theorem commit_V (s : State Dev) (i : Dev) (r : Rec) (p : Bool) :
    (commit ev s i r p).V = Function.update s.V i (s.V i + 1) := rfl

theorem HA.rot {g : Sys Dev N} (hg : HA ev g) (x : N) (d : Dev) (hd : Fresh g d)
    (hgood : Good ev (rotSys g x d)) : HA ev (rotSys g x d) := by
  have hst : ∀ z, ((rotSys g x d).node z).st = (g.node z).st := by
    intro z; simp only [rotSys]; split
    · subst_vars; rfl
    · rfl
  have hid : ∀ z, ((rotSys g x d).node z).id = if z = x then d else (g.node z).id := by
    intro z; simp only [rotSys]; split <;> rfl
  have hctr : ∀ z, ((rotSys g x d).node z).ctr = if z = x then 0 else (g.node z).ctr := by
    intro z; simp only [rotSys]; split <;> rfl
  refine ⟨hgood, fun a => ?_, fun a => ?_, fun a => ?_, fun a => ?_, fun a b h => ?_, fun a b => ?_,
    fun a b m hm => ?_, fun a b s hs => ?_, fun a b L hL => ?_⟩
  · rw [hst, hid, hctr]; split
    · subst_vars; exact (hd a).2
    · exact hg.idc a
  · simp only [rotSys]; split
    · exact Nat.le_refl _
    · exact hg.durle a
  · simp only [rotSys]; split
    · subst_vars; exact hg.dvle _
    · exact hg.dvle a
  · simp only [rotSys]; split
    · subst_vars; exact hg.needle _
    · exact hg.needle a
  · rw [hid, hid]; split
    · subst_vars; rw [if_neg (Ne.symm h)]; exact Ne.symm (hd b).1
    · split
      · subst_vars; exact (hd a).1
      · exact hg.idne a b h
  · rw [hst, hid, hctr]; split
    · subst_vars; rw [(hd b).2]
    · exact hg.idok a b
  · rw [hst]; simp only [rotSys] at hm; split at hm
    · simp at hm
    · exact hg.msg a b m hm
  · rw [hst]; simp only [rotSys] at hs; split at hs
    · cases hs
    · rw [setSess_sess] at hs; split at hs
      · cases hs
      · exact hg.fib a b s hs
  · rw [hst]; simp only [rotSys] at hL; split at hL
    · cases hL
    · rw [setSess_sess] at hL; split at hL
      · cases hL
      · exact hg.fob a b L hL

theorem setNode_st_V {g : Sys Dev N} {x : N} {n : Node Dev N} (z : N) :
    ((setNode g x n).node z).st.V = if z = x then n.st.V else (g.node z).st.V := by
  rw [setNode_node]; split <;> rfl

theorem LStep.ha {g g' : Sys Dev N} {l : Lbl Dev Rec N} (hg : HA ev g) (hs : LStep ev l g g') :
    HA ev g' := by
  have hgood := hs.good hg.good
  cases hs with
  | @commit _ x r p hV hev =>
    have hcV : (commitNode ev (g.node x) r p).st.V = Function.update (g.node x).st.V (g.node x).id
        ((g.node x).st.V (g.node x).id + 1) := rfl
    have grow : ∀ z, vle (g.node z).st.V ((setNode g x (commitNode ev (g.node x) r p)).node z).st.V := by
      intro z; rw [setNode_st_V]; split
      · subst_vars; rw [hcV]; exact vle_update _ _
      · exact vle_refl _
    refine ⟨hgood, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro a; rw [setNode_node]; split
      · subst_vars; show (commitNode ev (g.node a) r p).st.V (g.node a).id = (g.node a).ctr + 1
        rw [hcV, Function.update_self, hV]
      · exact hg.idc a
    · intro a; rw [setNode_node]; split
      · subst_vars; show (g.node a).dur ≤ (g.node a).ctr + 1; have := hg.durle a; omega
      · exact hg.durle a
    · intro a; have := grow a; rw [setNode_node] at this ⊢; split
      · subst_vars; rw [if_pos rfl] at this
        exact vle_trans (hg.dvle a) this
      · exact hg.dvle a
    · intro a; have := grow a; rw [setNode_node] at this ⊢; split
      · subst_vars; rw [if_pos rfl] at this
        exact vle_trans (hg.needle a) this
      · exact hg.needle a
    · intro a b hab
      have hid : ∀ z, ((setNode g x (commitNode ev (g.node x) r p)).node z).id = (g.node z).id := by
        intro z; rw [setNode_node]; split
        · subst_vars; rfl
        · rfl
      rw [hid, hid]; exact hg.idne a b hab
    · intro a b
      have hida : ((setNode g x (commitNode ev (g.node x) r p)).node a).id = (g.node a).id := by
        rw [setNode_node]; split
        · subst_vars; rfl
        · rfl
      rw [hida, setNode_st_V, setNode_node]
      by_cases hb : b = x
      · subst hb; rw [if_pos rfl, hcV]
        by_cases ha : a = b
        · subst ha; rw [if_pos rfl, Function.update_self, hV]; exact Nat.le_refl _
        · rw [if_neg ha, Function.update_of_ne (hg.idne a b ha)]; exact hg.idok a b
      · rw [if_neg hb]; split
        · subst_vars; show _ ≤ (g.node a).ctr + 1; have := hg.idok a b; omega
        · exact hg.idok a b
    · intro a b m hm; exact (hg.msg a b m hm).mono (grow a)
    · intro a b s hs; rw [setNode_node] at hs; split at hs
      · subst_vars; simp only [commitNode, fwd_sess] at hs
        have : ((g.node b).sess a).fullIn = some s := by split at hs <;> exact hs
        exact vle_trans (hg.fib a _ s this) (grow a)
      · exact vle_trans (hg.fib a b s hs) (grow a)
    · intro a b L hL; rw [setNode_node] at hL; split at hL
      · subst_vars; simp only [commitNode, fwd_sess] at hL
        have : ((g.node a).sess b).fullOut = some L := by split at hL <;> exact hL
        have h2 := grow a; rw [setNode_node, if_pos rfl] at h2
        rw [setNode_node, if_pos rfl]; exact vle_trans (hg.fob a b L this) h2
      · rename_i ha; rw [setNode_node, if_neg ha]; exact hg.fob a b L hL
  | @prune _ x t ht =>
    rw [setNode_eq_put g x x] at hgood ⊢
    exact hg.putLocal (r := ⟨{ g.node x with st := SyncModel.prune (g.node x).st t }, [], false⟩) hgood
      ⟨rfl, rfl, rfl, rfl, rfl, vle_refl _, vle_join_left _ _, vle_join_left _ _, by simp,
        fun _ _ h => Or.inl h, fun _ _ h => Or.inl h⟩
  | @durable _ x =>
    have hn : ∀ z, ((setNode g x { g.node x with dur := (g.node x).ctr, dv := (g.node x).st.V }).node z).st
          = (g.node z).st ∧
        ((setNode g x { g.node x with dur := (g.node x).ctr, dv := (g.node x).st.V }).node z).id = (g.node z).id ∧
        ((setNode g x { g.node x with dur := (g.node x).ctr, dv := (g.node x).st.V }).node z).ctr = (g.node z).ctr ∧
        ((setNode g x { g.node x with dur := (g.node x).ctr, dv := (g.node x).st.V }).node z).need = (g.node z).need ∧
        ((setNode g x { g.node x with dur := (g.node x).ctr, dv := (g.node x).st.V }).node z).sess = (g.node z).sess ∧
        ((setNode g x { g.node x with dur := (g.node x).ctr, dv := (g.node x).st.V }).node z).dur ≤ (g.node z).ctr ∧
        vle ((setNode g x { g.node x with dur := (g.node x).ctr, dv := (g.node x).st.V }).node z).dv (g.node z).st.V := by
      intro z; rw [setNode_node]; split
      · subst_vars; exact ⟨rfl, rfl, rfl, rfl, rfl, Nat.le_refl _, vle_refl _⟩
      · exact ⟨rfl, rfl, rfl, rfl, rfl, hg.durle z, hg.dvle z⟩
    refine ⟨hgood, fun a => ?_, fun a => ?_, fun a => ?_, fun a => ?_, fun a b h => ?_, fun a b => ?_,
      fun a b m hm => ?_, fun a b s hs => ?_, fun a b L hL => ?_⟩
    · rw [(hn a).1, (hn a).2.1, (hn a).2.2.1]; exact hg.idc a
    · rw [(hn a).2.2.1]; exact (hn a).2.2.2.2.2.1
    · rw [(hn a).1]; exact (hn a).2.2.2.2.2.2
    · rw [(hn a).1, (hn a).2.2.2.1]; exact hg.needle a
    · rw [(hn a).2.1, (hn b).2.1]; exact hg.idne a b h
    · rw [(hn b).1, (hn a).2.1, (hn a).2.2.1]; exact hg.idok a b
    · rw [(hn a).1]; exact hg.msg a b m hm
    · rw [(hn a).1]; rw [(hn b).2.2.2.2.1] at hs; exact hg.fib a b s hs
    · rw [(hn a).1]; rw [(hn a).2.2.2.2.1] at hL; exact hg.fob a b L hL
  | @up _ x y hxy _ _ =>
    have hn : ∀ z, ((upSys g x y).node z).st = (g.node z).st ∧ ((upSys g x y).node z).id = (g.node z).id ∧
        ((upSys g x y).node z).ctr = (g.node z).ctr ∧ ((upSys g x y).node z).dur = (g.node z).dur ∧
        ((upSys g x y).node z).dv = (g.node z).dv ∧ ((upSys g x y).node z).need = (g.node z).need := by
      intro z; simp only [upSys]; split
      · subst_vars; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
      · split
        · subst_vars; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
        · exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
    refine ⟨hgood, fun a => ?_, fun a => ?_, fun a => ?_, fun a => ?_, fun a b h => ?_, fun a b => ?_,
      fun a b m hm => ?_, fun a b s hs => ?_, fun a b L hL => ?_⟩
    · rw [(hn a).1, (hn a).2.1, (hn a).2.2.1]; exact hg.idc a
    · rw [(hn a).2.2.2.1, (hn a).2.2.1]; exact hg.durle a
    · rw [(hn a).2.2.2.2.1, (hn a).1]; exact hg.dvle a
    · rw [(hn a).2.2.2.2.2, (hn a).1]; exact hg.needle a
    · rw [(hn a).2.1, (hn b).2.1]; exact hg.idne a b h
    · rw [(hn b).1, (hn a).2.1, (hn a).2.2.1]; exact hg.idok a b
    · rw [(hn a).1]; simp only [upSys] at hm; split at hm
      · rename_i h; obtain ⟨rfl, rfl⟩ := h
        simp only [List.mem_singleton] at hm; subst hm; exact hg.dvle _
      · split at hm
        · rename_i h; obtain ⟨rfl, rfl⟩ := h
          simp only [List.mem_singleton] at hm; subst hm; exact hg.dvle _
        · exact hg.msg a b m hm
    · rw [(hn a).1]; simp only [upSys] at hs; split at hs
      · rw [setSess_sess] at hs; split at hs
        · cases hs
        · exact hg.fib _ _ s hs
      · split at hs
        · rw [setSess_sess] at hs; split at hs
          · cases hs
          · exact hg.fib _ _ s hs
        · exact hg.fib _ _ s hs
    · rw [(hn a).1]; simp only [upSys] at hL; split at hL
      · subst_vars; rw [setSess_sess] at hL; split at hL
        · cases hL
        · exact hg.fob _ _ L hL
      · split at hL
        · subst_vars; rw [setSess_sess] at hL; split at hL
          · cases hL
          · exact hg.fob _ _ L hL
        · exact hg.fob _ _ L hL
  | @down _ x y =>
    have hn : ∀ z, ((downSys g x y).node z).st = (g.node z).st ∧ ((downSys g x y).node z).id = (g.node z).id ∧
        ((downSys g x y).node z).ctr = (g.node z).ctr ∧ ((downSys g x y).node z).dur = (g.node z).dur ∧
        ((downSys g x y).node z).dv = (g.node z).dv ∧ ((downSys g x y).node z).need = (g.node z).need := by
      intro z; simp only [downSys]; split
      · subst_vars; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
      · split
        · subst_vars; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
        · exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
    refine ⟨hgood, fun a => ?_, fun a => ?_, fun a => ?_, fun a => ?_, fun a b h => ?_, fun a b => ?_,
      fun a b m hm => ?_, fun a b s hs => ?_, fun a b L hL => ?_⟩
    · rw [(hn a).1, (hn a).2.1, (hn a).2.2.1]; exact hg.idc a
    · rw [(hn a).2.2.2.1, (hn a).2.2.1]; exact hg.durle a
    · rw [(hn a).2.2.2.2.1, (hn a).1]; exact hg.dvle a
    · rw [(hn a).2.2.2.2.2, (hn a).1]; exact hg.needle a
    · rw [(hn a).2.1, (hn b).2.1]; exact hg.idne a b h
    · rw [(hn b).1, (hn a).2.1, (hn a).2.2.1]; exact hg.idok a b
    · rw [(hn a).1]; simp only [downSys] at hm; split at hm
      · simp at hm
      · exact hg.msg a b m hm
    · rw [(hn a).1]; simp only [downSys] at hs; split at hs
      · rw [setSess_sess] at hs; split at hs
        · cases hs
        · exact hg.fib _ _ s hs
      · split at hs
        · rw [setSess_sess] at hs; split at hs
          · cases hs
          · exact hg.fib _ _ s hs
        · exact hg.fib _ _ s hs
    · rw [(hn a).1]; simp only [downSys] at hL; split at hL
      · subst_vars; rw [setSess_sess] at hL; split at hL
        · cases hL
        · exact hg.fob _ _ L hL
      · split at hL
        · subst_vars; rw [setSess_sess] at hL; split at hL
          · cases hL
          · exact hg.fob _ _ L hL
        · exact hg.fob _ _ L hL
  | @rotate _ x d hd => exact hg.rot x d hd hgood
  | @tick _ x y _ _ _ _ => exact hg.putLocal hgood (NR.tick _ _ y)
  | @serve _ x y w rest _ _ =>
    refine hg.putLocal hgood (NR.same (fun b h => Or.inl h) (fun L h => Or.inl h) ?_)
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; split <;> trivial
  | @listDue _ x y _ _ => exact hg.putLocal hgood (NR.sendListing _ _ y)
  | @ackDue _ x y _ _ _ =>
    refine hg.putLocal hgood (NR.same (fun b h => Or.inl h) (fun L h => Or.inl h) ?_)
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact hg.dvle x
  | @stall _ x y _ =>
    refine hg.putLocal hgood (NR.same (fun b h => by cases h) (fun L h => Or.inl h) ?_)
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact hg.dvle x
  | @hold _ x y _ => exact hg.setNodeSess hgood rfl rfl
  | @unhold _ x y => exact hg.setNodeSess hgood rfl rfl
  | @deliver _ x y m rest sa d hxy hch hd =>
    have hr := recv_NR' hg hch sa
    unfold deliverSys at hgood ⊢; dsimp only at hgood ⊢
    rw [hr.rot] at hgood ⊢
    simp only [Bool.false_eq_true, ite_false] at hgood ⊢
    refine hg.putNR hgood (fun a b k hk => ?_) hr (fun a => hg.idok a x) (vle_refl _)
    simp only [chSet_apply] at hk; split at hk
    · rename_i h; obtain ⟨rfl, rfl⟩ := h; rw [hch]; exact List.mem_cons_of_mem _ hk
    · exact hk

theorem SReach2.ha {g : Sys Dev N} (h : SReach2 ev g) : HA ev g := by
  induction h with
  | init i hi => exact sys0_HA i hi
  | step _ hs ih => obtain ⟨l, hs⟩ := hs; exact hs.ha ih

/-- **No rotation in an honest system** (every reachable state). -/
theorem SReach2.no_rot {g : Sys Dev N} (h : SReach2 ev g) {x y : N} {m : Msg Dev}
    {rest : List (Msg Dev)} (hch : g.ch x y = m :: rest) (sa : Bool) :
    (recv ev (g.node y) x m sa).rot = false := h.ha.no_rot hch sa

end Engine2
end SyncModel
