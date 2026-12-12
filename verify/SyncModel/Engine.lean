import SyncModel.Store

/-!
# A model of the sync engine (`sync/src/machine.rs`, record sync)

Devices (`N`) each hold a replica (`Store.lean`'s `State`), a device id, a
counter of own dots, a durable mark, and one session per peer. The network
is one FIFO list of messages per direction (`ch x y`: from `x` to `y`).
A connection drop (`down`, and every rotation) empties both directions and
resets both sessions at once: after `PeerDown` nothing of the old connection
arrives (docs/PROTOCOL.md §6.3).

Each `Step` constructor is one input of `Machine::handle` or a part of one:
a message delivery (`deliver`), the delta timer (`tick`, i.e. `send_due` for
one peer), serving one owed `full_want` (`serve`), a due listing after a
flush (`listDue`), a flush finishing (`durable`), a local commit (`commit`,
with `Changed`), dropping a tomb (`prune`), `PeerUp` (`up`), `PeerDown`
(`down`), a device-id rotation (`rotate`: `Duplicate`, or the hello check),
and a stall restart (`stall`). Splitting `send_due` off the handler that
triggers it (hello, ack, durable) allows more interleavings than the code
has, never fewer.

Messages carry what the code's messages determine, as model values: a delta
is `(for, the sender's state when it made it)` — the code sends the records
of `b.delta_for(for)` and `vs = b.V`, which is exactly what `Store.delta`
reads of `b`; a listing is the sender's state; `want`/`data` carry dot sets
(payloads are not modelled: a dot names one write, `Store.lean`). Pieces of
deltas and listings are not modelled here: `Assembler` at the end of this
file shows that over one connection the assembler only ever yields whole
transfers, so a delta is one message.

The checksum is modelled as the version set itself (`Option`: not offered
while own dots are not durable). That is the honest checksum: injective, and
blind to nothing; `Digest.lean`-style collisions are discussed in Y4 below.

Main results:
- `Step.refines` (Y1): every step changes every replica by at most one
  `Store` transition, with its side conditions (`Gap`, `NeedFull`) and a
  reachable sender state; hence `SReach.reach`: every replica of every
  reachable system state is `Reach`, and `Reach.vers_eq`, `converge`,
  `no_resurrection`, `concurrent_survives` hold in every engine execution.
-/

namespace SyncModel
namespace Engine

set_option linter.unusedSectionVars false

open Classical

/-- Wire messages (`wire::Msg`, record part). -/
inductive Msg (Dev : Type) where
  | hello (v : VC Dev) (dg : Option (Set (Dot Dev)))
  /-- `for` and the sender's state it was made from. -/
  | delta (f : VC Dev) (b : State Dev)
  | ack (v : VC Dev) (dg : Option (Set (Dot Dev)))
  | fullReq
  | listing (b : State Dev) (dg : Option (Set (Dot Dev)))
  | want (w : Set (Dot Dev))
  | data (w : Set (Dot Dev))
  | gone

/-- A listing being received (`FullIn`). -/
structure FullIn (Dev : Type) where
  b : State Dev
  dg : Option (Set (Dot Dev))
  asked : Nat
  answered : Nat
  fetched : Set (Dot Dev)

/-- What a device keeps about one peer (`Peer`, record part). -/
structure Sess (Dev : Type) where
  up : Bool := false
  hello : Bool := false
  /-- `opt_v`: the belief, the `for` of the next delta. -/
  opt : VC Dev := vzero
  /-- `dirty_at.is_some()`. -/
  dirty : Bool := false
  fullOut : Option (VC Dev) := none
  listingDue : Bool := false
  fullIn : Option (FullIn Dev) := none
  owe : List (Set (Dot Dev)) := []
  repairing : Bool := false
  diverged : Bool := false

structure Node (Dev N : Type) where
  st : State Dev
  /-- Current device id, own dots issued under it, own dots durable. -/
  id : Dev
  ctr : Nat
  dur : Nat
  flushAsked : Bool
  sess : N → Sess Dev

structure Sys (Dev N : Type) where
  node : N → Node Dev N
  ch : N → N → List (Msg Dev)

/-- Result of handling one input on one device: the new device state, the
messages to the peer, and whether it must rotate (and drop every session). -/
structure Res (Dev N : Type) where
  n : Node Dev N
  out : List (Msg Dev)
  rot : Bool

section Handlers
variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] (ev : Dot Dev → Event Dev Rec)

/-- `Replica::hello_vector`: the own entry only up to the durable mark. -/
noncomputable def adv (n : Node Dev N) : VC Dev :=
  Function.update n.st.V n.id (min (n.st.V n.id) n.dur)

/-- `exposed_digest`: offered only when every own dot is durable. -/
noncomputable def dgOf (n : Node Dev N) : Option (Set (Dot Dev)) :=
  if n.dur = n.ctr then some n.st.vers else none

noncomputable def helloOf (n : Node Dev N) : Msg Dev := .hello (adv n) (dgOf n)
noncomputable def ackOf (n : Node Dev N) : Msg Dev := .ack (adv n) (dgOf n)

def setSess (n : Node Dev N) (y : N) (s : Sess Dev) : Node Dev N :=
  { n with sess := Function.update n.sess y s }

