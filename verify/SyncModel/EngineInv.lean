import SyncModel.Engine

/-!
# Engine invariants: honest messages, acks after apply (Y5), no false alarms (Y4)

`Hon` strengthens Y1's `Good`: vectors only grow; every hello / ack carries a
vector the sender really had (`v ≤` its current vector) and a checksum that is
the version set of a reachable state with exactly that vector; every delta /
listing was made from a state whose vector is below the sender's current one;
a listing's checksum is its own version set; a device's own entry of its
vector is its counter (it rotates as soon as a peer shows more).

Consequences:
- `SReach.ack_applied` (Y5, the part the machine guarantees): an `ack` in
  flight from `y` never claims more than `y` has applied.
- `SReach.no_diverged`, `SReach.compare_quiet` (Y4, no false alarm): in an
  honest system (dots name one write) `Diverged` is never reported, and a
  checksum comparison never asks for a repair.
-/

namespace SyncModel
namespace Engine

open Classical
set_option linter.unusedSectionVars false

variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] {ev : Dot Dev → Event Dev Rec}

theorem StoreStep.vle {s s' : State Dev} (h : StoreStep ev s s') : vle s.V s'.V := by
  cases h with
  | commit _ => exact vle_update _ _
  | prune _ => exact vle_refl _
  | delta _ _ _ => exact vle_join_left _ _
  | full _ => exact vle_join_left _ _

theorem StOk.vle {s s' : State Dev} (h : StOk ev s s') : vle s.V s'.V := by
  rcases h with h | h
  · rw [h]; exact vle_refl _
  · exact h.vle

variable (ev) in
/-- A checksum that is honest for vector `v`. -/
def DgH (v : VC Dev) (dg : Option (Set (Dot Dev))) : Prop :=
  ∀ D, dg = some D → ∃ s, Reach ev s ∧ s.V = v ∧ s.vers = D

variable (ev) in
/-- What a message from a sender with vector `V` may say. -/
def MsgH (V : VC Dev) : Msg Dev → Prop
  | .hello v dg => vle v V ∧ DgH ev v dg
  | .ack v dg => vle v V ∧ DgH ev v dg
  | .delta _ b => vle b.V V
  | .listing b dg => vle b.V V ∧ ∀ D, dg = some D → D = b.vers
  | _ => True

theorem MsgH.mono {V V' : VC Dev} (h : vle V V') {m : Msg Dev} (hm : MsgH ev V m) :
    MsgH ev V' m := by
  cases m with
  | hello v dg => exact ⟨vle_trans hm.1 h, hm.2⟩
  | ack v dg => exact ⟨vle_trans hm.1 h, hm.2⟩
  | delta f b => exact vle_trans hm h
  | listing b dg => exact ⟨vle_trans hm.1 h, hm.2⟩
  | _ => trivial

def FiH (n : Node Dev N) : Prop :=
  ∀ y fi, (n.sess y).fullIn = some fi → ∀ D, fi.dg = some D → D = fi.b.vers

structure NodeH (n : Node Dev N) : Prop where
  idc : n.st.V n.id = n.ctr
  dur : n.dur ≤ n.ctr
  fi : FiH n

variable (ev) in
structure Hon (g : Sys Dev N) : Prop where
  good : Good ev g
  node : ∀ x, NodeH (g.node x)
  ch : ∀ x y, ∀ m ∈ g.ch x y, MsgH ev (g.node x).st.V m

theorem adv_vle (n : Node Dev N) : vle (adv n) n.st.V := by
  intro j; unfold adv; by_cases hj : j = n.id
  · subst hj; simp
  · simp [Function.update_of_ne hj]

theorem adv_eq {n : Node Dev N} (hid : n.st.V n.id ≤ n.ctr) (hd : n.dur = n.ctr) :
    adv n = n.st.V := by
  funext j; unfold adv; by_cases hj : j = n.id
  · subst hj; simp; omega
  · simp [Function.update_of_ne hj]

theorem helloH {n : Node Dev N} (hst : Reach ev n.st) (hid : n.st.V n.id ≤ n.ctr) :
    MsgH ev n.st.V (helloOf n) := by
  refine ⟨adv_vle n, fun D hD => ?_⟩
  unfold dgOf at hD; split at hD
  · cases hD; exact ⟨n.st, hst, (adv_eq hid ‹_›).symm, rfl⟩
  · cases hD

theorem ackH {n : Node Dev N} (hst : Reach ev n.st) (hid : n.st.V n.id ≤ n.ctr) :
    MsgH ev n.st.V (ackOf n) := helloH hst hid

theorem listingH (n : Node Dev N) : MsgH ev n.st.V (.listing n.st (dgOf n)) := by
  refine ⟨vle_refl _, fun D hD => ?_⟩
  unfold dgOf at hD; split at hD
  · cases hD; rfl
  · cases hD

