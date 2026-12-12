import SyncModel.Blobs

/-!
# Files: where F1 and F2 stop holding (concrete executions)

Each theorem here is an execution of the model in `Blobs.lean` (every step
enabled, `ok`) built from the events F1 excludes or from a host rule, at
whose end an original that was added exists nowhere (no copy opens with
the item's key). Then F2 for records, and where the local-only rule is
narrower than F2 as written.

- `cex_role_switch`: two archives acknowledge each other, then both become
  caches and evict (`acked` survives the role change; `may_evict` does not
  look at it). Machine-level: the eviction contract of `may_evict`.
- `cex_other_key`: an address-only item filled on a cache and on an
  archive with different file keys; the archive verifies its own copy and
  acknowledges, the cache evicts, the cache's key wins the merge, the
  archive drops its copy as "does not open" (`heal_blob` / `Bad`). The
  acknowledgement (`blob_have`) names no file key; `acked` is per id.
- `cex_web_archive_lru`: the web host's housekeeping evicts every original
  not in `L.localOnly` over the budget, whatever the role: a web archive
  drops what it acknowledged after the phone evicted.
- `cex_web_delete`: `deleteItems` clears `L.localOnly`; an item revived by a
  concurrent edit elsewhere (S5) is then evicted by the LRU while no other
  device ever had its original.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Blobs

/-- A concrete AEAD on `Bool` keys: a copy opens exactly when intact under that key. -/
def bAead : Aead Bool where
  opens c k := decide (c = .full k true)
  sound := by intro c k h; simpa using h
  complete := by intro k; simp

variable {D K : Type} [DecidableEq D] [DecidableEq K]

/-- Every event of the list enabled in turn. -/
def runOk (A : Aead K) : St D K → List (Ev D K) → Bool
  | _, [] => true
  | s, e :: es => ok s e && runOk A (step A s e) es

def runTo (A : Aead K) (s : St D K) (es : List (Ev D K)) : St D K := es.foldl (step A) s

theorem reach_run (A : Aead K) {P : Ev D K → Prop} {s0 : St D K} :
    ∀ (es : List (Ev D K)) (s : St D K), Reach A P s0 s → runOk A s es = true → (∀ e ∈ es, P e) →
      Reach A P s0 (runTo A s es)
  | [], _, h, _, _ => h
  | e :: es, s, h, hok, hP => by
    simp only [runOk, Bool.and_eq_true] at hok
    exact reach_run A es _ (Reach.step h hok.1 (hP e (by simp)))
      hok.2 (fun e' he' => hP e' (by simp [he']))

/-! ## Role change archive → cache -/

/-- 0: phone (cache); 1, 2: archives. -/
def roles3 : Fin 3 → Role := fun d => if d = 0 then .cache else .archive

def switchRun : List (Ev (Fin 3) Bool) :=
  [.add 0 true, .learn 1 true, .learn 2 true,
   .recv 0 1 false,      -- archive 1 fetches the phone's original, verified: haves to 0 and 2
   .deliver 1 0, .evict 0, -- the phone may evict, and does
   .recv 1 2 false,      -- archive 2 fetches from archive 1: `acked` (it came from an archive)
   .deliver 1 2, .deliver 2 1, -- 1 hears 2's verified have
   .switch 1 .cache, .switch 2 .cache,
   .evict 1, .evict 2]

def SwitchOnly (e : Ev (Fin 3) Bool) : Prop := Benign true e ∨ ∃ d r, e = .switch d r

theorem cex_role_switch :
    ∃ s, Reach bAead SwitchOnly (start roles3 (fun _ => true)) s ∧ s.added 0 = true ∧
      ∀ d k, bAead.opens (s.copy d) k = false := by
  refine ⟨_, reach_run bAead switchRun _ Reach.init (by decide) ?_, by decide, by decide⟩
  intro e he
  simp only [switchRun, List.mem_cons, List.not_mem_nil, or_false] at he
  rcases he with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
    first | exact Or.inl rfl | exact Or.inl trivial | exact Or.inr ⟨_, _, rfl⟩