/-- `send_listing`. -/
noncomputable def sendListing (n : Node Dev N) (y : N) : Res Dev N :=
  if n.dur = n.ctr then
    ⟨setSess n y { n.sess y with fullOut := some n.st.V, opt := n.st.V, dirty := false, listingDue := false }, [.listing n.st (dgOf n)], false⟩
  else ⟨{ setSess n y { n.sess y with listingDue := true } with flushAsked := true }, [], false⟩

/-- Forwarding: every ready peer gets a delta after the jitter. -/
def forward (n : Node Dev N) : Node Dev N :=
  { n with sess := fun z => if (n.sess z).up ∧ (n.sess z).hello then { n.sess z with dirty := true }
      else n.sess z }

/-- `after_apply`: raise the belief by `vs`; rotate if the replica saw more of
my id than I issued; otherwise ack and forward. -/
noncomputable def afterApply (n : Node Dev N) (x : N) (vs : VC Dev) : Res Dev N :=
  let n1 := setSess n x { n.sess x with opt := vjoin (n.sess x).opt vs }
  if n1.ctr < n1.st.V n1.id then ⟨n1, [], true⟩ else ⟨forward n1, [ackOf n1], false⟩

/-- `compare`: equal vectors must have equal checksums; else ask for a listing. -/
noncomputable def compare (n : Node Dev N) (x : N) (v : VC Dev) (dg : Option (Set (Dot Dev))) :
    Res Dev N :=
  match dg with
  | some D =>
    if n.dur = n.ctr ∧ v = n.st.V ∧ D ≠ n.st.vers ∧ (n.sess x).diverged = false ∧
        (n.sess x).repairing = false ∧ (n.sess x).fullIn = none then
      ⟨setSess n x { n.sess x with repairing := true }, [.fullReq], false⟩
    else ⟨n, [], false⟩
  | none => ⟨n, [], false⟩

/-- The digest check at the end of a full reconcile (`finish_full`, after
`after_apply`). -/
noncomputable def endCheck (r : Res Dev N) (x : N) (fi : FullIn Dev) : Res Dev N :=
  match fi.dg with
  | some D =>
    if r.n.dur = r.n.ctr ∧ r.n.st.V = fi.b.V ∧ D ≠ r.n.st.vers then
      if r.n.st.vers = fi.b.vers then
        ⟨setSess r.n x { r.n.sess x with diverged := true }, r.out, false⟩
      else ⟨(sendListing r.n x).n, r.out ++ (sendListing r.n x).out, false⟩
    else r
  | none => r

/-- The versions `apply_full` still needs: named by the listing, not held,
not seen (seen-but-absent ones are dead here). -/
def needed (a b : State Dev) : Set (Dot Dev) := {d | d ∈ b.vers ∧ d ∉ a.vers ∧ ¬ cov a.V d}

/-- `finish_full`: apply the listing with what was fetched, or `Missing`. -/
noncomputable def finish (n : Node Dev N) (x : N) (fi : FullIn Dev) : Res Dev N :=
  let n0 := setSess n x { n.sess x with fullIn := none }
  if needed n0.st fi.b ⊆ fi.fetched then
    let r := afterApply { n0 with st := full ev n0.st fi.b } x fi.b.V
    if r.rot then r else endCheck r x fi
  else ⟨n0, [.fullReq], false⟩

/-- `full_wants`. -/
def wants (a b : State Dev) : Set (Dot Dev) := {d | d ∈ b.vers ∧ ¬ cov a.V d}

/-- Device `n` handles message `m` from peer `x`. `rh`: whether a re-hello is
let through (`rehello` sends at most one per 2 s). -/
noncomputable def recv (n : Node Dev N) (x : N) (m : Msg Dev) (rh : Bool) : Res Dev N :=
  match m with
  | .hello v dg =>
    let n1 := setSess n x
      { n.sess x with hello := true, opt := v, fullOut := none, listingDue := false,
                      repairing := false, dirty := true }
    if n.ctr < v n.id then ⟨n1, [], true⟩ else compare n1 x v dg
  | .delta f b =>
    if (n.sess x).hello = false then ⟨n, [], false⟩
    else if vle f n.st.V then afterApply { n with st := delta ev n.st b f } x b.V
    else ⟨n, if rh then [helloOf n] else [], false⟩
  | .ack v dg =>
    let s := n.sess x
    let fo := if ∃ L, s.fullOut = some L ∧ vle L v then none else s.fullOut
    compare (setSess n x { s with opt := vjoin s.opt v, fullOut := fo }) x v dg
  | .fullReq => sendListing n x
  | .listing b dg =>
    if (n.sess x).hello = false then ⟨n, [], false⟩
    else if wants n.st b = ∅ then
      finish ev (setSess n x { n.sess x with repairing := false }) x ⟨b, dg, 0, 0, ∅⟩
    else ⟨setSess n x { n.sess x with repairing := false, fullIn := some ⟨b, dg, 1, 0, ∅⟩ },
      [.want (wants n.st b)], false⟩
  | .want w => ⟨setSess n x { n.sess x with owe := (n.sess x).owe ++ [w] }, [], false⟩
  | .data w =>
    match (n.sess x).fullIn with
    | none => ⟨n, [], false⟩
    | some fi =>
      let fi' : FullIn Dev := { fi with fetched := fi.fetched ∪ w, answered := fi.answered + 1 }
      if fi'.asked < fi'.answered then
        ⟨setSess n x { n.sess x with fullIn := none, repairing := false },
          if rh then [helloOf n] else [], false⟩
      else if fi'.asked ≤ fi'.answered then finish ev n x fi'
      else ⟨setSess n x { n.sess x with fullIn := some fi' }, [], false⟩
  | .gone => ⟨setSess n x { n.sess x with fullIn := none }, [.fullReq], false⟩

end Handlers

section System
variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] (ev : Dot Dev → Event Dev Rec)