theorem FiH.setSess {n : Node Dev N} (hn : FiH n) {y : N} {s : Sess Dev}
    (hs : ∀ fi, s.fullIn = some fi → ∀ D, fi.dg = some D → D = fi.b.vers) :
    FiH (setSess n y s) := by
  intro z fi h
  by_cases hz : z = y
  · subst hz; simp only [SyncModel.Engine.setSess, Function.update_self] at h; exact hs fi h
  · simp only [SyncModel.Engine.setSess, Function.update_of_ne hz] at h; exact hn z fi h

theorem FiH.setSess' {n : Node Dev N} (hn : FiH n) {y : N} {s : Sess Dev}
    (hs : s.fullIn = (n.sess y).fullIn) : FiH (SyncModel.Engine.setSess n y s) :=
  hn.setSess (fun fi h => hn y fi (hs ▸ h))

theorem FiH.forward {n : Node Dev N} (hn : FiH n) : FiH (forward n) := by
  intro z fi h
  simp only [SyncModel.Engine.forward] at h
  split at h
  · exact hn z fi h
  · exact hn z fi h

variable (ev) in
/-- What every handler keeps: id, counter and durable mark unchanged, the
vector grows, listings being received keep honest checksums, the messages
sent are honest for the new vector, and without a rotation the own entry is
the counter. -/
structure HR (n : Node Dev N) (r : Res Dev N) : Prop where
  id : r.n.id = n.id
  ctr : r.n.ctr = n.ctr
  dur : r.n.dur = n.dur
  vle : vle n.st.V r.n.st.V
  idc : r.rot = false → r.n.st.V r.n.id ≤ r.n.ctr
  fi : FiH r.n
  out : ∀ m ∈ r.out, MsgH ev r.n.st.V m

theorem HR.same {n : Node Dev N} (hid : n.st.V n.id ≤ n.ctr) (hfi : FiH n) :
    HR ev n ⟨n, [], false⟩ :=
  ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi, by simp⟩

