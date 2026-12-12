import SyncModel.EngineProgress

/-!
# The sync engine as the code is (record sync)

`Engine.lean` models `sync/src/machine.rs` without the fixes listed below.
This file is the same kind of model for the code as it is. What differs, and
how it is modelled:

- **A1 (durable vector).** `hello` and `ack` show `Replica::hello_vector`: the
  vector of the last flush (`durable_v`, any device's dots), own entry cut at
  the durable mark. Model: `dv`, set to the replica's vector by `durable`
  (which also sets `dur := ctr`, so the own entry of `dv` is durable).
- **A1 + F1 (acks after the flush, to every peer).** `after_apply` joins the
  applied `vs` into `ack_need`; `acks_due` sends one ack with the hello vector
  to *every ready peer* once that vector covers `ack_need`. Model: `need`
  (monotone join of everything applied), and per session `ackOwed`, set on
  every ready session at each apply; `ackDue x y` sends `ack dv` to `y` when
  `need ≤ dv`. (The code sends to all at once and clears `ack_need`; one
  peer at a time with a monotone `need` allows more orders, never fewer.)
- **F2 (`ack.hold`, one large catch-up at a time).** A transfer is one message
  here (`Engine.lean`'s `Assembler` note), so a catch-up never spans two steps
  and the code's "drop a second catch-up, hello again later" path has no
  model counterpart. The hold itself — a peer taking a catch-up from a third
  device asks the others to wait — is the environment step `hold`; the timer
  `unhold` ends it (`hold_until`, at most `3 × catchup_hold_ms`).
- **A7 (union repair).** A listing whose vector equals the receiver's takes the
  `repair_union` path: no `full_in`, `ack_need ⊔= vs`, acks owed. What it
  would fetch (`lost_wants`) is empty in every reachable state
  (`lost_empty`), so restoring is not modelled.
- **G3 (`screen_sender`).** Assumed to accept: honest peers of the same epoch
  after the base (`Epochs.never_screened`; the screening rule itself is the
  disconnect model's subject).
- Digests, repair requests and `Diverged` are left out: in an honest system the
  comparison never fires (`EngineInv.SReach.compare_quiet`, `no_diverged`;
  here too `converge` holds, `SReach2.converge`).
- **Device ids are fresh** (`rotate` and a rotation inside `deliver` pick an
  id no device uses or has seen; ids start distinct): the code draws random
  ids, `Identity.lean` (`u3_clean`) is the model of that. With it no message
  of an honest system makes a device rotate (`SReach2.no_rot`).

Each `LStep` constructor is one input of `Machine::handle` or a part of one;
as in `Engine.lean`, the parts that the code runs inside one handler
(`send_due`, `serve_fetches`, `acks_due`, a due listing after `durable`) are
separate steps here, so the model allows more interleavings than the code.

Results in this file (Y1 for the current code): `LStep.refines`,
`SReach2.reach`, `SReach2.vers_eq`, `SReach2.converge`; and the honesty /
identity invariants used by the progress proof (`Engine2Progress.lean`).
-/

namespace SyncModel
namespace Engine2

open Classical
open SyncModel.Engine (Msg pend IsDelta StoreStep MsgOk StOk needed wants chSet chSet_apply)
set_option linter.unusedSectionVars false

/-- A session (`Peer`, record part, current code). -/
structure Sess (Dev : Type) where
  up : Bool := false
  hello : Bool := false
  opt : VC Dev := vzero
  dirty : Bool := false
  fullOut : Option (VC Dev) := none
  listingDue : Bool := false
  /-- The listing being fetched for (one `full_want` per listing here). -/
  fullIn : Option (State Dev) := none
  owe : List (Set (Dot Dev)) := []
  ackOwed : Bool := false
  held : Bool := false

structure Node (Dev N : Type) where
  st : State Dev
  id : Dev
  ctr : Nat
  dur : Nat
  /-- `durable_v`: the vector at the last flush (the hello vector). -/
  dv : VC Dev
  /-- `ack_need`, joined over every apply. -/
  need : VC Dev
  sess : N → Sess Dev

structure Sys (Dev N : Type) where
  node : N → Node Dev N
  ch : N → N → List (Msg Dev)

structure Res (Dev N : Type) where
  n : Node Dev N
  out : List (Msg Dev)
  rot : Bool

section Handlers
variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] (ev : Dot Dev → Event Dev Rec)

def setSess (n : Node Dev N) (y : N) (s : Sess Dev) : Node Dev N :=
  { n with sess := Function.update n.sess y s }

def Ready (s : Sess Dev) : Prop := s.up = true ∧ s.hello = true

/-- `Changed` / forwarding: every ready peer gets a delta due. -/
noncomputable def fwd (n : Node Dev N) : Node Dev N :=
  { n with sess := fun z => if Ready (n.sess z) then { n.sess z with dirty := true } else n.sess z }

/-- `ack_need` raised: every ready peer is owed an ack. -/
noncomputable def owed (n : Node Dev N) : Node Dev N :=
  { n with sess := fun z => if Ready (n.sess z) then { n.sess z with ackOwed := true } else n.sess z }

/-- `send_listing`. -/
noncomputable def sendListing (n : Node Dev N) (y : N) : Res Dev N :=
  if n.dur = n.ctr then
    ⟨setSess n y { n.sess y with fullOut := some n.st.V, opt := n.st.V, dirty := false, listingDue := false }, [.listing n.st none], false⟩
  else ⟨setSess n y { n.sess y with listingDue := true }, [], false⟩

/-- `after_apply`: belief up; rotate if the replica saw more of my id than I
issued; else ack owed (after the flush, to every ready peer) and forward. -/
noncomputable def afterApply (n : Node Dev N) (x : N) (vs : VC Dev) : Res Dev N :=
  let n1 := setSess n x { n.sess x with opt := vjoin (n.sess x).opt vs }
  if n1.ctr < n1.st.V n1.id then ⟨n1, [], true⟩
  else ⟨fwd (owed { n1 with need := vjoin n1.need vs }), [], false⟩

/-- `finish_full` with the fetched dots `w`. -/
noncomputable def finish (n : Node Dev N) (x : N) (b : State Dev) (w : Set (Dot Dev)) : Res Dev N :=
  let n0 := setSess n x { n.sess x with fullIn := none }
  if needed n0.st b ⊆ w then afterApply { n0 with st := full ev n0.st b } x b.V
  else ⟨n0, [.fullReq], false⟩

/-- `lost_wants`: versions of the listing my vector covers that I lack. -/
def lost (a b : State Dev) : Set (Dot Dev) := {d | d ∈ b.vers ∧ cov a.V d ∧ d ∉ a.vers}

/-- Device `n` handles message `m` from peer `x`. `sa`: the code's optional
message here (the ack after a hello, the rate-limited re-hello after `Gap`). -/
noncomputable def recv (n : Node Dev N) (x : N) (m : Msg Dev) (sa : Bool) : Res Dev N :=
  match m with
  | .hello v _ =>
    let n1 := setSess n x { n.sess x with hello := true, opt := v, fullOut := none, listingDue := false, dirty := true, held := false }
    if n.ctr < v n.id then ⟨n1, [], true⟩
    else ⟨n1, if sa then [.ack n.dv none] else [], false⟩
  | .delta f b =>
    if (n.sess x).hello = false then ⟨n, [], false⟩
    else if vle f n.st.V then afterApply { n with st := delta ev n.st b f } x b.V
    else ⟨n, if sa then [.hello n.dv none] else [], false⟩
  | .ack v _ =>
    let s := n.sess x
    ⟨setSess n x { s with opt := vjoin s.opt v, fullOut := if ∃ L, s.fullOut = some L ∧ vle L v then none else s.fullOut }, [], false⟩
  | .fullReq => sendListing n x
  | .listing b _ =>
    if (n.sess x).hello = false then ⟨n, [], false⟩
    else if b.V = n.st.V then
      if lost n.st b = ∅ then
        ⟨owed { setSess n x { n.sess x with fullIn := none } with need := vjoin n.need b.V }, [], false⟩
      else ⟨n, [], false⟩
    else if wants n.st b = ∅ then finish ev n x b ∅
    else ⟨setSess n x { n.sess x with fullIn := some b }, [.want (wants n.st b)], false⟩
  | .want w => ⟨setSess n x { n.sess x with owe := (n.sess x).owe ++ [w] }, [], false⟩
  | .data w =>
    match (n.sess x).fullIn with
    | none => ⟨n, [], false⟩
    | some b => finish ev n x b w
  | .gone => ⟨setSess n x { n.sess x with fullIn := none }, [.fullReq], false⟩

/-- `send_delta` when the timer is due. -/
noncomputable def tickRes (n : Node Dev N) (y : N) : Res Dev N :=
  if n.dur ≠ n.ctr then ⟨n, [], false⟩
  else if ¬ vle n.st.H (n.sess y).opt then sendListing n y
  else if vle n.st.V (n.sess y).opt then ⟨setSess n y { n.sess y with dirty := false }, [], false⟩
  else ⟨setSess n y { n.sess y with opt := vjoin (n.sess y).opt n.st.V, dirty := false },
    [.delta (n.sess y).opt n.st], false⟩

/-- `serve_fetches` for the first owed `full_want`. -/
noncomputable def serveRes (n : Node Dev N) (y : N) (w : Set (Dot Dev))
    (rest : List (Set (Dot Dev))) : Res Dev N :=
  ⟨setSess n y { n.sess y with owe := rest }, [if w ⊆ n.st.vers then .data w else .gone], false⟩

/-- `acks_due` towards one peer. -/
noncomputable def ackRes (n : Node Dev N) (y : N) : Res Dev N :=
  ⟨setSess n y { n.sess y with ackOwed := false }, [.ack n.dv none], false⟩

/-- A stalled exchange is dropped and restarted with `hello`. -/
noncomputable def stallRes (n : Node Dev N) (y : N) : Res Dev N :=
  ⟨setSess n y { n.sess y with fullIn := none }, [.hello n.dv none], false⟩

noncomputable def commitNode (n : Node Dev N) (r : Rec) (p : Bool) : Node Dev N :=
  fwd { n with st := commit ev n.st n.id r p, ctr := n.ctr + 1 }

end Handlers

section System
variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] (ev : Dot Dev → Event Dev Rec)

def setNode (g : Sys Dev N) (x : N) (n : Node Dev N) : Sys Dev N :=
  ⟨Function.update g.node x n, g.ch⟩

def put (g : Sys Dev N) (x y : N) (n : Node Dev N) (ms : List (Msg Dev)) : Sys Dev N :=
  ⟨Function.update g.node x n, chSet g.ch x y (g.ch x y ++ ms)⟩

def sess0 : Sess Dev := {}

def rotSys (g : Sys Dev N) (x : N) (d : Dev) : Sys Dev N where
  node z := if z = x then { g.node x with id := d, ctr := 0, dur := 0, sess := fun _ => sess0 }
    else setSess (g.node z) x sess0
  ch a b := if a = x ∨ b = x then [] else g.ch a b

def downSys (g : Sys Dev N) (x y : N) : Sys Dev N where
  node z := if z = x then setSess (g.node x) y sess0
    else if z = y then setSess (g.node y) x sess0 else g.node z
  ch a b := if (a = x ∧ b = y) ∨ (a = y ∧ b = x) then [] else g.ch a b

noncomputable def upSys (g : Sys Dev N) (x y : N) : Sys Dev N where
  node z := if z = x then setSess (g.node x) y { up := true }
    else if z = y then setSess (g.node y) x { up := true } else g.node z
  ch a b := if a = x ∧ b = y then [.hello (g.node x).dv none]
    else if a = y ∧ b = x then [.hello (g.node y).dv none] else g.ch a b

def deliverSys (g : Sys Dev N) (x y : N) (rest : List (Msg Dev)) (r : Res Dev N) (d : Dev) :
    Sys Dev N :=
  let g2 := put ⟨g.node, chSet g.ch x y rest⟩ y x r.n r.out
  if r.rot then rotSys g2 y d else g2

/-- `d` is a fresh device id: no device uses it, no replica has seen it. -/
def Fresh (g : Sys Dev N) (d : Dev) : Prop := ∀ z, (g.node z).id ≠ d ∧ (g.node z).st.V d = 0

/-- Step labels (for fairness, `Engine2Progress.lean`). -/
inductive Lbl (Dev Rec N : Type) where
  | commit (x : N) (r : Rec) (p : Bool)
  | prune (x : N) (t : Dot Dev)
  | durable (x : N)
  | up (x y : N)
  | down (x y : N)
  | rotate (x : N) (d : Dev)
  | tick (x y : N)
  | serve (x y : N)
  | listDue (x y : N)
  | ackDue (x y : N)
  | stall (x y : N)
  | hold (x y : N)
  | unhold (x y : N)
  | deliver (x y : N) (sa : Bool) (d : Dev)

inductive LStep : Lbl Dev Rec N → Sys Dev N → Sys Dev N → Prop
  | commit {g : Sys Dev N} {x : N} {r : Rec} {p : Bool} :
      (g.node x).st.V (g.node x).id = (g.node x).ctr →
      ev ⟨(g.node x).id, (g.node x).st.V (g.node x).id⟩ = ⟨r, p, (g.node x).st.V⟩ →
      LStep (.commit x r p) g (setNode g x (commitNode ev (g.node x) r p))
  | prune {g : Sys Dev N} {x : N} {t : Dot Dev} : t ∈ (g.node x).st.tombs →
      LStep (.prune x t) g (setNode g x { g.node x with st := prune (g.node x).st t })
  | durable {g : Sys Dev N} {x : N} :
      LStep (.durable x) g (setNode g x { g.node x with dur := (g.node x).ctr, dv := (g.node x).st.V })
  | up {g : Sys Dev N} {x y : N} : x ≠ y → ((g.node x).sess y).up = false →
      ((g.node y).sess x).up = false → LStep (.up x y) g (upSys g x y)
  | down {g : Sys Dev N} {x y : N} : LStep (.down x y) g (downSys g x y)
  | rotate {g : Sys Dev N} {x : N} {d : Dev} : Fresh g d → LStep (.rotate x d) g (rotSys g x d)
  | tick {g : Sys Dev N} {x y : N} : Ready ((g.node x).sess y) →
      ((g.node x).sess y).dirty = true → ((g.node x).sess y).fullOut = none →
      ((g.node x).sess y).held = false →
      LStep (.tick x y) g (put g x y (tickRes (g.node x) y).n (tickRes (g.node x) y).out)
  | serve {g : Sys Dev N} {x y : N} {w : Set (Dot Dev)} {rest : List (Set (Dot Dev))} :
      ((g.node x).sess y).owe = w :: rest → (g.node x).dur = (g.node x).ctr →
      LStep (.serve x y) g (put g x y (serveRes (g.node x) y w rest).n (serveRes (g.node x) y w rest).out)
  | listDue {g : Sys Dev N} {x y : N} : ((g.node x).sess y).listingDue = true →
      (g.node x).dur = (g.node x).ctr →
      LStep (.listDue x y) g (put g x y (sendListing (g.node x) y).n (sendListing (g.node x) y).out)
  | ackDue {g : Sys Dev N} {x y : N} : Ready ((g.node x).sess y) →
      ((g.node x).sess y).ackOwed = true → vle (g.node x).need (g.node x).dv →
      LStep (.ackDue x y) g (put g x y (ackRes (g.node x) y).n (ackRes (g.node x) y).out)
  | stall {g : Sys Dev N} {x y : N} : ((g.node x).sess y).up = true →
      LStep (.stall x y) g (put g x y (stallRes (g.node x) y).n (stallRes (g.node x) y).out)
  | hold {g : Sys Dev N} {x y : N} : ((g.node x).sess y).up = true →
      LStep (.hold x y) g (setNode g x (setSess (g.node x) y { (g.node x).sess y with held := true }))
  | unhold {g : Sys Dev N} {x y : N} :
      LStep (.unhold x y) g (setNode g x (setSess (g.node x) y { (g.node x).sess y with held := false }))
  | deliver {g : Sys Dev N} {x y : N} {m : Msg Dev} {rest : List (Msg Dev)} {sa : Bool} {d : Dev} :
      x ≠ y → g.ch x y = m :: rest → ((recv ev (g.node y) x m sa).rot = true → Fresh g d) →
      LStep (.deliver x y sa d) g (deliverSys g x y rest (recv ev (g.node y) x m sa) d)

def Step (g g' : Sys Dev N) : Prop := ∃ l, LStep ev l g g'

/-- Every device starts empty under its own id (ids distinct), nothing connected. -/
def sys0 (i : N → Dev) : Sys Dev N :=
  ⟨fun x => ⟨SyncModel.init, i x, 0, 0, vzero, vzero, fun _ => sess0⟩, fun _ _ => []⟩

inductive SReach2 : Sys Dev N → Prop
  | init (i : N → Dev) : Function.Injective i → SReach2 (sys0 i)
  | step {g g' : Sys Dev N} : SReach2 g → Step ev g g' → SReach2 g'

end System

/-! ## Basic frame lemmas -/

section Frame
variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] {ev : Dot Dev → Event Dev Rec}

@[simp] theorem setSess_st (n : Node Dev N) (y : N) (s : Sess Dev) : (setSess n y s).st = n.st := rfl
@[simp] theorem setSess_id (n : Node Dev N) (y : N) (s : Sess Dev) : (setSess n y s).id = n.id := rfl
@[simp] theorem setSess_ctr (n : Node Dev N) (y : N) (s : Sess Dev) : (setSess n y s).ctr = n.ctr := rfl
@[simp] theorem setSess_dur (n : Node Dev N) (y : N) (s : Sess Dev) : (setSess n y s).dur = n.dur := rfl
@[simp] theorem setSess_dv (n : Node Dev N) (y : N) (s : Sess Dev) : (setSess n y s).dv = n.dv := rfl
@[simp] theorem setSess_need (n : Node Dev N) (y : N) (s : Sess Dev) : (setSess n y s).need = n.need := rfl
theorem setSess_sess (n : Node Dev N) (y : N) (s : Sess Dev) (z : N) :
    (setSess n y s).sess z = if z = y then s else n.sess z := by
  simp only [setSess, Function.update_apply]
@[simp] theorem setSess_self (n : Node Dev N) (y : N) (s : Sess Dev) : (setSess n y s).sess y = s := by
  simp [setSess_sess]
@[simp] theorem fwd_st (n : Node Dev N) : (fwd n).st = n.st := rfl
@[simp] theorem fwd_id (n : Node Dev N) : (fwd n).id = n.id := rfl
@[simp] theorem fwd_ctr (n : Node Dev N) : (fwd n).ctr = n.ctr := rfl
@[simp] theorem fwd_dur (n : Node Dev N) : (fwd n).dur = n.dur := rfl
@[simp] theorem fwd_dv (n : Node Dev N) : (fwd n).dv = n.dv := rfl
@[simp] theorem fwd_need (n : Node Dev N) : (fwd n).need = n.need := rfl
@[simp] theorem owed_st (n : Node Dev N) : (owed n).st = n.st := rfl
@[simp] theorem owed_id (n : Node Dev N) : (owed n).id = n.id := rfl
@[simp] theorem owed_ctr (n : Node Dev N) : (owed n).ctr = n.ctr := rfl
@[simp] theorem owed_dur (n : Node Dev N) : (owed n).dur = n.dur := rfl
@[simp] theorem owed_dv (n : Node Dev N) : (owed n).dv = n.dv := rfl
@[simp] theorem owed_need (n : Node Dev N) : (owed n).need = n.need := rfl

theorem fwd_sess (n : Node Dev N) (z : N) :
    (fwd n).sess z = if Ready (n.sess z) then { n.sess z with dirty := true } else n.sess z := rfl
theorem owed_sess (n : Node Dev N) (z : N) :
    (owed n).sess z = if Ready (n.sess z) then { n.sess z with ackOwed := true } else n.sess z := rfl

theorem put_node (g : Sys Dev N) (x y : N) (n : Node Dev N) (ms : List (Msg Dev)) (z : N) :
    (put g x y n ms).node z = if z = x then n else g.node z := by
  simp only [put, Function.update_apply]

theorem put_ch (g : Sys Dev N) (x y : N) (n : Node Dev N) (ms : List (Msg Dev)) (a b : N) :
    (put g x y n ms).ch a b = if a = x ∧ b = y then g.ch x y ++ ms else g.ch a b := by
  simp only [put, chSet_apply]

theorem setNode_node (g : Sys Dev N) (x : N) (n : Node Dev N) (z : N) :
    (setNode g x n).node z = if z = x then n else g.node z := by
  simp only [setNode, Function.update_apply]

/-- The replica a handler result holds: the old one, or one `Store` step. -/
theorem sendListing_st (n : Node Dev N) (y : N) : (sendListing n y).n.st = n.st := by
  unfold sendListing; split <;> rfl

theorem afterApply_st (n : Node Dev N) (x : N) (vs : VC Dev) : (afterApply n x vs).n.st = n.st := by
  unfold afterApply; dsimp only; split <;> rfl

theorem tick_st (n : Node Dev N) (y : N) : (tickRes n y).n.st = n.st := by
  unfold tickRes; split
  · rfl
  · split
    · exact sendListing_st _ _
    · split <;> rfl

end Frame

/-! ## Y1 for the current code: every replica changes by at most one `Store` step -/

section Y1
variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] {ev : Dot Dev → Event Dev Rec}

variable (ev) in
def FiOk (n : Node Dev N) : Prop := ∀ y b, (n.sess y).fullIn = some b → Reach ev b

variable (ev) in
structure Good (g : Sys Dev N) : Prop where
  st : ∀ x, Reach ev (g.node x).st
  fi : ∀ x, FiOk ev (g.node x)
  ch : ∀ x y, ∀ m ∈ g.ch x y, MsgOk ev m

variable (ev) in
def RO (r : Res Dev N) : Prop := FiOk ev r.n ∧ ∀ m ∈ r.out, MsgOk ev m

theorem FiOk.setSess {n : Node Dev N} (hn : FiOk ev n) {y : N} {s : Sess Dev}
    (hs : ∀ b, s.fullIn = some b → Reach ev b) : FiOk ev (setSess n y s) := by
  intro z b h; rw [setSess_sess] at h; split at h
  · exact hs b h
  · exact hn z b h

theorem FiOk.setSess' {n : Node Dev N} (hn : FiOk ev n) {y : N} {s : Sess Dev}
    (hs : s.fullIn = (n.sess y).fullIn) : FiOk ev (Engine2.setSess n y s) :=
  hn.setSess (fun b h => hn y b (hs ▸ h))

theorem FiOk.fwd {n : Node Dev N} (hn : FiOk ev n) : FiOk ev (fwd n) := by
  intro z b h; rw [fwd_sess] at h; split at h
  · exact hn z b h
  · exact hn z b h

theorem FiOk.owed {n : Node Dev N} (hn : FiOk ev n) : FiOk ev (owed n) := by
  intro z b h; rw [owed_sess] at h; split at h
  · exact hn z b h
  · exact hn z b h

theorem FiOk.with {n : Node Dev N} (hn : FiOk ev n) (st : State Dev) (need : VC Dev) :
    FiOk ev { n with st := st, need := need } := hn

theorem RO.sendListing {n : Node Dev N} (hst : Reach ev n.st) (hn : FiOk ev n) (y : N) :
    RO ev (sendListing n y) := by
  unfold SyncModel.Engine2.sendListing; split
  · refine ⟨hn.setSess (fun b h => hn y b h), ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact hst
  · exact ⟨hn.setSess (fun b h => hn y b h), by simp⟩

theorem RO.afterApply {n : Node Dev N} (hn : FiOk ev n) (x : N) (vs : VC Dev) :
    RO ev (afterApply n x vs) := by
  unfold SyncModel.Engine2.afterApply; dsimp only
  have h1 := hn.setSess (y := x) (s := { n.sess x with opt := vjoin (n.sess x).opt vs })
    (fun b h => hn x b h)
  split
  · exact ⟨h1, by simp⟩
  · exact ⟨(h1.with _ _).owed.fwd, by simp⟩

theorem finish_spec {n : Node Dev N} (hst : Reach ev n.st) (hn : FiOk ev n) (x : N)
    {b : State Dev} (hb : Reach ev b) (w : Set (Dot Dev)) :
    StOk ev n.st (finish ev n x b w).n.st ∧ RO ev (finish ev n x b w) := by
  unfold finish; dsimp only
  have h0 : FiOk ev (setSess n x { n.sess x with fullIn := none }) :=
    hn.setSess (fun b h => by cases h)
  split
  · refine ⟨Or.inr ?_, RO.afterApply (n := { setSess n x { n.sess x with fullIn := none } with
      st := full ev n.st b }) h0 x b.V⟩
    rw [afterApply_st]; exact StoreStep.full hb
  · refine ⟨Or.inl rfl, h0, ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial

theorem recv_spec {n : Node Dev N} (hst : Reach ev n.st) (hn : FiOk ev n) (x : N) {m : Msg Dev}
    (hm : MsgOk ev m) (sa : Bool) :
    StOk ev n.st (recv ev n x m sa).n.st ∧ RO ev (recv ev n x m sa) := by
  have hT : ∀ (l : List (Msg Dev)), (∀ m ∈ l, ¬ IsDelta m ∧ ¬ ∃ b dg, m = .listing b dg) →
      ∀ m ∈ l, MsgOk ev m := by
    intro l h m hm
    have := h m hm
    cases m with
    | delta f b => exact absurd trivial this.1
    | listing b dg => exact absurd ⟨b, dg, rfl⟩ this.2
    | _ => trivial
  cases m with
  | hello v dg =>
    simp only [recv]
    have h1 := hn.setSess (y := x) (s := { n.sess x with hello := true, opt := v, fullOut := none, listingDue := false, dirty := true, held := false }) (fun b h => hn x b h)
    split
    · exact ⟨Or.inl rfl, h1, by simp⟩
    · refine ⟨Or.inl rfl, h1, hT _ ?_⟩
      intro m hm; split at hm
      · simp only [List.mem_singleton] at hm; subst hm; exact ⟨id, by simp⟩
      · simp at hm
  | delta f b =>
    simp only [recv]
    split
    · exact ⟨Or.inl rfl, hn, by simp⟩
    · split
      · rename_i hf
        refine ⟨Or.inr ?_, RO.afterApply (n := { n with st := delta ev n.st b f }) hn x b.V⟩
        rw [afterApply_st]; exact StoreStep.delta hm.1 hf hm.2
      · refine ⟨Or.inl rfl, hn, hT _ ?_⟩
        intro m hm; split at hm
        · simp only [List.mem_singleton] at hm; subst hm; exact ⟨id, by simp⟩
        · simp at hm
  | ack v dg =>
    simp only [recv]
    exact ⟨Or.inl rfl, hn.setSess' rfl, by simp⟩
  | fullReq =>
    simp only [recv]
    exact ⟨Or.inl (sendListing_st _ _), RO.sendListing hst hn x⟩
  | listing b dg =>
    simp only [recv]
    split
    · exact ⟨Or.inl rfl, hn, by simp⟩
    · split
      · split
        · exact ⟨Or.inl rfl, (hn.setSess (fun b h => by cases h)).with _ _ |>.owed, by simp⟩
        · exact ⟨Or.inl rfl, hn, by simp⟩
      · split
        · exact finish_spec hst hn x hm ∅
        · refine ⟨Or.inl rfl, hn.setSess ?_, ?_⟩
          · intro b' h; cases h; exact hm
          · intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial
  | want w =>
    simp only [recv]
    exact ⟨Or.inl rfl, hn.setSess' rfl, by simp⟩
  | data w =>
    simp only [recv]
    split
    · exact ⟨Or.inl rfl, hn, by simp⟩
    · rename_i b hb
      exact finish_spec hst hn x (hn x b hb) w
  | gone =>
    simp only [recv]
    refine ⟨Or.inl rfl, hn.setSess (fun b h => by cases h), ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial

theorem tick_spec {n : Node Dev N} (hst : Reach ev n.st) (hn : FiOk ev n) (y : N) :
    RO ev (tickRes n y) := by
  unfold tickRes
  split
  · exact ⟨hn, by simp⟩
  · split
    · exact RO.sendListing hst hn y
    · rename_i hH
      push Not at hH
      split
      · exact ⟨hn.setSess' rfl, by simp⟩
      · refine ⟨hn.setSess' rfl, ?_⟩
        intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact ⟨hst, hH⟩

theorem Good.put {g : Sys Dev N} (hg : Good ev g) {x y : N} {n : Node Dev N} {ms : List (Msg Dev)}
    (hst : Reach ev n.st) (hn : FiOk ev n) (hms : ∀ m ∈ ms, MsgOk ev m) :
    Good ev (put g x y n ms) := by
  refine ⟨fun z => ?_, fun z => ?_, fun a b m hm => ?_⟩
  · rw [put_node]; split
    · exact hst
    · exact hg.st z
  · rw [put_node]; split
    · exact hn
    · exact hg.fi z
  · rw [put_ch] at hm; split at hm
    · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
      rcases List.mem_append.1 hm with hm | hm
      · exact hg.ch _ _ m hm
      · exact hms m hm
    · exact hg.ch a b m hm

theorem Good.pop {g : Sys Dev N} (hg : Good ev g) {x y : N} {m : Msg Dev} {rest : List (Msg Dev)}
    (h : g.ch x y = m :: rest) : Good ev ⟨g.node, chSet g.ch x y rest⟩ := by
  refine ⟨hg.st, hg.fi, fun a b k hk => ?_⟩
  simp only [chSet_apply] at hk
  split at hk
  · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
    exact hg.ch _ _ k (by rw [h]; exact List.mem_cons_of_mem _ hk)
  · exact hg.ch a b k hk

theorem Good.rot {g : Sys Dev N} (hg : Good ev g) (x : N) (d : Dev) : Good ev (rotSys g x d) := by
  refine ⟨fun z => ?_, fun z => ?_, fun a b m hm => ?_⟩
  · simp only [rotSys]; split
    · subst_vars; exact hg.st _
    · exact hg.st z
  · simp only [rotSys]; split
    · intro y b h; cases h
    · exact (hg.fi z).setSess (fun b h => by cases h)
  · simp only [rotSys] at hm; split at hm
    · simp at hm
    · exact hg.ch a b m hm

theorem Good.down {g : Sys Dev N} (hg : Good ev g) (x y : N) : Good ev (downSys g x y) := by
  refine ⟨fun z => ?_, fun z => ?_, fun a b m hm => ?_⟩
  · simp only [downSys]; split
    · exact hg.st _
    · split
      · exact hg.st _
      · exact hg.st z
  · simp only [downSys]; split
    · exact (hg.fi _).setSess (fun b h => by cases h)
    · split
      · exact (hg.fi _).setSess (fun b h => by cases h)
      · exact hg.fi z
  · simp only [downSys] at hm; split at hm
    · simp at hm
    · exact hg.ch a b m hm

theorem Good.up {g : Sys Dev N} (hg : Good ev g) (x y : N) : Good ev (upSys g x y) := by
  refine ⟨fun z => ?_, fun z => ?_, fun a b m hm => ?_⟩
  · simp only [upSys]; split
    · exact hg.st _
    · split
      · exact hg.st _
      · exact hg.st z
  · simp only [upSys]; split
    · exact (hg.fi _).setSess (fun b h => by cases h)
    · split
      · exact (hg.fi _).setSess (fun b h => by cases h)
      · exact hg.fi z
  · simp only [upSys] at hm; split at hm
    · simp only [List.mem_singleton] at hm; subst hm; trivial
    · split at hm
      · simp only [List.mem_singleton] at hm; subst hm; trivial
      · exact hg.ch a b m hm

theorem Good.setNode {g : Sys Dev N} (hg : Good ev g) {x : N} {n : Node Dev N}
    (hst : Reach ev n.st) (hn : FiOk ev n) : Good ev (setNode g x n) := by
  refine ⟨fun z => ?_, fun z => ?_, hg.ch⟩
  · rw [setNode_node]; split
    · exact hst
    · exact hg.st z
  · rw [setNode_node]; split
    · exact hn
    · exact hg.fi z

theorem Good.deliver {g : Sys Dev N} (hg : Good ev g) {x y : N} {m : Msg Dev}
    {rest : List (Msg Dev)} (h : g.ch x y = m :: rest) {r : Res Dev N} (hst : Reach ev r.n.st)
    (hr : RO ev r) (d : Dev) : Good ev (deliverSys g x y rest r d) := by
  have h2 := (hg.pop h).put (x := y) (y := x) hst hr.1 hr.2
  unfold deliverSys; dsimp only
  split
  · exact h2.rot y d
  · exact h2

theorem LStep.good {g g' : Sys Dev N} {l : Lbl Dev Rec N} (hg : Good ev g) (hs : LStep ev l g g') :
    Good ev g' := by
  cases hs with
  | @commit _ x r p hV hev =>
    exact hg.setNode (Reach.commit (hg.st x) hev) (FiOk.fwd (n := { g.node x with
      st := SyncModel.commit ev (g.node x).st (g.node x).id r p, ctr := (g.node x).ctr + 1 }) (hg.fi x))
  | @prune _ x t ht => exact hg.setNode (Reach.prune (hg.st x) ht) (hg.fi x)
  | @durable _ x => exact hg.setNode (hg.st x) (hg.fi x)
  | @up _ x y => exact hg.up x y
  | @down _ x y => exact hg.down x y
  | @rotate _ x d => exact hg.rot x d
  | @tick _ x y =>
    exact hg.put (by rw [tick_st]; exact hg.st x) (tick_spec (hg.st x) (hg.fi x) y).1
      (tick_spec (hg.st x) (hg.fi x) y).2
  | @serve _ x y w rest =>
    refine hg.put (hg.st x) ((hg.fi x).setSess' rfl) ?_
    intro m hm; simp only [serveRes, List.mem_singleton] at hm; subst hm; split <;> trivial
  | @listDue _ x y =>
    have h := RO.sendListing (hg.st x) (hg.fi x) y
    exact hg.put (by rw [sendListing_st]; exact hg.st x) h.1 h.2
  | @ackDue _ x y =>
    refine hg.put (hg.st x) ((hg.fi x).setSess' rfl) ?_
    intro m hm; simp only [ackRes, List.mem_singleton] at hm; subst hm; trivial
  | @stall _ x y =>
    refine hg.put (hg.st x) ((hg.fi x).setSess (fun b h => by cases h)) ?_
    intro m hm; simp only [stallRes, List.mem_singleton] at hm; subst hm; trivial
  | @hold _ x y => exact hg.setNode (hg.st x) ((hg.fi x).setSess' rfl)
  | @unhold _ x y => exact hg.setNode (hg.st x) ((hg.fi x).setSess' rfl)
  | @deliver _ x y m rest sa d hxy hch hd =>
    have hm : MsgOk ev m := hg.ch x y m (by rw [hch]; exact List.mem_cons_self)
    have h := recv_spec (hg.st y) (hg.fi y) x hm sa
    have hst : Reach ev (recv ev (g.node y) x m sa).n.st := by
      rcases h.1 with h1 | h1
      · rw [h1]; exact hg.st y
      · exact h1.reach (hg.st y)
    exact hg.deliver hch hst h.2 d

theorem good_sys0 (i : N → Dev) : Good ev (sys0 i : Sys Dev N) :=
  ⟨fun _ => Reach.init, fun _ y b h => (by cases h), fun _ _ m hm => (by cases hm)⟩

theorem SReach2.good {g : Sys Dev N} (h : SReach2 ev g) : Good ev g := by
  induction h with
  | init i _ => exact good_sys0 i
  | step _ hs ih => obtain ⟨l, hs⟩ := hs; exact hs.good ih

/-- **Y1 (current code).** Every replica of every reachable state is a `Store` state. -/
theorem SReach2.reach {g : Sys Dev N} (h : SReach2 ev g) (x : N) : Reach ev (g.node x).st :=
  h.good.st x

theorem SReach2.vers_eq {g : Sys Dev N} (h : SReach2 ev g) (x : N) :
    (g.node x).st.vers = live ev (g.node x).st.V := (h.reach x).vers_eq

theorem SReach2.converge {g : Sys Dev N} (h : SReach2 ev g) {x y : N}
    (hV : (g.node x).st.V = (g.node y).st.V) : (g.node x).st.vers = (g.node y).st.vers :=
  SyncModel.converge (h.reach x) (h.reach y) hV

/-- **Y1 (current code), as a refinement**: one step changes each replica by
nothing or by exactly one `Store` transition. -/
theorem LStep.refines {g g' : Sys Dev N} {l : Lbl Dev Rec N} (hg : Good ev g) (hs : LStep ev l g g')
    (z : N) : StOk ev (g.node z).st (g'.node z).st := by
  have rotSt : ∀ (g : Sys Dev N) x d, ((rotSys g x d).node z).st = (g.node z).st := by
    intro g x d; simp only [rotSys]; split
    · subst_vars; rfl
    · rfl
  cases hs with
  | @commit _ x r p hV hev =>
    rw [setNode_node]; split
    · subst_vars; exact Or.inr (StoreStep.commit hev)
    · exact Or.inl rfl
  | @prune _ x t ht =>
    rw [setNode_node]; split
    · subst_vars; exact Or.inr (StoreStep.prune ht)
    · exact Or.inl rfl
  | @durable _ x => rw [setNode_node]; split <;> (subst_vars; exact Or.inl rfl)
  | @up _ x y =>
    left; simp only [upSys]; split
    · subst_vars; rfl
    · split <;> (subst_vars; rfl)
  | @down _ x y =>
    left; simp only [downSys]; split
    · subst_vars; rfl
    · split <;> (subst_vars; rfl)
  | @rotate _ x d => exact Or.inl (rotSt g x d)
  | @tick _ x y =>
    rw [put_node]; split
    · subst_vars; exact Or.inl (tick_st _ _)
    · exact Or.inl rfl
  | @serve _ x y w rest => rw [put_node]; split <;> (subst_vars; exact Or.inl rfl)
  | @listDue _ x y =>
    rw [put_node]; split
    · subst_vars; exact Or.inl (sendListing_st _ _)
    · exact Or.inl rfl
  | @ackDue _ x y => rw [put_node]; split <;> (subst_vars; exact Or.inl rfl)
  | @stall _ x y => rw [put_node]; split <;> (subst_vars; exact Or.inl rfl)
  | @hold _ x y => rw [setNode_node]; split <;> (subst_vars; exact Or.inl rfl)
  | @unhold _ x y => rw [setNode_node]; split <;> (subst_vars; exact Or.inl rfl)
  | @deliver _ x y m rest sa d hxy hch hd =>
    have hm : MsgOk ev m := hg.ch x y m (by rw [hch]; exact List.mem_cons_self)
    have h := (recv_spec (hg.st y) (hg.fi y) x hm sa).1
    unfold deliverSys; dsimp only
    split
    · rw [rotSt, put_node]; split
      · subst_vars; exact h
      · exact Or.inl rfl
    · rw [put_node]; split
      · subst_vars; exact h
      · exact Or.inl rfl

/-- **A7 in an honest system**: a listing with my vector names nothing I lack
(`lost_wants` is empty), so the union repair restores nothing — and drops
nothing (it never did: `repair_union` only adds). -/
theorem lost_empty {a b : State Dev} (ha : Reach ev a) (hb : Reach ev b) (hV : b.V = a.V) :
    lost a b = ∅ := by
  have := SyncModel.converge ha hb hV.symm
  ext d; simp only [lost, Set.mem_setOf_eq, Set.mem_empty_iff_false, iff_false]
  rintro ⟨h1, -, h3⟩; exact h3 (this ▸ h1)

end Y1

end Engine2
end SyncModel