def chSet (c : N → N → List (Msg Dev)) (x y : N) (l : List (Msg Dev)) : N → N → List (Msg Dev) :=
  Function.update c x (Function.update (c x) y l)

def setNode (g : Sys Dev N) (x : N) (n : Node Dev N) : Sys Dev N :=
  ⟨Function.update g.node x n, g.ch⟩

/-- Device `x` takes state `n` and sends `ms` to `y`. -/
def put (g : Sys Dev N) (x y : N) (n : Node Dev N) (ms : List (Msg Dev)) : Sys Dev N :=
  ⟨Function.update g.node x n, chSet g.ch x y (g.ch x y ++ ms)⟩

/-- A fresh session, as after `PeerDown` (`Peer::new` happens at `PeerUp`). -/
def sess0 : Sess Dev := {}

/-- `check_device` after a rotation: every session of `x` dropped on both
ends, everything in flight to or from `x` lost (`Reconnect`). -/
def rotSys (g : Sys Dev N) (x : N) (d : Dev) : Sys Dev N where
  node z := if z = x then { g.node x with id := d, ctr := 0, dur := 0, sess := fun _ => sess0 }
    else setSess (g.node z) x sess0
  ch a b := if a = x ∨ b = x then [] else g.ch a b

/-- The connection `x`–`y` is lost: both sessions reset, both directions emptied. -/
def downSys (g : Sys Dev N) (x y : N) : Sys Dev N where
  node z := if z = x then setSess (g.node x) y sess0
    else if z = y then setSess (g.node y) x sess0 else g.node z
  ch a b := if (a = x ∧ b = y) ∨ (a = y ∧ b = x) then [] else g.ch a b

/-- `ask_flush` when own dots are not durable (`peer_up`). -/
def askFlush (n : Node Dev N) : Node Dev N :=
  if n.dur = n.ctr then n else { n with flushAsked := true }

/-- `PeerUp` on both ends: fresh sessions, each side sends `hello`. -/
noncomputable def upSys (g : Sys Dev N) (x y : N) : Sys Dev N where
  node z := if z = x then askFlush (setSess (g.node x) y { up := true })
    else if z = y then askFlush (setSess (g.node y) x { up := true }) else g.node z
  ch a b := if a = x ∧ b = y then [helloOf (g.node x)]
    else if a = y ∧ b = x then [helloOf (g.node y)] else g.ch a b

/-- `send_delta` when the timer is due. -/
noncomputable def tickRes (n : Node Dev N) (y : N) : Res Dev N :=
  if n.dur ≠ n.ctr then ⟨{ n with flushAsked := true }, [], false⟩
  else if ¬ vle n.st.H (n.sess y).opt then sendListing n y
  else if vle n.st.V (n.sess y).opt then ⟨setSess n y { n.sess y with dirty := false }, [], false⟩
  else ⟨setSess n y { n.sess y with opt := vjoin (n.sess y).opt n.st.V, dirty := false },
    [.delta (n.sess y).opt n.st], false⟩

/-- `serve_fetches` for the first owed `full_want`. -/
noncomputable def serveRes (n : Node Dev N) (y : N) (w : Set (Dot Dev))
    (rest : List (Set (Dot Dev))) : Res Dev N :=
  if n.dur = n.ctr then
    ⟨setSess n y { n.sess y with owe := rest }, [if w ⊆ n.st.vers then .data w else .gone], false⟩
  else ⟨{ n with flushAsked := true }, [], false⟩

/-- A stalled exchange is dropped and restarted with `hello`. -/
noncomputable def stallRes (n : Node Dev N) (y : N) : Res Dev N :=
  ⟨setSess n y { n.sess y with fullIn := none, repairing := false }, [helloOf n], false⟩

/-- `Replica::commit` of one op, then `Changed`. -/
noncomputable def commitNode (n : Node Dev N) (r : Rec) (p : Bool) : Node Dev N :=
  forward { n with st := commit ev n.st n.id r p, ctr := n.ctr + 1 }

/-- Deliver the head of `x → y` (the rest is `rest`) to `y`, whose handler
gave `r`; rotate `y` to `d` if it must. -/
def deliverSys (g : Sys Dev N) (x y : N) (rest : List (Msg Dev)) (r : Res Dev N) (d : Dev) :
    Sys Dev N :=
  let g2 := put ⟨g.node, chSet g.ch x y rest⟩ y x r.n r.out
  if r.rot then rotSys g2 y d else g2