theorem sendListing_HR {n : Node Dev N} (hid : n.st.V n.id ≤ n.ctr) (hfi : FiH n) (y : N) : HR ev n (sendListing n y) := by
  unfold sendListing
  split
  · refine ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi.setSess' (by rfl), ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact listingH n
  · exact ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid,
      fun z fi h => (hfi.setSess' (y := y) (s := { n.sess y with listingDue := true }) (by rfl))
        z fi h, by simp⟩

theorem afterApply_HR {n : Node Dev N} (hst : Reach ev n.st) (hfi : FiH n) (x : N)
    (vs : VC Dev) : HR ev n (afterApply n x vs) := by
  unfold afterApply; dsimp only
  have h1 := hfi.setSess' (y := x) (s := { n.sess x with opt := vjoin (n.sess x).opt vs }) (by rfl)
  split
  · exact ⟨rfl, rfl, rfl, vle_refl _, (fun h => by cases h), h1, by simp⟩
  · rename_i hc
    refine ⟨rfl, rfl, rfl, vle_refl _, fun _ => by simp only [forward]; exact Nat.le_of_not_lt hc,
      h1.forward, ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm
    exact ackH hst (Nat.le_of_not_lt hc)

theorem compare_HR {n : Node Dev N} (hid : n.st.V n.id ≤ n.ctr) (hfi : FiH n) (x : N) (v : VC Dev)
    (dg : Option (Set (Dot Dev))) : HR ev n (compare n x v dg) := by
  unfold compare; split
  · split
    · refine ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi.setSess' (by rfl), ?_⟩
      intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial
    · exact HR.same hid hfi
  · exact HR.same hid hfi

theorem HR.of {n m : Node Dev N} {r : Res Dev N} (h : HR ev m r) (hid : m.id = n.id) (hc : m.ctr = n.ctr)
    (hd : m.dur = n.dur) (hv : SyncModel.vle n.st.V m.st.V) : HR ev n r :=
  ⟨h.id.trans hid, h.ctr.trans hc, h.dur.trans hd, vle_trans hv h.vle, h.idc, h.fi, h.out⟩

theorem endCheck_HR {n : Node Dev N} {r : Res Dev N} (hr : HR ev n r) (hrot : r.rot = false)
    (x : N) (fi : FullIn Dev) : HR ev n (endCheck r x fi) := by
  have hid := hr.idc hrot
  unfold endCheck
  split
  · split
    · split
      · exact ⟨hr.id, hr.ctr, hr.dur, hr.vle, fun _ => hid, hr.fi.setSess' (by rfl), hr.out⟩
      · have hl := sendListing_HR (ev := ev) hid hr.fi x
        refine ⟨hl.id.trans hr.id, hl.ctr.trans hr.ctr, hl.dur.trans hr.dur,
          vle_trans hr.vle hl.vle, fun _ => hl.idc (by unfold sendListing; split <;> rfl), hl.fi, ?_⟩
        intro m hm
        rcases List.mem_append.1 hm with hm | hm
        · exact (hr.out m hm).mono hl.vle
        · exact hl.out m hm
    · exact hr
  · exact hr

theorem finish_HR {n : Node Dev N} (hst : Reach ev n.st) (hid : n.st.V n.id ≤ n.ctr) (hfi : FiH n)
    (x : N) {fi : FullIn Dev} (hb : Reach ev fi.b) : HR ev n (finish ev n x fi) := by
  unfold finish; dsimp only
  have h0 : FiH (setSess n x { n.sess x with fullIn := none }) := hfi.setSess (fun fi h => by cases h)
  split
  · have hr := afterApply_HR (n := { setSess n x { n.sess x with fullIn := none } with
      st := full ev (setSess n x { n.sess x with fullIn := none }).st fi.b })
      (Reach.full hst hb) h0 x fi.b.V
    have hr' := hr.of (n := n) rfl rfl rfl (vle_join_left _ _)
    split
    · exact hr'
    · rename_i hrot; exact endCheck_HR hr' (Bool.eq_false_iff.2 hrot) x fi
  · refine ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, h0, ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial

theorem recv_HR {n : Node Dev N} (hst : Reach ev n.st) (hid : n.st.V n.id ≤ n.ctr) (hfi : FiH n)
    (hfo : FiOk ev n) (x : N) {m : Msg Dev} (hm : MsgOk ev m) (hmh : ∀ b dg, m = .listing b dg →
      ∀ D, dg = some D → D = b.vers) (rh : Bool) : HR ev n (recv ev n x m rh) := by
  have hhello : ∀ m ∈ (if rh then [helloOf n] else []), MsgH ev n.st.V m := by
    intro m hm; cases rh
    · simp at hm
    · simp only [ite_true, List.mem_singleton] at hm; subst hm; exact helloH hst hid
  cases m with
  | hello v dg =>
    simp only [recv]
    split
    · exact ⟨rfl, rfl, rfl, vle_refl _, (fun h => by cases h), hfi.setSess' (by rfl), by simp⟩
    · exact (compare_HR (n := setSess n x { n.sess x with
        hello := true, opt := v, fullOut := none, listingDue := false, repairing := false, dirty := true }) hid
        (hfi.setSess' (by rfl)) x v dg).of rfl rfl rfl (vle_refl _)
  | delta f b =>
    simp only [recv]
    split
    · exact HR.same hid hfi
    · split
      · rename_i hf
        exact (afterApply_HR (n := { n with st := delta ev n.st b f }) (Reach.delta hst hm.1 hf hm.2)
          hfi x b.V).of rfl rfl rfl (vle_join_left _ _)
      · exact ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi, hhello⟩
  | ack v dg =>
    simp only [recv]
    exact (compare_HR (n := setSess n x { n.sess x with
      opt := vjoin (n.sess x).opt v,
      fullOut := if ∃ L, (n.sess x).fullOut = some L ∧ vle L v then none else (n.sess x).fullOut })
      hid (hfi.setSess' (by rfl)) x v dg).of rfl rfl rfl (vle_refl _)
  | fullReq => simp only [recv]; exact sendListing_HR hid hfi x
  | listing b dg =>
    simp only [recv]
    have hd := hmh b dg rfl
    split
    · exact HR.same hid hfi
    · split
      · exact (finish_HR (n := setSess n x { n.sess x with repairing := false }) hst hid
          (hfi.setSess' (by rfl)) x (fi := ⟨b, dg, 0, 0, ∅⟩) hm).of rfl rfl rfl (vle_refl _)
      · refine ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi.setSess ?_, ?_⟩
        · intro fi h; cases h; exact hd
        · intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial
  | want w => simp only [recv]; exact ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi.setSess' (by rfl), by simp⟩
  | data w =>
    simp only [recv]
    split
    · exact HR.same hid hfi
    · rename_i fi hfi'
      have hb : Reach ev fi.b := hfo x fi hfi'
      split
      · exact ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi.setSess (fun fi h => by cases h), hhello⟩
      · split
        · exact finish_HR hst hid hfi x (fi := { fi with fetched := fi.fetched ∪ w, answered := fi.answered + 1 }) hb
        · exact ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid,
            hfi.setSess (fun fi' h => by cases h; exact hfi x fi hfi'), by simp⟩
  | gone =>
    simp only [recv]
    refine ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi.setSess (fun fi h => by cases h), ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial

theorem tick_HR {n : Node Dev N} (hid : n.st.V n.id ≤ n.ctr) (hfi : FiH n) (y : N) :
    HR ev n (tickRes n y) := by
  unfold tickRes
  split
  · exact ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi, by simp⟩
  · split
    · exact sendListing_HR hid hfi y
    · split
      · exact ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi.setSess' (by rfl), by simp⟩
      · refine ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi.setSess' (by rfl), ?_⟩
        intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact vle_refl _

theorem serve_HR {n : Node Dev N} (hid : n.st.V n.id ≤ n.ctr) (hfi : FiH n) (y : N)
    (w : Set (Dot Dev)) (rest : List (Set (Dot Dev))) : HR ev n (serveRes n y w rest) := by
  unfold serveRes
  split
  · refine ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi.setSess' (by rfl), ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; split <;> trivial
  · exact ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi, by simp⟩

theorem stall_HR {n : Node Dev N} (hst : Reach ev n.st) (hid : n.st.V n.id ≤ n.ctr) (hfi : FiH n)
    (y : N) : HR ev n (stallRes n y) := by
  refine ⟨rfl, rfl, rfl, vle_refl _, fun _ => hid, hfi.setSess (fun fi h => by cases h), ?_⟩
  intro m hm; simp only [stallRes, List.mem_singleton] at hm; subst hm; exact helloH hst hid

/-- Vectors only grow, in every step. -/
theorem Step.vle {g g' : Sys Dev N} (hg : Good ev g) (hs : Step ev g g') (z : N) :
    vle (g.node z).st.V (g'.node z).st.V := (hs.refines hg z).vle

theorem Hon.put {g : Sys Dev N} (hg : Hon ev g) {g' : Sys Dev N} (hgood : Good ev g')
    (hvle : ∀ z, vle (g.node z).st.V (g'.node z).st.V)
    (hnode : ∀ z, NodeH (g'.node z))
    (hch : ∀ a b, ∀ m ∈ g'.ch a b, m ∈ g.ch a b ∨ MsgH ev (g'.node a).st.V m) : Hon ev g' := by
  refine ⟨hgood, hnode, fun a b m hm => ?_⟩
  rcases hch a b m hm with h | h
  · exact (hg.ch a b m h).mono (hvle a)
  · exact h

theorem NodeH.of_HR {n : Node Dev N} {r : Res Dev N} (hn : NodeH n) (hr : HR ev n r)
    (hrot : r.rot = false) : NodeH r.n := by
  refine ⟨le_antisymm (hr.idc hrot) ?_, by rw [hr.dur, hr.ctr]; exact hn.dur, hr.fi⟩
  rw [hr.ctr, hr.id, ← hn.idc]; exact hr.vle _

theorem put_node (g : Sys Dev N) (x y : N) (n : Node Dev N) (ms : List (Msg Dev)) (z : N) :
    (put g x y n ms).node z = if z = x then n else g.node z := by
  simp only [put]; by_cases hz : z = x
  · subst hz; simp
  · simp [Function.update_of_ne hz, hz]

theorem put_ch (g : Sys Dev N) (x y : N) (n : Node Dev N) (ms : List (Msg Dev)) (a b : N) :
    (put g x y n ms).ch a b = if a = x ∧ b = y then g.ch a b ++ ms else g.ch a b := by
  simp only [put, chSet_apply]; split
  · rename_i h; obtain ⟨rfl, rfl⟩ := h; rfl
  · rfl

/-- A handler applied with `put`. -/
theorem Hon.putHR {g : Sys Dev N} (hg : Hon ev g) {x y : N} {r : Res Dev N} (hgood : Good ev (SyncModel.Engine.put g x y r.n r.out))
    (hr : HR ev (g.node x) r) (hrot : r.rot = false) : Hon ev (SyncModel.Engine.put g x y r.n r.out) := by
  refine hg.put hgood (fun z => ?_) (fun z => ?_) (fun a b m hm => ?_)
  · rw [put_node]; split
    · subst_vars; exact hr.vle
    · exact vle_refl _
  · rw [put_node]; split
    · subst_vars; exact (hg.node _).of_HR hr hrot
    · exact hg.node z
  · rw [put_ch] at hm; split at hm
    · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
      rcases List.mem_append.1 hm with hm | hm
      · exact Or.inl hm
      · right; rw [put_node, if_pos rfl]; exact hr.out m hm
    · exact Or.inl hm

theorem Hon.rot {g : Sys Dev N} (hgood : Good ev g) {x : N} {d : Dev}
    (hnode : ∀ z, z ≠ x → NodeH (g.node z))
    (hch : ∀ a b, a ≠ x → b ≠ x → ∀ m ∈ g.ch a b, MsgH ev (g.node a).st.V m)
    (hd : (g.node x).st.V d = 0) : Hon ev (rotSys g x d) := by
  refine ⟨hgood.rot x d, fun z => ?_, fun a b m hm => ?_⟩
  · simp only [rotSys]; split
    · exact ⟨hd, Nat.le_refl _, fun y fi h => by cases h⟩
    · rename_i hz
      exact ⟨(hnode z hz).idc, (hnode z hz).dur, (hnode z hz).fi.setSess (fun fi h => by cases h)⟩
  · simp only [rotSys] at hm; split at hm
    · simp at hm
    · rename_i hab; push Not at hab
      have := hch a b hab.1 hab.2 m hm
      simp only [rotSys, if_neg hab.1]; exact this

theorem hon_sys0 (i : N → Dev) : Hon ev (sys0 i : Sys Dev N) :=
  ⟨good_sys0 i, fun _ => ⟨rfl, Nat.le_refl _, fun _ _ h => by cases h⟩, fun _ _ m hm => by cases hm⟩

theorem Hon.step {g g' : Sys Dev N} (hg : Hon ev g) (hs : Step ev g g') : Hon ev g' := by
  have hgood' := Step.good hg.good hs
  have hvle := hs.vle hg.good
  cases hs with
  | @commit x r p hV hev =>
    refine hg.put hgood' hvle (fun z => ?_) (fun a b m hm => Or.inl hm)
    simp only [setNode]; by_cases hz : z = x
    · subst hz; simp only [Function.update_self]
      refine ⟨?_, ?_, (hg.node z).fi.forward⟩
      · show (SyncModel.commit ev (g.node z).st (g.node z).id r p).V (g.node z).id = (g.node z).ctr + 1
        simp only [SyncModel.commit, Function.update_self]; rw [hV]
      · show (g.node z).dur ≤ (g.node z).ctr + 1; have := (hg.node z).dur; omega
    · simp only [Function.update_of_ne hz]; exact hg.node z
  | @prune x t ht =>
    refine hg.put hgood' hvle (fun z => ?_) (fun a b m hm => Or.inl hm)
    simp only [setNode]; by_cases hz : z = x
    · subst hz; simp only [Function.update_self]
      exact ⟨(hg.node z).idc, (hg.node z).dur, (hg.node z).fi⟩
    · simp only [Function.update_of_ne hz]; exact hg.node z
  | @durable x =>
    refine hg.put hgood' hvle (fun z => ?_) (fun a b m hm => Or.inl hm)
    simp only [setNode]; by_cases hz : z = x
    · subst hz; simp only [Function.update_self]
      exact ⟨(hg.node z).idc, Nat.le_refl _, (hg.node z).fi⟩
    · simp only [Function.update_of_ne hz]; exact hg.node z
  | @up x y hxy hx hy =>
    have hn : ∀ z (s : Sess Dev), s.fullIn = none → NodeH (askFlush (setSess (g.node z) y s)) := by
      intro z s hs
      have h := hg.node z
      unfold askFlush; split
      · exact ⟨h.idc, h.dur, h.fi.setSess (fun fi h' => by rw [hs] at h'; cases h')⟩
      · exact ⟨h.idc, h.dur, h.fi.setSess (fun fi h' => by rw [hs] at h'; cases h')⟩
    have hn' : ∀ z (s : Sess Dev), s.fullIn = none → NodeH (askFlush (setSess (g.node z) x s)) := by
      intro z s hs
      have h := hg.node z
      unfold askFlush; split
      · exact ⟨h.idc, h.dur, h.fi.setSess (fun fi h' => by rw [hs] at h'; cases h')⟩
      · exact ⟨h.idc, h.dur, h.fi.setSess (fun fi h' => by rw [hs] at h'; cases h')⟩
    refine hg.put hgood' hvle (fun z => ?_) (fun a b m hm => ?_)
    · simp only [upSys]; split
      · exact hn x _ rfl
      · split
        · exact hn' y _ rfl
        · exact hg.node z
    · simp only [upSys] at hm ⊢; split at hm
      · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
        simp only [List.mem_singleton] at hm; subst hm; right; simp only [if_true]
        rw [askFlush_st]; exact helloH (hg.good.st a) (hg.node a).idc.le
      · split at hm
        · rename_i _ hab; obtain ⟨rfl, rfl⟩ := hab
          simp only [List.mem_singleton] at hm; subst hm; right
          simp only [if_neg hxy.symm, if_true]
          rw [askFlush_st]; exact helloH (hg.good.st a) (hg.node a).idc.le
        · exact Or.inl hm
  | @down x y =>
    refine hg.put hgood' hvle (fun z => ?_) (fun a b m hm => ?_)
    · have h := hg.node z
      simp only [downSys]; split
      · exact ⟨(hg.node x).idc, (hg.node x).dur, (hg.node x).fi.setSess (fun fi h => by cases h)⟩
      · split
        · exact ⟨(hg.node y).idc, (hg.node y).dur, (hg.node y).fi.setSess (fun fi h => by cases h)⟩
        · exact h
    · simp only [downSys] at hm; split at hm
      · simp at hm
      · exact Or.inl hm
  | @rotate x d hd =>
    exact Hon.rot hg.good (fun z _ => hg.node z) (fun a b _ _ m hm => hg.ch a b m hm) hd
  | @tick x y hu hh hd hf =>
    exact hg.putHR hgood' (tick_HR (hg.node x).idc.le (hg.node x).fi y)
      (by unfold tickRes; split
          · rfl
          · split
            · unfold sendListing; split <;> rfl
            · split <;> rfl)
  | @serve x y w rest hw =>
    exact hg.putHR hgood' (serve_HR (hg.node x).idc.le (hg.node x).fi y w rest)
      (by unfold serveRes; split <;> rfl)
  | @listDue x y hl hd =>
    exact hg.putHR hgood' (sendListing_HR (hg.node x).idc.le (hg.node x).fi y)
      (by unfold sendListing; split <;> rfl)
  | @stall x y hu =>
    exact hg.putHR hgood' (stall_HR (hg.good.st x) (hg.node x).idc.le (hg.node x).fi y) rfl
  | @deliver x y m rest rh d hxy hch hd =>
    have hm : MsgOk ev m := hg.good.ch x y m (by rw [hch]; exact List.mem_cons_self)
    have hmh : ∀ b dg, m = .listing b dg → ∀ D, dg = some D → D = b.vers := by
      intro b dg he D hD; subst he
      have h := hg.ch x y (.listing b dg) (by rw [hch]; exact List.mem_cons_self)
      exact h.2 D hD
    have hr := recv_HR (hg.good.st y) (hg.node y).idc.le (hg.node y).fi (hg.good.fi y) x hm hmh rh
    -- after the pop
    let g1 : Sys Dev N := ⟨g.node, chSet g.ch x y rest⟩
    have hg1 : Hon ev g1 := by
      refine ⟨hg.good.pop hch, hg.node, fun a b k hk => ?_⟩
      simp only [g1, chSet_apply] at hk; split at hk
      · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
        exact hg.ch _ _ k (by rw [hch]; exact List.mem_cons_of_mem _ hk)
      · exact hg.ch a b k hk
    unfold deliverSys at hgood' ⊢; dsimp only at hgood' ⊢
    split
    · -- rotation: everything of `y` is dropped
      rename_i hrot
      have hgood2 : Good ev (SyncModel.Engine.put g1 y x (recv ev (g.node y) x m rh).n
          (recv ev (g.node y) x m rh).out) := by
        have h := recv_spec (hg.good.st y) (hg.good.fi y) x hm rh
        refine (hg.good.pop hch).put ?_ h.2.1 h.2.2
        rcases h.1 with h1 | h1
        · rw [h1]; exact hg.good.st y
        · exact h1.reach (hg.good.st y)
      refine Hon.rot hgood2 (fun z hz => ?_) (fun a b ha hb k hk => ?_) ?_
      · rw [put_node, if_neg hz]; exact hg.node z
      · rw [put_ch, if_neg (fun h => ha h.1)] at hk; rw [put_node, if_neg ha]; exact hg1.ch a b k hk
      · rw [put_node, if_pos rfl]; exact hd
    · rename_i hrot
      exact hg1.putHR (by simpa [hrot] using hgood') hr (by simpa using hrot)

theorem SReach.hon {g : Sys Dev N} (h : SReach ev g) : Hon ev g := by
  induction h with
  | init i => exact hon_sys0 i
  | step _ hs ih => exact ih.step hs

/-! ### Y5: no ack before apply -/

/-- **Y5 (what the machine guarantees).** An `ack` in flight from `y` claims
nothing `y` has not applied: its vector is below `y`'s current vector, and
its checksum (if offered) is that of a reachable state with exactly that
vector. The machine sends the ack in the same step as the apply
(`after_apply`). It does *not* wait for the apply to be durable: see
`notes/engine.md` (Y5) for the desktop's order of journal write, ack, fsync. -/
theorem SReach.ack_applied {g : Sys Dev N} (h : SReach ev g) {x y : N} {v : VC Dev}
    {dg : Option (Set (Dot Dev))} (hm : Msg.ack v dg ∈ g.ch y x) :
    vle v (g.node y).st.V ∧ DgH ev v dg :=
  h.hon.ch y x _ hm

/-! ### Y4: no false alarm in an honest system -/

/-- A checksum comparison with an honest hello / ack never asks for a repair. -/
theorem compare_honest {n : Node Dev N} (hst : Reach ev n.st) {x : N} {v : VC Dev}
    {dg : Option (Set (Dot Dev))} (hdg : DgH ev v dg) : compare n x v dg = ⟨n, [], false⟩ := by
  unfold compare
  split
  · rename_i D
    obtain ⟨s, hs, hsV, hsD⟩ := hdg D rfl
    rw [if_neg]
    rintro ⟨-, hv, hD, -⟩
    exact hD (by rw [← hsD]; exact converge hs hst (hsV.trans hv))
  · rfl

/-- The end-of-reconcile check with an honest listing never reports `Diverged`
nor answers with a listing (`again`). -/
theorem endCheck_honest {r : Res Dev N} (hst : Reach ev r.n.st) (x : N) {fi : FullIn Dev}
    (hb : Reach ev fi.b) (hdg : ∀ D, fi.dg = some D → D = fi.b.vers) : endCheck r x fi = r := by
  unfold endCheck
  split
  · rename_i D hD
    rw [if_neg]
    rintro ⟨-, hV, hne⟩
    exact hne (by rw [hdg D hD]; exact (converge hst hb hV).symm)
  · rfl

/-- In every reachable state, an `ack` or `hello` in flight, delivered, never
triggers a checksum repair: `compare` is a no-op. -/
theorem SReach.compare_quiet {g : Sys Dev N} (h : SReach ev g) {x y : N} {m : Msg Dev}
    (hm : m ∈ g.ch x y) {v : VC Dev} {dg : Option (Set (Dot Dev))}
    (hv : m = .hello v dg ∨ m = .ack v dg) (n : Node Dev N) (hn : Reach ev n.st) (z : N) :
    compare n z v dg = ⟨n, [], false⟩ := by
  have := h.hon.ch x y m hm
  rcases hv with rfl | rfl
  · exact compare_honest hn this.2
  · exact compare_honest hn this.2

/-- No session is marked diverged. -/
def NoDiv (n : Node Dev N) : Prop := ∀ z, (n.sess z).diverged = false

theorem NoDiv.setSess {n : Node Dev N} (h : NoDiv n) {y : N} {s : Sess Dev}
    (hs : s.diverged = (n.sess y).diverged) : NoDiv (SyncModel.Engine.setSess n y s) := by
  intro z; by_cases hz : z = y
  · subst hz; simp only [SyncModel.Engine.setSess, Function.update_self]; rw [hs]; exact h z
  · simp only [SyncModel.Engine.setSess, Function.update_of_ne hz]; exact h z

theorem NoDiv.forward {n : Node Dev N} (h : NoDiv n) : NoDiv (SyncModel.Engine.forward n) := by
  intro z; simp only [SyncModel.Engine.forward]; split
  · exact h z
  · exact h z

theorem NoDiv.sendListing {n : Node Dev N} (h : NoDiv n) (y : N) : NoDiv (sendListing n y).n := by
  unfold SyncModel.Engine.sendListing; split
  · exact h.setSess (by rfl)
  · exact fun z => (h.setSess (y := y) (s := { n.sess y with listingDue := true }) (by rfl)) z

theorem NoDiv.afterApply {n : Node Dev N} (h : NoDiv n) (x : N) (vs : VC Dev) :
    NoDiv (afterApply n x vs).n := by
  unfold SyncModel.Engine.afterApply; dsimp only; split
  · exact h.setSess (by rfl)
  · exact (h.setSess (by rfl)).forward

theorem NoDiv.compare {n : Node Dev N} (h : NoDiv n) (x : N) (v : VC Dev)
    (dg : Option (Set (Dot Dev))) : NoDiv (compare n x v dg).n := by
  unfold SyncModel.Engine.compare; split
  · split
    · exact h.setSess (by rfl)
    · exact h
  · exact h

theorem NoDiv.finish {n : Node Dev N} (h : NoDiv n) (hst : Reach ev n.st) (x : N) {fi : FullIn Dev}
    (hb : Reach ev fi.b) (hdg : ∀ D, fi.dg = some D → D = fi.b.vers) :
    NoDiv (finish ev n x fi).n := by
  unfold SyncModel.Engine.finish; dsimp only
  have h0 : NoDiv (SyncModel.Engine.setSess n x { n.sess x with fullIn := none }) := h.setSess (by rfl)
  split
  · split
    · exact NoDiv.afterApply (n := { SyncModel.Engine.setSess n x { n.sess x with fullIn := none } with
        st := full ev (SyncModel.Engine.setSess n x { n.sess x with fullIn := none }).st fi.b }) h0 x fi.b.V
    · rw [endCheck_honest (by rw [afterApply_st]; exact Reach.full hst hb) x hb hdg]
      exact NoDiv.afterApply (n := { SyncModel.Engine.setSess n x { n.sess x with fullIn := none } with
        st := full ev (SyncModel.Engine.setSess n x { n.sess x with fullIn := none }).st fi.b }) h0 x fi.b.V
  · exact h0

theorem NoDiv.recv {n : Node Dev N} (h : NoDiv n) (hst : Reach ev n.st) (hfo : FiOk ev n)
    (hfi : FiH n) (x : N) {m : Msg Dev} (hm : MsgOk ev m)
    (hmh : ∀ b dg, m = .listing b dg → ∀ D, dg = some D → D = b.vers) (rh : Bool) :
    NoDiv (recv ev n x m rh).n := by
  cases m with
  | hello v dg =>
    simp only [SyncModel.Engine.recv]; split
    · exact h.setSess (by rfl)
    · exact (h.setSess (by rfl)).compare x v dg
  | delta f b =>
    simp only [SyncModel.Engine.recv]; split
    · exact h
    · split
      · exact NoDiv.afterApply (n := { n with st := delta ev n.st b f }) h x b.V
      · exact h
  | ack v dg => simp only [SyncModel.Engine.recv]; exact (h.setSess (by rfl)).compare x v dg
  | fullReq => simp only [SyncModel.Engine.recv]; exact h.sendListing x
  | listing b dg =>
    simp only [SyncModel.Engine.recv]; split
    · exact h
    · split
      · exact NoDiv.finish (n := SyncModel.Engine.setSess n x { n.sess x with repairing := false })
          (h.setSess (by rfl)) hst x (fi := ⟨b, dg, 0, 0, ∅⟩) hm (hmh b dg rfl)
      · exact h.setSess (by rfl)
  | want w => simp only [SyncModel.Engine.recv]; exact h.setSess (by rfl)
  | data w =>
    simp only [SyncModel.Engine.recv]; split
    · exact h
    · rename_i fi hfi'
      split
      · exact h.setSess (by rfl)
      · split
        · exact h.finish hst x (fi := { fi with
            fetched := fi.fetched ∪ w, answered := fi.answered + 1 }) (hfo x fi hfi') (hfi x fi hfi')
        · exact h.setSess (by rfl)
  | gone => simp only [SyncModel.Engine.recv]; exact h.setSess (by rfl)

theorem NoDiv.sess0 (n : Node Dev N) : NoDiv ({ n with sess := fun _ => sess0 } : Node Dev N) :=
  fun _ => rfl
theorem NoDiv.setSessF {n : Node Dev N} (h : NoDiv n) {y : N} {s : Sess Dev}
    (hs : s.diverged = false) : NoDiv (SyncModel.Engine.setSess n y s) := by
  intro z; by_cases hz : z = y
  · subst hz; simp only [SyncModel.Engine.setSess, Function.update_self]; exact hs
  · simp only [SyncModel.Engine.setSess, Function.update_of_ne hz]; exact h z

theorem NoDiv.askFlush {n : Node Dev N} (h : NoDiv n) : NoDiv (SyncModel.Engine.askFlush n) := by
  unfold SyncModel.Engine.askFlush; split
  · exact h
  · exact h

/-- **Y4, no false alarm.** In every execution of an honest system (a dot
names one write: the `ev` of `Store.lean`), no device ever marks a peer
`Diverged`, and (`SReach.compare_quiet`) no checksum comparison asks for a
repair. Hence a `Diverged` the real engine reports means that assumption
broke (two contents under one dot) or a replica was damaged; `Y4.sound` in
`EngineDigest.lean` makes that implication exact with contents. -/
theorem SReach.no_diverged {g : Sys Dev N} (h : SReach ev g) (x y : N) :
    ((g.node x).sess y).diverged = false := by
  suffices ∀ g, SReach ev g → ∀ x, NoDiv (g.node x) from this g h x y
  intro g h
  induction h with
  | init i => intro x z; rfl
  | step hr hs ih =>
    rename_i g g'
    have hon := hr.hon
    have setN : ∀ x (n : Node Dev N), NoDiv n → ∀ z, NoDiv ((setNode g x n).node z) := by
      intro x n hn z; simp only [setNode]; by_cases hz : z = x
      · subst hz; simp only [Function.update_self]; exact hn
      · simp only [Function.update_of_ne hz]; exact ih z
    have putN : ∀ x y (n : Node Dev N) ms, NoDiv n → ∀ z, NoDiv ((put g x y n ms).node z) := by
      intro x y n ms hn z; rw [put_node]; split
      · exact hn
      · exact ih z
    cases hs with
    | @commit x r p _ _ =>
      exact setN x _ (NoDiv.forward (n := { g.node x with
        st := SyncModel.commit ev (g.node x).st (g.node x).id r p, ctr := (g.node x).ctr + 1 }) (ih x))
    | @prune x t _ => exact setN x _ (ih x)
    | @durable x => exact setN x _ (ih x)
    | @up x y _ _ _ =>
      intro z; simp only [upSys]; split
      · exact ((ih x).setSessF rfl).askFlush
      · split
        · exact ((ih y).setSessF rfl).askFlush
        · exact ih z
    | @down x y =>
      intro z; simp only [downSys]; split
      · exact (ih x).setSessF rfl
      · split
        · exact (ih y).setSessF rfl
        · exact ih z
    | @rotate x d _ =>
      intro z; simp only [rotSys]; split
      · exact fun _ => rfl
      · exact (ih z).setSessF rfl
    | @tick x y _ _ _ _ =>
      refine putN x y _ _ ?_
      have h0 := ih x
      unfold tickRes; split
      · exact h0
      · split
        · exact h0.sendListing y
        · split
          · exact h0.setSess (by rfl)
          · exact h0.setSess (by rfl)
    | @serve x y w rest _ =>
      refine putN x y _ _ ?_
      unfold serveRes; split
      · exact (ih x).setSess (by rfl)
      · exact ih x
    | @listDue x y _ _ => exact putN x y _ _ ((ih x).sendListing y)
    | @stall x y _ => exact putN x y _ _ ((ih x).setSess (by rfl))
    | @deliver x y m rest rh d hxy hch hd =>
      have hm : MsgOk ev m := hon.good.ch x y m (by rw [hch]; exact List.mem_cons_self)
      have hmh : ∀ b dg, m = .listing b dg → ∀ D, dg = some D → D = b.vers := by
        intro b dg he D hD; subst he
        have h := hon.ch x y (.listing b dg) (by rw [hch]; exact List.mem_cons_self)
        exact h.2 D hD
      have hy := (ih y).recv (hon.good.st y) (hon.good.fi y) (hon.node y).fi x hm hmh rh
      intro z
      unfold deliverSys; dsimp only
      have hp : ∀ z, NoDiv ((put ⟨g.node, chSet g.ch x y rest⟩ y x (recv ev (g.node y) x m rh).n
          (recv ev (g.node y) x m rh).out).node z) := by
        intro z; rw [put_node]; split
        · exact hy
        · exact ih z
      split
      · simp only [rotSys]; split
        · exact fun _ => rfl
        · exact (hp z).setSessF rfl
      · exact hp z

end Engine
end SyncModel
