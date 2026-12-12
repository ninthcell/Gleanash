import SyncModel.Identity

/-!
# The code's marker rule does not give U1

Two concrete executions of the model with `codeRule` (`Store::open` as
written: keep the id iff the marker names it and the counter is not below
the marker's) in which two different writes are shown to peers under one dot.
Both need a copy of the folder that holds a journal unit that was written
but not yet fsynced (a copy reads the OS cache: a backup tool, a sync
client, `cp` while the app runs or after it was killed), and then a power
cut that loses that unit on the original. Then the original reopens with a
counter equal to its marker and issues the same dot again.

- `copy_elsewhere_breaks_u1`: the copy is opened at another path (another
  computer). It rotates, as it should, and shows the old id's dots it holds
  as foreign dots; the original, after the power cut, issues one of them
  again with other content.
- `restore_breaks_u1`: the copy is an older backup restored in place after
  the original wrote the dot again and closed cleanly; the restored folder
  has the same counter as the marker and keeps the id.

In the code: `Store::open` (`store/src/lib.rs`): `same = marker.device ==
rep.device() && rep.counter() >= marker.counter`. The marker only bounds what
this folder *showed*; it cannot know what a copy of the folder holds. With
`cleanRule` (keep the id only after a clean close, `Identity.lean`) both
executions rotate at the reopen after the power cut, and `u1_clean` proves
no execution of any length breaks U1.
-/

namespace SyncModel.Identity
open SyncModel

private def x1 : W Unit := (⟨(), true, vzero⟩, 1)
private def x2 : W Unit := (⟨(), true, vzero⟩, 2)
private def x4 : W Unit := (⟨(), true, vzero⟩, 4)
private def u1 : U Unit := .loc ⟨0, 0⟩ x1

/-- Commit, copy the folder before the fsync, power cut; the copy opens at
another path and sends; the original reopens (counter = marker), writes the
same dot again, flushes and sends. -/
theorem copy_elsewhere_breaks_u1 :
    ∃ w : World Unit, WReach codeRule w ∧ ∃ d x y, w.X d x ∧ w.X d y ∧ x ≠ y := by
  -- create the library at path 0, device 0
  have h1 := WReach.step (WReach.zero (rule := codeRule) (Rec := Unit)) (Step.create _)
  -- open it (marker (0, 0): keep)
  have h2 := WReach.step h1 (Step.openKeep _ 0 ⟨[.init 0], 1, none, 0⟩ rfl rfl (by simp)
    ⟨⟨0, 0, true⟩, rfl, rfl, Nat.le_refl _⟩)
  -- commit: dot (0, 0) with payload 1, journaled, not fsynced
  have h3 := WReach.step h2 (Step.commit _ 0 ⟨[.init 0], 1, some ⟨replay [.init 0], 0, none⟩, 0⟩
    ⟨replay [.init 0], 0, none⟩ () true rfl rfl rfl)
  -- a copy of the folder as it reads now (both units)
  have h4 := WReach.step h3 (Step.copy _ 0
    ⟨[.init 0, u1], 1, some ⟨stepI (replay [.init 0]) u1, 0, none⟩, 0⟩ 2 rfl (Nat.le_refl _))
  -- power cut: the unfsynced commit is lost
  have h5 := WReach.step h4 (Step.cut _ 0
    ⟨[.init 0, u1], 1, some ⟨stepI (replay [.init 0]) u1, 0, none⟩, 0⟩ 1 rfl (Nat.le_refl _)
    (by decide))
  -- the copy put on another computer (path 2) ...
  have h6 := WReach.step h5 (Step.place _ [.init 0, u1] (Or.inr rfl))
  -- ... opens: no marker there, so it rotates to device 3
  have h7 := WReach.step h6 (Step.openRot _ 2 ⟨[.init 0, u1], 0, none, 0⟩ rfl rfl (by simp)
    (by rintro ⟨x, hx, _⟩; simp [Function.update, setF, World.zero] at hx))
  -- and sends its state: dot (0, 0) = payload 1
  have h8 := WReach.step h7 (Step.send _ 2
    ⟨[.init 0, u1, .rot 3], 3, some ⟨replay [.init 0, u1, .rot 3], 0, none⟩, 0⟩
    ⟨replay [.init 0, u1, .rot 3], 0, none⟩ rfl rfl (Nat.le_refl _))
  -- the original restarts: marker (0, 0), counter 0: keep
  have h9 := WReach.step h8 (Step.openKeep _ 0 ⟨[.init 0], 1, none, 0⟩ rfl rfl (by simp)
    ⟨⟨0, 0, false⟩, rfl, rfl, Nat.le_refl _⟩)
  -- commit: dot (0, 0) again, payload 4
  have h10 := WReach.step h9 (Step.commit _ 0 ⟨[.init 0], 1, some ⟨replay [.init 0], 0, none⟩, 0⟩
    ⟨replay [.init 0], 0, none⟩ () true rfl rfl rfl)
  -- flush: fsync, marker, durable mark
  have h11 := WReach.step h10 (Step.fsync _ 0
    ⟨[.init 0, .loc ⟨0, 0⟩ x4], 1, some ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x4), 0, none⟩, 0⟩
    ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x4), 0, none⟩ rfl rfl rfl)
  have h12 := WReach.step h11 (Step.marker _ 0
    ⟨[.init 0, .loc ⟨0, 0⟩ x4], 2,
      some ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x4), 0, some (0, 1, false)⟩, 0⟩
    ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x4), 0, some (0, 1, false)⟩ 0 1 rfl rfl rfl)
  have h13 := WReach.step h12 (Step.raise _ 0
    ⟨[.init 0, .loc ⟨0, 0⟩ x4], 2,
      some ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x4), 0, some (0, 1, true)⟩, 0⟩
    ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x4), 0, some (0, 1, true)⟩ 0 1 rfl rfl rfl)
  -- and sends: dot (0, 0) = payload 4
  have h14 := WReach.step h13 (Step.send _ 0
    ⟨[.init 0, .loc ⟨0, 0⟩ x4], 2, some ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x4), 1, none⟩, 0⟩
    ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x4), 1, none⟩ rfl rfl (Nat.le_refl _))
  exact ⟨_, h14, ⟨0, 0⟩, x1, x4, Or.inl (Or.inr rfl), Or.inr rfl, by simp [x1, x4]⟩