inductive Step : Sys Dev N → Sys Dev N → Prop
  | commit {g : Sys Dev N} {x : N} {r : Rec} {p : Bool} :
      (g.node x).st.V (g.node x).id = (g.node x).ctr →
      ev ⟨(g.node x).id, (g.node x).st.V (g.node x).id⟩ = ⟨r, p, (g.node x).st.V⟩ →
      Step g (setNode g x (commitNode ev (g.node x) r p))
  | prune {g : Sys Dev N} {x : N} {t : Dot Dev} : t ∈ (g.node x).st.tombs →
      Step g (setNode g x { g.node x with st := prune (g.node x).st t })
  | durable {g : Sys Dev N} {x : N} :
      Step g (setNode g x { g.node x with dur := (g.node x).ctr, flushAsked := false })
  | up {g : Sys Dev N} {x y : N} : x ≠ y → ((g.node x).sess y).up = false →
      ((g.node y).sess x).up = false → Step g (upSys g x y)
  | down {g : Sys Dev N} {x y : N} : Step g (downSys g x y)
  | rotate {g : Sys Dev N} {x : N} {d : Dev} : (g.node x).st.V d = 0 → Step g (rotSys g x d)
  | tick {g : Sys Dev N} {x y : N} : ((g.node x).sess y).up = true →
      ((g.node x).sess y).hello = true → ((g.node x).sess y).dirty = true →
      ((g.node x).sess y).fullOut = none →
      Step g (put g x y (tickRes (g.node x) y).n (tickRes (g.node x) y).out)
  | serve {g : Sys Dev N} {x y : N} {w : Set (Dot Dev)} {rest : List (Set (Dot Dev))} :
      ((g.node x).sess y).owe = w :: rest →
      Step g (put g x y (serveRes (g.node x) y w rest).n (serveRes (g.node x) y w rest).out)
  | listDue {g : Sys Dev N} {x y : N} : ((g.node x).sess y).listingDue = true →
      (g.node x).dur = (g.node x).ctr →
      Step g (put g x y (sendListing (g.node x) y).n (sendListing (g.node x) y).out)
  | stall {g : Sys Dev N} {x y : N} : ((g.node x).sess y).up = true →
      Step g (put g x y (stallRes (g.node x) y).n (stallRes (g.node x) y).out)
  | deliver {g : Sys Dev N} {x y : N} {m : Msg Dev} {rest : List (Msg Dev)} {rh : Bool} {d : Dev} :
      x ≠ y → g.ch x y = m :: rest → (recv ev (g.node y) x m rh).n.st.V d = 0 →
      Step g (deliverSys g x y rest (recv ev (g.node y) x m rh) d)

/-- Every device starts empty under its own id, nothing connected. -/
def sys0 (i : N → Dev) : Sys Dev N :=
  ⟨fun x => ⟨SyncModel.init, i x, 0, 0, false, fun _ => sess0⟩, fun _ _ => []⟩

/-- Every system state any execution reaches. -/
inductive SReach : Sys Dev N → Prop
  | init (i : N → Dev) : SReach (sys0 i)
  | step {g g' : Sys Dev N} : SReach g → Step ev g g' → SReach g'

end System

/-! ## Y1: the engine never leaves the store model -/

section Y1
variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] {ev : Dot Dev → Event Dev Rec}

variable (ev) in
/-- One transition of `Store.lean`, with its side conditions. -/
inductive StoreStep : State Dev → State Dev → Prop
  | commit {s : State Dev} {i : Dev} {r : Rec} {p : Bool} :
      ev ⟨i, s.V i⟩ = ⟨r, p, s.V⟩ → StoreStep s (commit ev s i r p)
  | prune {s : State Dev} {t : Dot Dev} : t ∈ s.tombs → StoreStep s (prune s t)
  | delta {a b : State Dev} {f : VC Dev} : Reach ev b → vle f a.V → vle b.H f →
      StoreStep a (delta ev a b f)
  | full {a b : State Dev} : Reach ev b → StoreStep a (full ev a b)

theorem StoreStep.reach {s s' : State Dev} (hs : Reach ev s) (h : StoreStep ev s s') :
    Reach ev s' := by
  cases h with
  | commit hev => exact Reach.commit hs hev
  | prune ht => exact Reach.prune hs ht
  | delta hb hf hH => exact Reach.delta hs hb hf hH
  | full hb => exact Reach.full hs hb

variable (ev) in
/-- What a message must satisfy: a delta comes from a reachable sender state
that passed `NeedFull` (`b.H ≤ for`); a listing is a reachable state. -/
def MsgOk : Msg Dev → Prop
  | .delta f b => Reach ev b ∧ vle b.H f
  | .listing b _ => Reach ev b
  | _ => True

variable (ev) in
def FiOk (n : Node Dev N) : Prop := ∀ y fi, (n.sess y).fullIn = some fi → Reach ev fi.b

variable (ev) in
/-- The invariant of Y1: every replica, every listing being received and every
message in flight is reachable / passed its check. -/
structure Good (g : Sys Dev N) : Prop where
  st : ∀ x, Reach ev (g.node x).st
  fi : ∀ x, FiOk ev (g.node x)
  ch : ∀ x y, ∀ m ∈ g.ch x y, MsgOk ev m

variable (ev) in
/-- A handler's result keeps listings reachable and sends good messages. -/
def RO (r : Res Dev N) : Prop := FiOk ev r.n ∧ ∀ m ∈ r.out, MsgOk ev m

theorem FiOk.setSess {n : Node Dev N} (hn : FiOk ev n) {y : N} {s : Sess Dev}
    (hs : ∀ fi, s.fullIn = some fi → Reach ev fi.b) : FiOk ev (setSess n y s) := by
  intro z fi h
  by_cases hz : z = y
  · subst hz; simp only [SyncModel.Engine.setSess, Function.update_self] at h; exact hs fi h
  · simp only [SyncModel.Engine.setSess, Function.update_of_ne hz] at h; exact hn z fi h