/-! ## An acknowledgement for another file key (F6 meets F1) -/

/-- 0: a cache (desktop set to cache, honouring `may_evict`), 1: an archive. -/
def roles2 : Fin 2 → Role := fun d => if d = 0 then .cache else .archive

/-- Keys: `true` (the cache's fill, the later stamp: it wins the merge),
`false` (the archive's fill). -/
def keyRun : List (Ev (Fin 2) Bool) :=
  [.add 0 true,                 -- the cache fills the address-only item (key true)
   .add 1 false,                -- the archive fills it at the same time (key false)
   .check 1 (fun _ => true),    -- the cache offers it; the archive checks *its* copy: Good
   .deliver 1 0, .evict 0,      -- verified have for the id: the cache evicts
   .learn 0 true, .learn 1 true, -- the records merge: key true wins
   .check 1 (fun _ => true)]    -- the archive's copy no longer opens: dropped (heal)

def BenignAnyKey (e : Ev (Fin 2) Bool) : Prop :=
  Benign true e ∨ (∃ d k, e = .add d k) ∨ (∃ d k, e = .learn d k)

theorem cex_other_key :
    ∃ s, Reach bAead BenignAnyKey (start roles2 (fun _ => true)) s ∧ s.added 0 = true ∧
      (∀ d, s.view d = some true) ∧ ∀ d k, bAead.opens (s.copy d) k = false := by
  refine ⟨_, reach_run bAead keyRun _ Reach.init (by decide) ?_, by decide, by decide, by decide⟩
  intro e he
  simp only [keyRun, List.mem_cons, List.not_mem_nil, or_false] at he
  rcases he with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
    first | exact Or.inl rfl | exact Or.inl trivial | exact Or.inr (Or.inl ⟨_, _, rfl⟩) |
      exact Or.inr (Or.inr ⟨_, _, rfl⟩)

/-! ## The web host's eviction -/

def WebHost (e : Ev (Fin 2) Bool) : Prop := Benign true e ∨ ∃ d, e = .evictWeb d

/-- 0: phone (web, cache); 1: an installed web app set to archive. -/
def webArchiveRun : List (Ev (Fin 2) Bool) :=
  [.add 0 true, .learn 1 true,
   .recv 0 1 false, .deliver 1 0,  -- the archive verified it
   .unmark 0,                      -- `mayEvict` → `removeLocal`
   .evictWeb 0,                    -- the phone's LRU
   .evictWeb 1]                    -- the archive's LRU: not in its `L.localOnly`

theorem cex_web_archive_lru :
    ∃ s, Reach bAead WebHost (start roles2 (fun _ => true)) s ∧ s.added 0 = true ∧
      ∀ d k, bAead.opens (s.copy d) k = false := by
  refine ⟨_, reach_run bAead webArchiveRun _ Reach.init (by decide) ?_, by decide, by decide⟩
  intro e he
  simp only [webArchiveRun, List.mem_cons, List.not_mem_nil, or_false] at he
  rcases he with rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
    first | exact Or.inl rfl | exact Or.inl trivial | exact Or.inr ⟨_, rfl⟩

/-- The phone deletes the item (`deleteItems` clears `L.localOnly`); another
device's concurrent edit revives it (records: `concurrent_survives`; the blob
layer is unchanged by it); the LRU may then take the only copy. -/
def webDeleteRun : List (Ev (Fin 2) Bool) := [.add 0 true, .delMark 0, .evictWeb 0]

theorem cex_web_delete :
    ∃ s, Reach bAead WebHost (start roles2 (fun _ => true)) s ∧ s.added 0 = true ∧
      ∀ d k, bAead.opens (s.copy d) k = false := by
  refine ⟨_, reach_run bAead webDeleteRun _ Reach.init (by decide) ?_, by decide, by decide⟩
  intro e he
  simp only [webDeleteRun, List.mem_cons, List.not_mem_nil, or_false] at he
  rcases he with rfl | rfl | rfl <;>
    first | exact Or.inl rfl | exact Or.inl trivial | exact Or.inr ⟨_, rfl⟩

/-! ## F2 for records (`Store.lean`) -/

section Records
variable {Dev Rec : Type} {ev : Dot Dev → Event Dev Rec}

/-- `recompute_local_only`, record half: live item records with a version
`safe_v` does not cover. -/
def loRec (ev : Dot Dev → Event Dev Rec) (item : Rec → Prop) (safe : VC Dev) (s : State Dev) : Set Rec :=
  {r | item r ∧ ∃ x ∈ s.vers, (ev x).rid = r ∧ ¬ cov safe x}

/-- **F2, records.** `safe_v` is the join of vectors archives showed
(`learn_archive`); an archive's vector only grows, so every dot it covers is
covered by some archive's current state (`hsafe`). If no item record is
local-only, every version of an item record held here is accounted for on an
archive: held there, replaced there by something held, or under its tomb
horizon (`Inv.complete`). -/
theorem f2_records {item : Rec → Prop} {safe : VC Dev} {s : State Dev} {arcs : Set (State Dev)}
    (harcs : ∀ a ∈ arcs, SyncModel.Inv ev a) (hsafe : ∀ x, cov safe x → ∃ a ∈ arcs, cov a.V x)
    (hlo : loRec ev item safe s = ∅) {x : Dot Dev} (hx : x ∈ s.vers) (hi : item (ev x).rid) :
    ∃ a ∈ arcs, ∃ h, Below ev x h ∧ Trace a h := by
  have hc : cov safe x := by
    by_contra hn
    have : (ev x).rid ∈ loRec ev item safe s := ⟨hi, x, hx, rfl, hn⟩
    rw [hlo] at this; exact this
  obtain ⟨a, ha, hca⟩ := hsafe x hc
  exact ⟨a, ha, (harcs a ha).complete x hca⟩

end Records

/-- One device, one record: version `(0,0)` put, then `(0,1)` deletes it. -/
def gapEv : Dot Unit → Event Unit Unit := fun d =>
  if d.n = 0 then ⟨(), true, vzero⟩ else ⟨(), false, fun _ => 1⟩

/-- **F2 is narrower in the code.** The cache wrote a version, an archive
took it in (full reconcile), then the cache deleted the item. Its local-only
set is empty (only live item records count), the archive's vector does not
cover the deletion and the archive still holds the version: losing the
cache now brings the deleted item back. The same holds for any record that
is not an item (folders, device records, library settings). -/
theorem f2_gap :
    let s1 := commit gapEv (init : State Unit) () () true
    let arc := full gapEv (init : State Unit) s1
    let s2 := commit gapEv s1 () () false
    SyncModel.Reach gapEv s2 ∧ SyncModel.Reach gapEv arc ∧ loRec gapEv (fun _ => True) arc.V s2 = ∅ ∧
      (⟨(), 1⟩ : Dot Unit) ∈ s2.tombs ∧ ¬ cov arc.V ⟨(), 1⟩ ∧ (⟨(), 0⟩ : Dot Unit) ∈ arc.vers := by
  intro s1 arc s2
  have r1 : SyncModel.Reach gapEv s1 := SyncModel.Reach.commit SyncModel.Reach.init (by simp [gapEv, init, vzero])
  have hv1 : s1.V = fun _ => 1 := by funext u; simp [s1, commit, init, vzero]
  refine ⟨SyncModel.Reach.commit r1 ?_, SyncModel.Reach.full SyncModel.Reach.init r1, ?_, ?_, ?_, ?_⟩
  · simp only [gapEv, hv1]; simp
  · ext r; simp [loRec, s2, commit, hv1]
  · simp [s2, commit, hv1]
  · simp [arc, full, merge, cov, vjoin, hv1, init, vzero]
  · simp [arc, full, merge, s1, commit, cov, init, vzero, gapEv]

end SyncModel.Blobs
