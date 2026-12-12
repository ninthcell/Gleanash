import SyncModel.Blobs

/-!
# Files: the tunnel rule (F4)

The sender side of decision 4 in `sync/src/machine.rs`: what may be handed
to the transport (`Action::SendBlob`). A stream (`Serve`) is a requested
blob of one peer (`id`, original or preview, the requester's `user` flag,
its size). `serve_ok`:

    path == Direct || !original || user ||
      (total <= tunnel_original_limit && local_only ∋ id && (role == Cache || tunnel_push_from_archive))

Events, each as in the code:
- `want st` (`serve_want`): served only if `serve_ok` now (else
  `BlobNone "tunnel"`); replaces a stream of the same blob for that peer
  and its refused chunks.
- `path p r` (`path`): the path changes, then `pump`.
- `lo f`, `role r`: the local-only set is recomputed, the role changes.
  Neither stops anything by itself; the next `pump` does.
- `read st` (`blob_read`): a chunk was read; it goes out only if `serve_ok`
  holds now (behind refused chunks of that peer, if any); if not, the
  stream is removed (`p.serve.remove(i)`) and `BlobNone "tunnel"` sent.
- `refuse st` (`BlobRefused`): kept only for a stream still served.
- `pump p`: `stop_disallowed` (removes the disallowed *served* streams and
  their refused chunks), then the refused chunks go out again.
- `finish st`: a stream ends.

**Finding.** `blob_read` removes a stream that is no longer allowed but
leaves its refused chunks in `held`; `stop_disallowed` looks only at served
streams, so the next `pump` hands those chunks to the transport
(`cex_f4`): an original keeps crossing the tunnel for up to
`reads_per_peer` + refused chunks after it stopped being allowed (an
archive acknowledged it, so it left the local-only set). `fixed = true`
also drops those chunks; then `f4_emit` holds: every chunk handed over
satisfies `serve_ok` at that moment, and `f4_large`: an original over the
limit crosses a tunnel only when the user asked for it.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Blobs.Tunnel

open SyncModel.Blobs

inductive Route | tunnel | direct
  deriving DecidableEq

structure Cfg where
  role : Role
  limit : Nat
  push : Bool

structure Strm (P I : Type) where
  peer : P
  id : I
  orig : Bool
  user : Bool
  total : Nat
  deriving DecidableEq

variable {P I : Type} [DecidableEq P] [DecidableEq I]

/-- `serve_ok`, exactly. -/
def serveOk (c : Cfg) (lo : I → Bool) (r : Route) (st : Strm P I) : Bool :=
  r == .direct || !st.orig || st.user ||
    (decide (st.total ≤ c.limit) && lo st.id && (c.role == .cache || c.push))

structure Snd (P I : Type) where
  cfg : Cfg
  lo : I → Bool
  path : P → Route
  serve : List (Strm P I)
  /-- Refused chunks, by their stream. -/
  held : List (Strm P I)

inductive SEv (P I : Type) where
  | want (st : Strm P I)
  | path (p : P) (r : Route)
  | lo (f : I → Bool)
  | role (r : Role)
  | read (st : Strm P I)
  | refuse (st : Strm P I)
  | pump (p : P)
  | finish (st : Strm P I)

/-- The stream may go on (or belongs to another peer). -/
def keep (s : Snd P I) (p : P) (st : Strm P I) : Bool :=
  !decide (st.peer = p) || serveOk s.cfg s.lo (s.path p) st

/-- `stop_disallowed`: the served streams of `p` that may not go on, and the
refused chunks *of those streams*. -/
def stop (s : Snd P I) (p : P) : Snd P I :=
  { s with
    serve := s.serve.filter (keep s p)
    held := s.held.filter (fun h => !(decide (h ∈ s.serve) && !keep s p h)) }

/-- `pump`: stop, then hand over the refused chunks of `p`. -/
def pump (s : Snd P I) (p : P) : Snd P I × List (Strm P I) :=
  let s2 := stop s p
  ({ s2 with held := s2.held.filter (fun h => !decide (h.peer = p)) },
   s2.held.filter (fun h => decide (h.peer = p)))

def sameBlob (a b : Strm P I) : Bool := decide (a.peer = b.peer ∧ a.id = b.id ∧ a.orig = b.orig)