theorem FiOk.setSess' {n : Node Dev N} (hn : FiOk ev n) {y : N} {s : Sess Dev}
    (hs : s.fullIn = (n.sess y).fullIn) : FiOk ev (SyncModel.Engine.setSess n y s) :=
  hn.setSess (fun fi h => hn y fi (hs ▸ h))

theorem FiOk.forward {n : Node Dev N} (hn : FiOk ev n) : FiOk ev (forward n) := by
  intro z fi h
  simp only [SyncModel.Engine.forward] at h
  split at h
  · exact hn z fi h
  · exact hn z fi h

theorem sendListing_st (n : Node Dev N) (y : N) : (sendListing n y).n.st = n.st := by
  unfold sendListing; split <;> rfl

theorem RO.sendListing {n : Node Dev N} (hst : Reach ev n.st) (hn : FiOk ev n) (y : N) :
    RO ev (sendListing n y) := by
  unfold SyncModel.Engine.sendListing
  split
  · refine ⟨hn.setSess (fun fi h => hn y fi h), ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact hst
  · exact ⟨fun z fi h => (hn.setSess (y := y) (s := { n.sess y with listingDue := true })
      (fun fi h => hn y fi h)) z fi h, by simp⟩

theorem afterApply_st (n : Node Dev N) (x : N) (vs : VC Dev) :
    (afterApply n x vs).n.st = n.st := by
  unfold afterApply; dsimp only; split <;> rfl

theorem RO.afterApply {n : Node Dev N} (hn : FiOk ev n) (x : N) (vs : VC Dev) :
    RO ev (afterApply n x vs) := by
  unfold SyncModel.Engine.afterApply; dsimp only
  have h1 := hn.setSess (y := x) (s := { n.sess x with opt := vjoin (n.sess x).opt vs })
    (fun fi h => hn x fi h)
  split
  · exact ⟨h1, by simp⟩
  · refine ⟨h1.forward, ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial

theorem compare_st (n : Node Dev N) (x : N) (v : VC Dev) (dg : Option (Set (Dot Dev))) :
    (compare n x v dg).n.st = n.st := by
  unfold compare; split
  · split <;> rfl
  · rfl

theorem RO.compare {n : Node Dev N} (hn : FiOk ev n) (x : N) (v : VC Dev)
    (dg : Option (Set (Dot Dev))) : RO ev (compare n x v dg) := by
  unfold SyncModel.Engine.compare
  split
  · split
    · refine ⟨hn.setSess (fun fi h => hn x fi h), ?_⟩
      intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial
    · exact ⟨hn, by simp⟩
  · exact ⟨hn, by simp⟩

theorem endCheck_st (r : Res Dev N) (x : N) (fi : FullIn Dev) :
    (endCheck r x fi).n.st = r.n.st := by
  unfold endCheck; split
  · split
    · split
      · rfl
      · exact sendListing_st _ _
    · rfl
  · rfl

theorem RO.endCheck {r : Res Dev N} (hst : Reach ev r.n.st) (hr : RO ev r) (x : N)
    (fi : FullIn Dev) : RO ev (endCheck r x fi) := by
  unfold SyncModel.Engine.endCheck
  split
  · split
    · split
      · exact ⟨hr.1.setSess (fun fi h => hr.1 x fi h), hr.2⟩
      · have hl := RO.sendListing hst hr.1 x
        refine ⟨hl.1, ?_⟩
        intro m hm
        rcases List.mem_append.1 hm with hm | hm
        · exact hr.2 m hm
        · exact hl.2 m hm
    · exact hr
  · exact hr