/-- Commit, copy before the fsync, power cut; reopen (counter = marker), the
same dot written again, flushed, sent, clean close; the copy restored in
place opens with counter = marker, keeps the id and sends. -/
theorem restore_breaks_u1 :
    ∃ w : World Unit, WReach codeRule w ∧ ∃ d x y, w.X d x ∧ w.X d y ∧ x ≠ y := by
  have h1 := WReach.step (WReach.zero (rule := codeRule) (Rec := Unit)) (Step.create _)
  have h2 := WReach.step h1 (Step.openKeep _ 0 ⟨[.init 0], 1, none, 0⟩ rfl rfl (by simp)
    ⟨⟨0, 0, true⟩, rfl, rfl, Nat.le_refl _⟩)
  have h3 := WReach.step h2 (Step.commit _ 0 ⟨[.init 0], 1, some ⟨replay [.init 0], 0, none⟩, 0⟩
    ⟨replay [.init 0], 0, none⟩ () true rfl rfl rfl)
  have h4 := WReach.step h3 (Step.copy _ 0
    ⟨[.init 0, u1], 1, some ⟨stepI (replay [.init 0]) u1, 0, none⟩, 0⟩ 2 rfl (Nat.le_refl _))
  have h5 := WReach.step h4 (Step.cut _ 0
    ⟨[.init 0, u1], 1, some ⟨stepI (replay [.init 0]) u1, 0, none⟩, 0⟩ 1 rfl (Nat.le_refl _)
    (by decide))
  have h6 := WReach.step h5 (Step.openKeep _ 0 ⟨[.init 0], 1, none, 0⟩ rfl rfl (by simp)
    ⟨⟨0, 0, false⟩, rfl, rfl, Nat.le_refl _⟩)
  -- dot (0, 0) again, payload 2
  have h7 := WReach.step h6 (Step.commit _ 0 ⟨[.init 0], 1, some ⟨replay [.init 0], 0, none⟩, 0⟩
    ⟨replay [.init 0], 0, none⟩ () true rfl rfl rfl)
  have h8 := WReach.step h7 (Step.fsync _ 0
    ⟨[.init 0, .loc ⟨0, 0⟩ x2], 1, some ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x2), 0, none⟩, 0⟩
    ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x2), 0, none⟩ rfl rfl rfl)
  have h9 := WReach.step h8 (Step.marker _ 0
    ⟨[.init 0, .loc ⟨0, 0⟩ x2], 2,
      some ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x2), 0, some (0, 1, false)⟩, 0⟩
    ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x2), 0, some (0, 1, false)⟩ 0 1 rfl rfl rfl)
  have h10 := WReach.step h9 (Step.raise _ 0
    ⟨[.init 0, .loc ⟨0, 0⟩ x2], 2,
      some ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x2), 0, some (0, 1, true)⟩, 0⟩
    ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x2), 0, some (0, 1, true)⟩ 0 1 rfl rfl rfl)
  have h11 := WReach.step h10 (Step.send _ 0
    ⟨[.init 0, .loc ⟨0, 0⟩ x2], 2, some ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x2), 1, none⟩, 0⟩
    ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x2), 1, none⟩ rfl rfl (Nat.le_refl _))
  -- clean close: marker (0, 1)
  have h12 := WReach.step h11 (Step.close _ 0
    ⟨[.init 0, .loc ⟨0, 0⟩ x2], 2, some ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x2), 1, none⟩, 1⟩
    ⟨stepI (replay [.init 0]) (.loc ⟨0, 0⟩ x2), 1, none⟩ rfl rfl rfl rfl)
  -- the old copy restored in place
  have h13 := WReach.step h12 (Step.restore _ 0 [.init 0, u1] (by decide)
    (fun f hf => by cases hf; rfl) (Or.inr rfl))
  -- opens: marker (0, 1), counter 1: keep
  have h14 := WReach.step h13 (Step.openKeep _ 0 ⟨[.init 0, u1], 0, none, 0⟩ rfl rfl (by simp)
    ⟨⟨0, 1, true⟩, rfl, rfl, Nat.le_refl _⟩)
  have h15 := WReach.step h14 (Step.send _ 0
    ⟨[.init 0, u1], 2, some ⟨replay [.init 0, u1], 1, none⟩, 0⟩
    ⟨replay [.init 0, u1], 1, none⟩ rfl rfl (Nat.le_refl _))
  exact ⟨_, h15, ⟨0, 0⟩, x1, x2, Or.inr rfl, Or.inl (Or.inr rfl), by simp [x1, x2]⟩

end SyncModel.Identity
