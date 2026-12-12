import Mathlib.Tactic

/-!
# Files: deferred deletion (F7)

The files of a dead item are deleted a grace period `G` (30 days) after a
sweep first saw it dead (`store/src/lib.rs` `sweep`, every 10 minutes; the
web's `Blobs.gc` in housekeeping, every 10 minutes): a sweep forgets the
grave of an item it sees live, gives a dead item without one a grave
stamped now, and deletes the files of an item whose grave is `G` old if it
is still dead then (the desktop re-checks the record right before
deleting). A record that comes back to life loses its grave at once, in
the same step that makes it live (`store/src/lib.rs` `clear_graves`, after
every commit, delta, full reconcile and follow; the web's `Blobs` the same;
VERIFY_FINDINGS A14). One item on one device:

- `live`: the record is live here; `blob`: its files are here;
- `grave`: `graves.json` / the blob's `dead` stamp;
- `obs`: ghost, what every sweep saw (time, live);
- `last`: ghost, the last time the record was live here.

"Here" is this device: the grace runs from the time the record was last
live **on this device**. An edit that revives the record elsewhere counts
only once it has arrived here.

Results:
- `f7_delete`: files are deleted only by a sweep that sees the item dead,
  with a grave at least `G` old, stamped by a sweep that saw it dead, and
  every sweep after that saw it dead.
- `f7_revived`: once a sweep sees the item live, its files stay at least
  `G` past that sweep.
- `f7_continuous`: files are deleted only when the item has been dead here
  continuously for at least `G`: if it was ever live here, the last time
  is at least `G` before the deleting sweep. Revivals between two sweeps
  count too.
- `f7_between_kept`: the run that broke the earlier rule (grave kept until
  the next sweep; revived and deleted again between two sweeps, files gone
  8 units after the item was last alive with `G = 10`) now keeps the files.
-/

namespace SyncModel.Blobs.Grace

structure GSt where
  now : Nat
  live : Bool
  blob : Bool
  grave : Option Nat
  obs : List (Nat × Bool)
  last : Option Nat
  deriving DecidableEq

inductive GEv
  | tick (dt : Nat)
  | setLive (b : Bool)
  | sweep

def gstep (G : Nat) (s : GSt) : GEv → GSt
  | .tick dt =>
    { s with now := s.now + dt, last := if s.live then some (s.now + dt) else s.last }
  | .setLive b =>
    if b then { s with live := true, grave := none, last := some s.now }
    else { s with live := false }
  | .sweep =>
    let obs := (s.now, s.live) :: s.obs
    if s.live then { s with grave := none, obs := obs }
    else
      let t0 := s.grave.getD s.now
      if t0 + G ≤ s.now then { s with grave := none, blob := false, obs := obs }
      else { s with grave := some t0, obs := obs }

/-- What a grave means: stamped by a sweep that saw the item dead, every
later sweep saw it dead, and the item has not been live here since it was
stamped. Sweeps happened in the past. -/
structure GOk (s : GSt) : Prop where
  past : ∀ o ∈ s.obs, o.1 ≤ s.now
  grave : ∀ t0, s.grave = some t0 → t0 ≤ s.now ∧ (t0, false) ∈ s.obs ∧ ∀ o ∈ s.obs, t0 < o.1 → o.2 = false
  last_le : ∀ l, s.last = some l → l ≤ s.now
  live_last : s.live = true → s.last = some s.now
  live_grave : s.live = true → s.grave = none
  grave_last : ∀ t0 l, s.grave = some t0 → s.last = some l → l ≤ t0

inductive GReach (G : Nat) (s0 : GSt) : GSt → Prop
  | init : GReach G s0 s0
  | step {s : GSt} (e : GEv) : GReach G s0 s → GReach G s0 (gstep G s e)

theorem gstep_ok (G : Nat) {s : GSt} (h : GOk s) (e : GEv) : GOk (gstep G s e) := by
  cases e with
  | tick dt =>
    by_cases hl : s.live = true
    · have hg := h.live_grave hl
      refine ⟨fun o ho => ?_, fun t0 ht => ?_, fun l hl' => ?_, fun _ => ?_, fun _ => ?_, fun t0 l ht _ => ?_⟩
      · have := h.past o ho; simp [gstep]; omega
      · simp [gstep, hg] at ht
      · simp [gstep, hl] at hl'; simp [gstep]; omega
      · simp [gstep, hl]
      · simpa [gstep] using hg
      · simp [gstep, hg] at ht
    · have hl' : s.live = false := by simpa using hl
      refine ⟨fun o ho => ?_, fun t0 ht => ?_, fun l hl2 => ?_, fun h2 => ?_, fun h2 => ?_, fun t0 l ht hl2 => ?_⟩
      · have := h.past o ho; simp [gstep]; omega
      · obtain ⟨a, b, c⟩ := h.grave t0 ht
        exact ⟨by simp [gstep]; omega, b, c⟩
      · simp [gstep, hl'] at hl2; have := h.last_le l hl2; simp [gstep]; omega
      · simp [gstep, hl'] at h2
      · simp [gstep, hl'] at h2
      · simp [gstep, hl'] at hl2; exact h.grave_last t0 l ht hl2
  | setLive b =>
    cases b with
    | true =>
      refine ⟨fun o ho => h.past o ho, fun t0 ht => ?_, fun l hl => ?_, fun _ => ?_, fun _ => ?_, fun t0 l ht _ => ?_⟩
      · simp [gstep] at ht
      · simp [gstep] at hl; simp [gstep]; omega
      · simp [gstep]
      · simp [gstep]
      · simp [gstep] at ht
    | false =>
      exact ⟨h.past, h.grave, h.last_le, fun h2 => by simp [gstep] at h2, fun h2 => by simp [gstep] at h2,
        h.grave_last⟩
  | sweep =>
    have hpast : ∀ o ∈ (s.now, s.live) :: s.obs, o.1 ≤ s.now := by
      intro o ho; simp only [List.mem_cons] at ho
      rcases ho with rfl | ho
      · exact le_refl _
      · exact h.past o ho
    simp only [gstep]
    split
    · rename_i hl
      exact ⟨hpast, fun t0 ht => by simp at ht, h.last_le, fun _ => h.live_last hl,
        fun _ => rfl, fun t0 l ht _ => by simp at ht⟩
    · rename_i hl
      have hl' : s.live = false := by simpa using hl
      split
      · exact ⟨hpast, fun t0 ht => by simp at ht, h.last_le, fun h2 => by simp [hl'] at h2,
          fun _ => rfl, fun t0 l ht _ => by simp at ht⟩
      · refine ⟨hpast, fun t0 ht => ?_, h.last_le, fun h2 => by simp [hl'] at h2,
          fun h2 => by simp [hl'] at h2, fun t0 l ht hl2 => ?_⟩
        · simp only [Option.some.injEq] at ht
          cases hg : s.grave with
          | none =>
            simp only [hg, Option.getD_none] at ht; subst ht
            refine ⟨le_refl _, by simp [hl'], fun o ho hlt => ?_⟩
            have := hpast o ho; omega
          | some t1 =>
            simp only [hg, Option.getD_some] at ht; subst ht
            obtain ⟨a, b, c⟩ := h.grave t1 hg
            refine ⟨a, List.mem_cons_of_mem _ b, fun o ho hlt => ?_⟩
            simp only [List.mem_cons] at ho
            rcases ho with rfl | ho
            · simpa using hl
            · exact c o ho hlt
        · simp only [Option.some.injEq] at ht
          cases hg : s.grave with
          | none =>
            simp only [hg, Option.getD_none] at ht; subst ht
            exact h.last_le l hl2
          | some t1 =>
            simp only [hg, Option.getD_some] at ht; subst ht
            exact h.grave_last t1 l hg hl2

theorem GReach.ok {G : Nat} {s0 s : GSt} (h0 : GOk s0) (h : GReach G s0 s) : GOk s := by
  induction h with
  | init => exact h0
  | step e _ ih => exact gstep_ok G ih e

/-- **F7.** A sweep that deletes the files sees the item dead, and the grave
it acts on was stamped at `t0 ≤ now - G` by a sweep that saw the item dead;
every sweep after `t0` saw it dead too. -/
theorem f7_delete {G : Nat} (hG : 0 < G) {s0 s : GSt} (h0 : GOk s0) (h : GReach G s0 s)
    (hb : s.blob = true) (hd : (gstep G s .sweep).blob = false) :
    s.live = false ∧ ∃ t0, t0 + G ≤ s.now ∧ (t0, false) ∈ s.obs ∧
      ∀ o ∈ s.obs, t0 < o.1 → o.2 = false := by
  have hok := h.ok h0
  simp only [gstep] at hd
  split at hd
  · simp [hb] at hd
  · rename_i hl
    split at hd
    · rename_i hle
      refine ⟨by simpa using hl, ?_⟩
      cases hg : s.grave with
      | none => simp only [hg, Option.getD_none] at hle; omega
      | some t1 =>
        simp only [hg, Option.getD_some] at hle
        obtain ⟨_, b, c⟩ := hok.grave t1 hg
        exact ⟨t1, hle, b, c⟩
    · simp [hb] at hd

/-- **F7, revival.** If a sweep at time `t` saw the item live, a later
sweep deletes its files only at `now ≥ t + G`. -/
theorem f7_revived {G : Nat} (hG : 0 < G) {s0 s : GSt} (h0 : GOk s0) (h : GReach G s0 s)
    (hb : s.blob = true) (hd : (gstep G s .sweep).blob = false) {t : Nat} (ht : (t, true) ∈ s.obs) :
    t + G ≤ s.now := by
  obtain ⟨_, t0, h1, _, h3⟩ := f7_delete hG h0 h hb hd
  by_contra hn
  have : t0 < t := by omega
  have := h3 (t, true) ht this
  simp at this

/-- **F7, continuous.** A sweep that deletes the files sees the item dead,
and if the item was ever live here, the last time was at least `G` before
that sweep: "dead for 30 days" means dead here at every moment of the last
30 days, not only at every sweep. -/
theorem f7_continuous {G : Nat} (hG : 0 < G) {s0 s : GSt} (h0 : GOk s0) (h : GReach G s0 s)
    (hb : s.blob = true) (hd : (gstep G s .sweep).blob = false) :
    s.live = false ∧ ∀ l, s.last = some l → l + G ≤ s.now := by
  have hok := h.ok h0
  simp only [gstep] at hd
  split at hd
  · simp [hb] at hd
  · rename_i hl
    split at hd
    · rename_i hle
      refine ⟨by simpa using hl, fun l hl2 => ?_⟩
      cases hg : s.grave with
      | none => simp only [hg, Option.getD_none] at hle; omega
      | some t1 =>
        simp only [hg, Option.getD_some] at hle
        have := hok.grave_last t1 l hg hl2
        omega
    · simp [hb] at hd

def g0 : GSt := ⟨0, false, true, none, [], none⟩

theorem g0_ok : GOk g0 :=
  ⟨by simp [g0], by simp [g0], by simp [g0], by simp [g0], by simp [g0], by simp [g0]⟩

/-- Dead at the first sweep (time 0), alive at time 1, dead again at 2, the
next sweep at 10, with `G = 10`. Under the earlier rule (the grave stayed
until a sweep saw the item live) this sweep deleted the files, 8 units after
the item was last alive. Now the revival clears the grave, this sweep
stamps a new one, and the files stay. -/
theorem f7_between_kept :
    let s := [GEv.sweep, .tick 1, .setLive true, .tick 1, .setLive false, .tick 8, .sweep].foldl (gstep 10) g0
    s.blob = true ∧ s.now = 10 ∧ s.grave = some 10 := by
  decide

end SyncModel.Blobs.Grace