/-- What a handler may do to the replica: nothing, or one `Store` step. -/
def StOk (ev : Dot Dev → Event Dev Rec) (s s' : State Dev) : Prop := s' = s ∨ StoreStep ev s s'

theorem finish_spec {n : Node Dev N} (hst : Reach ev n.st) (hn : FiOk ev n) (x : N)
    {fi : FullIn Dev} (hfi : Reach ev fi.b) :
    StOk ev n.st (finish ev n x fi).n.st ∧ RO ev (finish ev n x fi) := by
  unfold finish; dsimp only
  have h0 : FiOk ev (setSess n x { n.sess x with fullIn := none }) :=
    hn.setSess (fun fi h => by cases h)
  split
  · have hs : StoreStep ev n.st (full ev n.st fi.b) := StoreStep.full hfi
    have hr := RO.afterApply (n := { setSess n x { n.sess x with fullIn := none } with
      st := full ev (setSess n x { n.sess x with fullIn := none }).st fi.b }) h0 x fi.b.V
    have hst' := afterApply_st ({ setSess n x { n.sess x with fullIn := none } with
      st := full ev (setSess n x { n.sess x with fullIn := none }).st fi.b }) x fi.b.V
    split
    · exact ⟨Or.inr (by rw [hst']; exact hs), hr⟩
    · refine ⟨Or.inr (by rw [endCheck_st, hst']; exact hs), ?_⟩
      exact RO.endCheck (by rw [hst']; exact hs.reach hst) hr x fi
  · refine ⟨Or.inl rfl, h0, ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial

theorem recv_spec {n : Node Dev N} (hst : Reach ev n.st) (hn : FiOk ev n) (x : N) {m : Msg Dev}
    (hm : MsgOk ev m) (rh : Bool) :
    StOk ev n.st (recv ev n x m rh).n.st ∧ RO ev (recv ev n x m rh) := by
  have hhello : ∀ k : Node Dev N, ∀ m ∈ (if rh then [helloOf k] else []), MsgOk ev m := by
    intro k m hm; cases rh
    · simp at hm
    · simp only [ite_true, List.mem_singleton] at hm; subst hm; trivial
  cases m with
  | hello v dg =>
    simp only [recv]
    have h1 := hn.setSess (y := x) (s := { n.sess x with
      hello := true, opt := v, fullOut := none, listingDue := false, repairing := false, dirty := true })
      (fun fi h => hn x fi h)
    split
    · exact ⟨Or.inl rfl, h1, by simp⟩
    · exact ⟨Or.inl (compare_st _ _ _ _), RO.compare h1 x v dg⟩
  | delta f b =>
    simp only [recv]
    split
    · exact ⟨Or.inl rfl, hn, by simp⟩
    · split
      · rename_i hf
        refine ⟨Or.inr ?_, RO.afterApply (n := { n with st := delta ev n.st b f }) hn x b.V⟩
        rw [afterApply_st]; exact StoreStep.delta hm.1 hf hm.2
      · exact ⟨Or.inl rfl, hn, hhello n⟩
  | ack v dg =>
    simp only [recv]
    exact ⟨Or.inl (compare_st _ _ _ _), RO.compare (hn.setSess' (by rfl)) x v dg⟩
  | fullReq =>
    simp only [recv]
    exact ⟨Or.inl (sendListing_st _ _), RO.sendListing hst hn x⟩
  | listing b dg =>
    simp only [recv]
    split
    · exact ⟨Or.inl rfl, hn, by simp⟩
    · split
      · exact finish_spec (n := setSess n x { n.sess x with repairing := false }) hst (hn.setSess' (by rfl)) x (fi := ⟨b, dg, 0, 0, ∅⟩) hm
      · refine ⟨Or.inl rfl, hn.setSess ?_, ?_⟩
        · intro fi h; cases h; exact hm
        · intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial
  | want w =>
    simp only [recv]
    exact ⟨Or.inl rfl, hn.setSess' (by rfl), by simp⟩
  | data w =>
    simp only [recv]
    split
    · exact ⟨Or.inl rfl, hn, by simp⟩
    · rename_i fi hfi
      have hb : Reach ev fi.b := hn x fi hfi
      split
      · exact ⟨Or.inl rfl, hn.setSess (fun fi h => by cases h), hhello n⟩
      · split
        · exact finish_spec hst hn x (fi := { fi with fetched := fi.fetched ∪ w, answered := fi.answered + 1 }) hb
        · exact ⟨Or.inl rfl, hn.setSess (fun fi' h => by cases h; exact hb), by simp⟩
  | gone =>
    simp only [recv]
    refine ⟨Or.inl rfl, hn.setSess (fun fi h => by cases h), ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; trivial

theorem tick_spec {n : Node Dev N} (hst : Reach ev n.st) (hn : FiOk ev n) (y : N) :
    (tickRes n y).n.st = n.st ∧ RO ev (tickRes n y) := by
  unfold tickRes
  split
  · exact ⟨rfl, hn, by simp⟩
  · split
    · exact ⟨sendListing_st _ _, RO.sendListing hst hn y⟩
    · rename_i hH
      push Not at hH
      split
      · exact ⟨rfl, hn.setSess' (by rfl), by simp⟩
      · refine ⟨rfl, hn.setSess' (by rfl), ?_⟩
        intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact ⟨hst, hH⟩

theorem serve_spec {n : Node Dev N} (hn : FiOk ev n) (y : N) (w : Set (Dot Dev))
    (rest : List (Set (Dot Dev))) : (serveRes n y w rest).n.st = n.st ∧ RO ev (serveRes n y w rest) := by
  unfold serveRes
  split
  · refine ⟨rfl, hn.setSess' (by rfl), ?_⟩
    intro m hm; simp only [List.mem_singleton] at hm; subst hm; split <;> trivial
  · exact ⟨rfl, hn, by simp⟩

theorem stall_spec {n : Node Dev N} (hn : FiOk ev n) (y : N) :
    (stallRes n y).n.st = n.st ∧ RO ev (stallRes n y) := by
  refine ⟨rfl, hn.setSess (fun fi h => by cases h), ?_⟩
  intro m hm; simp only [stallRes, List.mem_singleton] at hm; subst hm; trivial

theorem chSet_apply (c : N → N → List (Msg Dev)) (x y : N) (l : List (Msg Dev)) (a b : N) :
    chSet c x y l a b = if a = x ∧ b = y then l else c a b := by
  unfold chSet
  by_cases ha : a = x
  · subst ha; by_cases hb : b = y
    · subst hb; simp
    · simp [hb]
  · simp [ha]

theorem Good.put {g : Sys Dev N} (hg : Good ev g) {x y : N} {n : Node Dev N} {ms : List (Msg Dev)}
    (hst : Reach ev n.st) (hn : FiOk ev n) (hms : ∀ m ∈ ms, MsgOk ev m) :
    Good ev (put g x y n ms) := by
  refine ⟨fun z => ?_, fun z => ?_, fun a b m hm => ?_⟩
  · by_cases hz : z = x
    · subst hz; simp [SyncModel.Engine.put, hst]
    · simp only [SyncModel.Engine.put, Function.update_of_ne hz]; exact hg.st z
  · by_cases hz : z = x
    · subst hz; simp only [SyncModel.Engine.put, Function.update_self]; exact hn
    · simp only [SyncModel.Engine.put, Function.update_of_ne hz]; exact hg.fi z
  · simp only [SyncModel.Engine.put, chSet_apply] at hm
    split at hm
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
    · intro y fi h; cases h
    · exact (hg.fi z).setSess (fun fi h => by cases h)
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
    · exact (hg.fi _).setSess (fun fi h => by cases h)
    · split
      · exact (hg.fi _).setSess (fun fi h => by cases h)
      · exact hg.fi z
  · simp only [downSys] at hm; split at hm
    · simp at hm
    · exact hg.ch a b m hm

theorem askFlush_st (n : Node Dev N) : (askFlush n).st = n.st := by
  unfold askFlush; split <;> rfl

theorem FiOk.askFlush {n : Node Dev N} (hn : FiOk ev n) : FiOk ev (askFlush n) := by
  unfold SyncModel.Engine.askFlush; split
  · exact hn
  · exact hn

theorem Good.up {g : Sys Dev N} (hg : Good ev g) (x y : N) : Good ev (upSys g x y) := by
  refine ⟨fun z => ?_, fun z => ?_, fun a b m hm => ?_⟩
  · simp only [upSys]; split
    · rw [askFlush_st]; exact hg.st _
    · split
      · rw [askFlush_st]; exact hg.st _
      · exact hg.st z
  · simp only [upSys]; split
    · exact ((hg.fi _).setSess (fun fi h => by cases h)).askFlush
    · split
      · exact ((hg.fi _).setSess (fun fi h => by cases h)).askFlush
      · exact hg.fi z
  · simp only [upSys] at hm; split at hm
    · simp only [List.mem_singleton] at hm; subst hm; trivial
    · split at hm
      · simp only [List.mem_singleton] at hm; subst hm; trivial
      · exact hg.ch a b m hm

/-- A handler result applied to the system. -/
theorem Good.deliver {g : Sys Dev N} (hg : Good ev g) {x y : N} {m : Msg Dev}
    {rest : List (Msg Dev)} (h : g.ch x y = m :: rest) {r : Res Dev N} (hst : Reach ev r.n.st)
    (hr : RO ev r) (d : Dev) : Good ev (deliverSys g x y rest r d) := by
  have h2 := (hg.pop h).put (x := y) (y := x) hst hr.1 hr.2
  unfold deliverSys; dsimp only
  split
  · exact h2.rot y d
  · exact h2

theorem Good.setNode {g : Sys Dev N} (hg : Good ev g) {x : N} {n : Node Dev N}
    (hst : Reach ev n.st) (hn : FiOk ev n) : Good ev (setNode g x n) := by
  refine ⟨fun z => ?_, fun z => ?_, hg.ch⟩
  · by_cases hz : z = x
    · subst hz; simp [SyncModel.Engine.setNode, hst]
    · simp only [SyncModel.Engine.setNode, Function.update_of_ne hz]; exact hg.st z
  · by_cases hz : z = x
    · subst hz; simp only [SyncModel.Engine.setNode, Function.update_self]; exact hn
    · simp only [SyncModel.Engine.setNode, Function.update_of_ne hz]; exact hg.fi z

/-- **Y1, as an invariant**: in every reachable system state, every replica
is `Reach`, every listing being received is a reachable sender state, every
delta in flight was made from a reachable sender state that passed
`NeedFull` for its `for`. -/
theorem Step.good {g g' : Sys Dev N} (hg : Good ev g) (hs : Step ev g g') : Good ev g' := by
  cases hs with
  | @commit x r p hV hev =>
    exact hg.setNode (Reach.commit (hg.st x) hev) (FiOk.forward (n := { g.node x with
      st := SyncModel.commit ev (g.node x).st (g.node x).id r p, ctr := (g.node x).ctr + 1 }) (hg.fi x))
  | @prune x t ht => exact hg.setNode (Reach.prune (hg.st x) ht) (hg.fi x)
  | @durable x => exact hg.setNode (hg.st x) (hg.fi x)
  | @up x y => exact hg.up x y
  | @down x y => exact hg.down x y
  | @rotate x d => exact hg.rot x d
  | @tick x y =>
    have h := tick_spec (hg.st x) (hg.fi x) y
    exact hg.put (by rw [h.1]; exact hg.st x) h.2.1 h.2.2
  | @serve x y w rest =>
    have h := serve_spec (hg.fi x) y w rest
    exact hg.put (by rw [h.1]; exact hg.st x) h.2.1 h.2.2
  | @listDue x y =>
    have h := RO.sendListing (hg.st x) (hg.fi x) y
    exact hg.put (by rw [sendListing_st]; exact hg.st x) h.1 h.2
  | @stall x y =>
    have h := stall_spec (hg.fi x) y
    exact hg.put (by rw [h.1]; exact hg.st x) h.2.1 h.2.2
  | @deliver x y m rest rh d hxy hch hd =>
    have hm : MsgOk ev m := hg.ch x y m (by rw [hch]; exact List.mem_cons_self)
    have h := recv_spec (hg.st y) (hg.fi y) x hm rh
    have hst : Reach ev (recv ev (g.node y) x m rh).n.st := by
      rcases h.1 with h1 | h1
      · rw [h1]; exact hg.st y
      · exact h1.reach (hg.st y)
    exact hg.deliver hch hst h.2 d

theorem good_sys0 (i : N → Dev) : Good ev (sys0 i : Sys Dev N) :=
  ⟨fun _ => Reach.init, fun _ y fi h => (by cases h), fun _ _ m hm => (by cases hm)⟩

theorem SReach.good {g : Sys Dev N} (h : SReach ev g) : Good ev g := by
  induction h with
  | init i => exact good_sys0 i
  | step _ hs ih => exact Step.good ih hs

/-- **Y1.** Every replica of every reachable engine state is a `Store` state. -/
theorem SReach.reach {g : Sys Dev N} (h : SReach ev g) (x : N) : Reach ev (g.node x).st :=
  h.good.st x

/-- **Y1, as a refinement**: one engine step changes each replica by nothing or
by exactly one `Store` transition (commit, prune, a delta that passed `Gap`
and `NeedFull` against a reachable sender state, a full reconcile with a
reachable sender state). -/
theorem Step.refines {g g' : Sys Dev N} (hg : Good ev g) (hs : Step ev g g') (z : N) :
    StOk ev (g.node z).st (g'.node z).st := by
  have putSt : ∀ (g : Sys Dev N) x y (n : Node Dev N) ms,
      (put g x y n ms).node z = if z = x then n else g.node z := by
    intro g x y n ms; simp only [SyncModel.Engine.put]; by_cases hz : z = x
    · subst hz; simp
    · simp [hz]
  have setSt : ∀ (g : Sys Dev N) x (n : Node Dev N),
      (setNode g x n).node z = if z = x then n else g.node z := by
    intro g x n; simp only [SyncModel.Engine.setNode]; by_cases hz : z = x
    · subst hz; simp
    · simp [hz]
  have rotSt : ∀ (g : Sys Dev N) x d, ((rotSys g x d).node z).st = (g.node z).st := by
    intro g x d; simp only [rotSys]; split
    · subst_vars; rfl
    · rfl
  cases hs with
  | @commit x r p hV hev =>
    rw [setSt]; split
    · subst_vars; exact Or.inr (StoreStep.commit hev)
    · exact Or.inl rfl
  | @prune x t ht =>
    rw [setSt]; split
    · subst_vars; exact Or.inr (StoreStep.prune ht)
    · exact Or.inl rfl
  | @durable x => rw [setSt]; split <;> (subst_vars; exact Or.inl rfl)
  | @up x y =>
    left; simp only [upSys]; split
    · subst_vars; exact askFlush_st _
    · split
      · subst_vars; exact askFlush_st _
      · rfl
  | @down x y =>
    left; simp only [downSys]; split
    · subst_vars; rfl
    · split
      · subst_vars; rfl
      · rfl
  | @rotate x d => exact Or.inl (rotSt g x d)
  | @tick x y =>
    rw [putSt]; split
    · subst_vars; exact Or.inl (tick_spec (hg.st _) (hg.fi _) y).1
    · exact Or.inl rfl
  | @serve x y w rest =>
    rw [putSt]; split
    · subst_vars; exact Or.inl (serve_spec (hg.fi _) y w rest).1
    · exact Or.inl rfl
  | @listDue x y =>
    rw [putSt]; split
    · subst_vars; exact Or.inl (sendListing_st _ _)
    · exact Or.inl rfl
  | @stall x y =>
    rw [putSt]; split
    · subst_vars; exact Or.inl rfl
    · exact Or.inl rfl
  | @deliver x y m rest rh d hxy hch hd =>
    have hm : MsgOk ev m := hg.ch x y m (by rw [hch]; exact List.mem_cons_self)
    have h := (recv_spec (hg.st y) (hg.fi y) x hm rh).1
    unfold deliverSys; dsimp only
    split
    · rw [rotSt, putSt]; split
      · subst_vars; exact h
      · exact Or.inl rfl
    · rw [putSt]; split
      · subst_vars; exact h
      · exact Or.inl rfl

/-- In every engine execution a replica holds exactly the live versions of its vector. -/
theorem SReach.vers_eq {g : Sys Dev N} (h : SReach ev g) (x : N) :
    (g.node x).st.vers = live ev (g.node x).st.V :=
  (h.reach x).vers_eq

/-- In every engine execution, two devices with equal vectors hold equal versions. -/
theorem SReach.converge {g : Sys Dev N} (h : SReach ev g) {x y : N}
    (hV : (g.node x).st.V = (g.node y).st.V) : (g.node x).st.vers = (g.node y).st.vers :=
  SyncModel.converge (h.reach x) (h.reach y) hV

/-- Nothing a device has seen replaced comes back to it, in any engine execution. -/
theorem SReach.no_resurrection {g : Sys Dev N} (h : SReach ev g) (x : N) {d t : Dot Dev}
    (ht : cov (g.node x).st.V t) (hsup : Sup ev d t) : d ∉ (g.node x).st.vers :=
  SyncModel.no_resurrection (h.reach x) ht hsup

end Y1

end Engine
end SyncModel