/-- One input: the new state and the chunks handed to the transport.
`fixed`: a stream removed in `blob_read` takes its refused chunks along. -/
def sstep (fixed : Bool) (s : Snd P I) : SEv P I → Snd P I × List (Strm P I)
  | .want st =>
    if serveOk s.cfg s.lo (s.path st.peer) st then
      ({ s with serve := st :: s.serve.filter (fun x => !sameBlob x st),
                held := s.held.filter (fun x => !sameBlob x st) }, [])
    else (s, [])
  | .path p r => pump { s with path := upd s.path p r } p
  | .lo f => ({ s with lo := f }, [])
  | .role r => ({ s with cfg := { s.cfg with role := r } }, [])
  | .read st =>
    if st ∈ s.serve then
      if serveOk s.cfg s.lo (s.path st.peer) st then
        if s.held.any (fun h => decide (h.peer = st.peer)) then ({ s with held := s.held ++ [st] }, [])
        else (s, [st])
      else ({ s with serve := s.serve.filter (· ≠ st),
                     held := if fixed then s.held.filter (· ≠ st) else s.held }, [])
    else (s, [])
  | .refuse st => if st ∈ s.serve then ({ s with held := s.held ++ [st] }, []) else (s, [])
  | .pump p => pump s p
  | .finish st => ({ s with serve := s.serve.filter (· ≠ st), held := s.held.filter (· ≠ st) }, [])

/-- Refused chunks belong to streams still served. -/
def HeldOk (s : Snd P I) : Prop := ∀ h ∈ s.held, h ∈ s.serve

theorem stop_heldOk {s : Snd P I} (hs : HeldOk s) (p : P) : HeldOk (stop s p) := by
  intro h hh
  simp only [stop, List.mem_filter, Bool.not_eq_true', Bool.and_eq_false_iff, decide_eq_false_iff_not,
    Bool.not_eq_false] at hh ⊢
  refine ⟨hs h hh.1, ?_⟩
  rcases hh.2 with h2 | h2
  · exact absurd (hs h hh.1) h2
  · simpa using h2

/-- What `pump` hands over is allowed now. -/
theorem pump_ok {s : Snd P I} (hs : HeldOk s) (p : P) :
    ∀ h ∈ (pump s p).2, serveOk s.cfg s.lo (s.path h.peer) h = true := by
  intro h hh
  simp only [pump, stop, List.mem_filter, Bool.not_eq_true', Bool.and_eq_false_iff,
    decide_eq_false_iff_not, Bool.not_eq_false, decide_eq_true_eq] at hh
  obtain ⟨⟨h1, h2⟩, rfl⟩ := hh
  rcases h2 with h2 | h2
  · exact absurd (hs h h1) h2
  · simpa [keep] using h2

theorem sstep_heldOk {s : Snd P I} (hs : HeldOk s) (e : SEv P I) : HeldOk (sstep true s e).1 := by
  cases e with
  | want st =>
    simp only [sstep]; split
    · intro h hh
      simp only [List.mem_filter, List.mem_cons] at hh ⊢
      exact Or.inr ⟨hs h hh.1, hh.2⟩
    · exact hs
  | path p r =>
    have := stop_heldOk (s := { s with path := upd s.path p r }) hs p
    intro h hh; simp only [sstep, pump, List.mem_filter] at hh
    exact this h hh.1
  | lo f => exact hs
  | role r => exact hs
  | read st =>
    simp only [sstep]; split
    · rename_i hin; split
      · split
        · intro h hh; simp only [List.mem_append, List.mem_singleton] at hh
          rcases hh with hh | rfl
          · exact hs h hh
          · exact hin
        · exact hs
      · intro h hh
        simp only [ite_true, List.mem_filter, decide_eq_true_eq] at hh ⊢
        exact ⟨hs h hh.1, hh.2⟩
    · exact hs
  | refuse st =>
    simp only [sstep]; split
    · rename_i hin; intro h hh; simp only [List.mem_append, List.mem_singleton] at hh
      rcases hh with hh | rfl
      · exact hs h hh
      · exact hin
    · exact hs
  | pump p =>
    have := stop_heldOk hs p
    intro h hh; simp only [sstep, pump, List.mem_filter] at hh
    exact this h hh.1
  | finish st =>
    intro h hh; simp only [sstep, List.mem_filter] at hh ⊢
    exact ⟨hs h hh.1, hh.2⟩

