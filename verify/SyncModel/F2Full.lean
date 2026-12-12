import SyncModel.Store
import Mathlib.Algebra.Order.BigOperators.Group.Finset

/-!
# F2 in the full form, for the rule the code implements (A8 + A13 + G6)

`Machine::recompute_local_only` (`sync/src/machine.rs`) counts

  `local_writes = Σ_{i ∈ mine} (own dots of i − safe_v[i]) + pending_edits`

where `mine` is every device id this device has written under (`state.mine`,
kept across rotations), the own-dot count of the current id is the counter
and of an older id the replica's vector entry, `safe_v` is the join of what
archives have shown in hello / ack (A1: only fsynced dots) and of the
archive's own entry of its deltas, and `pending_edits` the own-edit log
entries a follow has not replayed yet (G6).

`f2_full`: if that number is 0 and `safe_v` is below the vector of some
reachable archive state `a` (A1: archives advertise only what they hold
durably; and their durable state does not go back — the exceptions below),
then **every write of this device, of any record and of any kind (put or
delete, item or not), is reflected in `a`**: it is held there, or replaced
there by a write `a` has a trace of (a version, a tomb, or the horizon of a
pruned tomb), and nothing `a` has seen replaced comes back to it
(`no_resurrection`). And no own-edit log entry is waiting (`pending = 0`).

Remaining exceptions (not in this statement, code reading): the archive's
durable state going back (restored from an older copy: its hello shows a
smaller vector, but `safe_v` never shrinks); `state.mine` lost with the app
data (older ids no longer counted); an archive later removed (VERIFY_FINDINGS
G7); log entries count per field, not per dot (only over-counts).
-/

namespace SyncModel

open Classical

variable {Dev Rec : Type} [DecidableEq Dev] {ev : Dot Dev → Event Dev Rec}

/-- The code's count: own dots under each id in `mine` not covered by `safe`,
plus the pending log entries. -/
noncomputable def localWrites (mine : Finset Dev) (own safe : VC Dev) (pending : ℕ) : ℕ :=
  mine.sum (fun i => own i - safe i) + pending

theorem f2_full {mine : Finset Dev} {own safe : VC Dev} {pending : ℕ} {a : State Dev}
    (ha : Reach ev a) (hsafe : vle safe a.V) (h0 : localWrites mine own safe pending = 0) :
    pending = 0 ∧
    ∀ d : Dot Dev, d.dev ∈ mine → d.n < own d.dev →
      cov a.V d ∧ (∃ h, Below ev d h ∧ Trace a h) ∧
      (∀ t, cov a.V t → Sup ev d t → d ∉ a.vers) := by
  unfold localWrites at h0
  have hsum : mine.sum (fun i => own i - safe i) = 0 := by omega
  refine ⟨by omega, fun d hm hn => ?_⟩
  have hz := (Finset.sum_eq_zero_iff.1 hsum) d.dev hm
  have hc : cov a.V d := by
    unfold cov; have := hsafe d.dev; omega
  exact ⟨hc, (ha.inv).complete d hc, fun t ht hs => no_resurrection ha ht hs⟩

end SyncModel