/-- **F4 (with the fix).** Every chunk handed to the transport is allowed by
`serve_ok` in the state at that moment (the state after the step: `path`
sets the path first). -/
theorem f4_emit {s : Snd P I} (hs : HeldOk s) (e : SEv P I) :
    ∀ h ∈ (sstep true s e).2, serveOk (sstep true s e).1.cfg (sstep true s e).1.lo
      ((sstep true s e).1.path h.peer) h = true := by
  cases e with
  | path p r =>
    intro h hh
    have := pump_ok (s := { s with path := upd s.path p r }) hs p h hh
    simpa [sstep, pump, stop] using this
  | pump p =>
    intro h hh
    have := pump_ok hs p h hh
    simpa [sstep, pump, stop] using this
  | read st =>
    intro h hh
    have hf : (sstep true s (.read st)).1.cfg = s.cfg ∧ (sstep true s (.read st)).1.lo = s.lo ∧
        (sstep true s (.read st)).1.path = s.path := by
      simp only [sstep]; split_ifs <;> simp
    rw [hf.1, hf.2.1, hf.2.2]
    simp only [sstep] at hh
    split_ifs at hh with h1 h2 h3
    all_goals simp at hh
    subst hh; exact h2
  | want st => intro h hh; simp only [sstep] at hh; split at hh <;> simp at hh
  | lo f => intro h hh; simp [sstep] at hh
  | role r => intro h hh; simp [sstep] at hh
  | refuse st => intro h hh; simp only [sstep] at hh; split at hh <;> simp at hh
  | finish st => intro h hh; simp [sstep] at hh

/-- Executions of the fixed sender from a state with nothing refused. -/
inductive SReach (s0 : Snd P I) : Snd P I → Prop
  | init : SReach s0 s0
  | step {s : Snd P I} (e : SEv P I) : SReach s0 s → SReach s0 (sstep true s e).1

theorem SReach.heldOk {s0 s : Snd P I} (h0 : s0.held = []) (h : SReach s0 s) : HeldOk s := by
  induction h with
  | init => intro x hx; simp [h0] at hx
  | step e _ ih => exact sstep_heldOk ih e

/-- **F4, the size limit.** In any execution of the fixed sender, an original
larger than the limit goes through a tunnel only when the user asked for it. -/
theorem f4_large {s0 s : Snd P I} (h0 : s0.held = []) (h : SReach s0 s) (e : SEv P I)
    {c : Strm P I} (hc : c ∈ (sstep true s e).2) (ht : (sstep true s e).1.path c.peer = .tunnel)
    (ho : c.orig = true) (hbig : (sstep true s e).1.cfg.limit < c.total) : c.user = true := by
  have := f4_emit (h.heldOk h0) e c hc
  simp only [serveOk, ht, ho, Bool.or_eq_true, beq_iff_eq, Bool.and_eq_true, decide_eq_true_eq,
    Bool.not_true] at this
  rcases this with ((h1 | h1) | h1) | ⟨⟨h1, _⟩, _⟩
  · cases h1
  · cases h1
  · exact h1
  · exact absurd h1 (not_le.mpr hbig)

/-! ## The code as written -/

def cexStream : Strm Unit Unit := ⟨(), (), true, false, 5⟩

def cexStart : Snd Unit Unit :=
  ⟨⟨.cache, 10, false⟩, fun _ => true, fun _ => .tunnel, [], []⟩

def cexEvents : List (SEv Unit Unit) :=
  [.want cexStream,        -- a phone serves its new photo through the tunnel (only here, small)
   .read cexStream,        -- a chunk goes out
   .refuse cexStream,      -- the window is full: it is refused (held)
   .read cexStream,        -- the next chunk waits behind it
   .lo (fun _ => false),   -- an archive acknowledged it: no longer local-only
   .read cexStream,        -- the next read: not allowed; the stream is removed
   .pump ()]               -- the refused chunks go out anyway

/-- Run the code's sender, collecting what is handed over with the state then. -/
def runOut : Snd P I → List (SEv P I) → List (Snd P I × Strm P I)
  | _, [] => []
  | s, e :: es =>
    let r := sstep false s e
    r.2.map (fun c => (r.1, c)) ++ runOut r.1 es

/-- **F4 as the code is (refuted).** Two chunks of the original go through
the tunnel while `serve_ok` forbids it (not asked by the user, no longer
local-only). -/
theorem cex_f4 :
    ∃ x ∈ runOut cexStart cexEvents, x.1.path x.2.peer = .tunnel ∧ x.2.orig = true ∧
      serveOk x.1.cfg x.1.lo (x.1.path x.2.peer) x.2 = false := by
  decide

end SyncModel.Blobs.Tunnel
