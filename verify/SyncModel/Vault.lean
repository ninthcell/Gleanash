import SyncModel.Store
import SyncModel.Merge
import SyncModel.Tree
import Mathlib.Algebra.Order.BigOperators.Group.Finset

/-!
# Locked folders (`core/src/merge.rs` `view`, `access`, `Tree::key_of`)

Encryption is symbolic. A version carries a key id: `none` (the library key,
which every device of the library has) or `some k`, `k` the id of a vault
record. A device can open a version sealed with `k` iff it holds vault record
`k` (sealed with the library key) and knows the password that was set with it
(`CanOpen`). The set of keys a device has opened is `opn`.

## Where an item goes (`classify` = `view`'s item branch and `access`)

`classify vers vaults current opn key`: `vers` are the key ids of the item's
sibling versions, `vaults` the vault records the replica holds, `current` the
current locks of existing folders (`Tree::current_keys`), `key` the key the
merged item needs (`Tree::key_of` of its merged, existing folders: `keyOf`).

- **V1** `shown_keys_open`: a shown item has every sibling key opened and its
  computed key opened. So the lock wins over siblings sealed with the library
  key (`sealed_sibling_hides`) and over an all-DK item whose merged folders put
  it under a locked folder (`lock_wins`). Which folders count is decided by
  the merged membership (`Merge.present`: a remove beats an add only if stamped
  after it: `in_folder_of_add`).
- The stronger reading "shown ⇒ every locked folder above any of its folders
  is open" is **false**: `two_locks_counterexample` (an item in two locked
  folders is shown with the key of the id-smaller one), `nested_counterexample`
  (nearest lock wins over an outer one), `cycle_unlocks_example` (a folder
  lifted by the cycle rule leaves its locked parent). It holds when all locks
  above the item have one key (`shown_single_lock`).

## Re-seal (V2)

- `fires_iff`: `Access::Reseal` exactly when every sibling is readable, the
  computed key is open, and some sibling's key differs from it.
- `reseal_quiet`: the output (siblings all sealed with the computed key) does
  not fire; `merge_nil`: its plaintext is the merged one, so the computed key
  is unchanged.
- `one_round_not_enough`: two devices that computed different keys (different
  trees) leave siblings that fire again: "one re-seal" holds per device
  and state, not system-wide.
- `reseal_bound`: system-wide, over the store model with any number of
  devices: every re-seal supersedes a live stale sibling at its device, which
  never comes back there; so the number of re-seals is at most
  `μ = Σ_devices |stale siblings not yet superseded there|`
  `≤ |devices| · |stale siblings|`.

## Nothing becomes unreadable (V3)

- `vault_held`: a vault record (written once, never deleted or replaced) is
  held by every replica whose vector covers it.
- `vault_survives`: every version held anywhere, sealed with `k`, comes with
  vault record `k` in the same replica, in every execution (any lock, change,
  unlock or folder deletion concurrent with any writes).
- `never_broken`, `old_password_opens`: such an item is never `broken`, and a
  device knowing the password set with `k` can open the version.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Vault

/-- What a device can open: anything sealed with the library key; a version
sealed with vault key `k` iff it holds vault record `k` and knows its password. -/
def CanOpen {κ : Type} (holds knows : κ → Prop) : Option κ → Prop
  | none => True
  | some k => holds k ∧ knows k

/-! ## The tree as `vault_of` walks it -/

section Classify
variable {F κ : Type} [LinearOrder F] [DecidableEq κ]

/-- The shown tree: parents after the tree rules, and the merged `lock` field. -/
structure TreeView (F κ : Type) where
  up : F → Option F
  lock : F → Option κ

/-- The nearest locked folder at or above `f`, walking at most `n` folders
(`Tree::vault_of`'s inner loop; with `n` ≥ the number of folders it is the
loop itself: `Tree.reaches_top`). -/
def nearest (t : TreeView F κ) : ℕ → F → Option F
  | 0, _ => none
  | n + 1, f =>
    if (t.lock f).isSome then some f
    else match t.up f with
      | none => none
      | some g => nearest t n g

/-- `f` and the folders above it (at most `n`). -/
def chain (t : TreeView F κ) : ℕ → F → List F
  | 0, _ => []
  | n + 1, f => f :: match t.up f with
      | none => []
      | some g => chain t n g

/-- `Tree::vault_of`: the first folder (in id order) with a locked folder at or
above it gives the locked folder. `mem` is the merged, existing membership,
sorted. -/
def vaultOf (t : TreeView F κ) (n : ℕ) (mem : List F) : Option F := mem.findSome? (nearest t n)

/-- `Tree::key_of`. -/
def keyOf (t : TreeView F κ) (n : ℕ) (mem : List F) : Option κ := (vaultOf t n mem).bind t.lock

/-- Where `view` puts an item. `shown r`: in `items`, with `r = some key` if
it is also in `reseal`. -/
inductive Place (κ : Type)
  | hidden
  | needsKey
  | broken
  | shown (reseal : Option (Option κ))
  deriving DecidableEq

/-- The sibling keys not opened (`missing_keys`). -/
def missing (opn : Finset κ) (vers : List (Option κ)) : List κ :=
  (vers.filterMap id).filter (fun k => decide (k ∉ opn))

/-- `view`'s item branch with `access`. -/
def classify (vers : List (Option κ)) (vaults current opn : Finset κ) (key : Option κ) : Place κ :=
  if (missing opn vers).isEmpty then
    if key.all (fun k => decide (k ∈ opn)) then
      .shown (if vers.all (fun v => decide (v = key)) then none else some key)
    else .hidden
  else if (missing opn vers).any (fun k => decide (k ∉ vaults)) then .broken
  else if (missing opn vers).any (fun k => decide (k ∈ current)) then .hidden
  else .needsKey

theorem mem_missing {opn : Finset κ} {vers : List (Option κ)} {k : κ} :
    k ∈ missing opn vers ↔ some k ∈ vers ∧ k ∉ opn := by
  simp [missing]

theorem missing_nil {opn : Finset κ} {vers : List (Option κ)} :
    (missing opn vers).isEmpty ↔ ∀ k, some k ∈ vers → k ∈ opn := by
  rw [List.isEmpty_iff, List.eq_nil_iff_forall_not_mem]
  constructor
  · intro h k hk; by_contra hko; exact h k (mem_missing.2 ⟨hk, hko⟩)
  · intro h k hk; exact (mem_missing.1 hk).2 (h k (mem_missing.1 hk).1)

/-- **V1.** A shown item has every sibling's key and its computed key opened. -/
theorem shown_keys_open {vers : List (Option κ)} {vaults current opn : Finset κ} {key : Option κ}
    {r : Option (Option κ)} (h : classify vers vaults current opn key = .shown r) :
    (∀ k, some k ∈ vers → k ∈ opn) ∧ (∀ k, key = some k → k ∈ opn) := by
  unfold classify at h
  by_cases hm : (missing opn vers).isEmpty
  · simp only [hm, ↓reduceIte] at h
    by_cases hk : key.all (fun k => decide (k ∈ opn))
    · refine ⟨missing_nil.1 hm, fun k hkey => ?_⟩
      subst hkey; simpa using hk
    · rw [ite_eq_right_of_eq_false _ _ (eq_false hk)] at h; exact absurd h (by simp)
  · rw [ite_eq_right_of_eq_false _ _ (eq_false hm)] at h
    split at h
    · exact absurd h (by simp)
    · split at h <;> exact absurd h (by simp)

/-- The lock wins: an item whose computed key is not open is not shown, even if
every sibling is sealed with the library key. -/
theorem lock_wins {vers : List (Option κ)} {vaults current opn : Finset κ} {t : TreeView F κ}
    {n : ℕ} {mem : List F} {k : κ} (hk : keyOf t n mem = some k) (hko : k ∉ opn) :
    ∀ r, classify vers vaults current opn (keyOf t n mem) ≠ .shown r :=
  fun _ h => hko ((shown_keys_open h).2 k hk)

/-- The lock wins over a sibling sealed with the library key: one sibling
sealed with an unopened key hides the item. -/
theorem sealed_sibling_hides {vers : List (Option κ)} {vaults current opn : Finset κ}
    {key : Option κ} {k : κ} (hk : some k ∈ vers) (hko : k ∉ opn) :
    ∀ r, classify vers vaults current opn key ≠ .shown r :=
  fun _ h => hko ((shown_keys_open h).1 k hk)

/-! ### Which folders count: the merged membership -/

section Membership
variable {K V S : Type} [LinearOrder S] [OrderBot S]

/-- A folder membership added by some sibling and removed by none later is in
the merged membership, whichever siblings are sealed with which key. -/
theorem in_folder_of_add {d : Merge.Doc K F V S} {xs : List (Merge.Doc K F V S)} {e : F}
    {n : Merge.Doc K F V S} (hn : n ∈ d :: xs) (hadd : ⊥ < n.add e)
    (hrem : ∀ z ∈ d :: xs, z.rem e ≤ n.add e) : Merge.present (Merge.merge d xs) e := by
  rw [Merge.present_iff]
  have ha : n.add e ≤ Merge.top (·.add e) d xs := Merge.top_ge (·.add e) d xs hn
  refine ⟨lt_of_lt_of_le hadd ha, ?_⟩
  obtain ⟨z, hz, hzr⟩ := Merge.top_mem (·.rem e) d xs
  rw [← hzr]
  exact le_trans (hrem z hz) ha

end Membership

/-! ### Locks above an item -/

theorem nearest_spec {t : TreeView F κ} {n : ℕ} {f L : F} (h : nearest t n f = some L) :
    L ∈ chain t n f ∧ (t.lock L).isSome := by
  induction n generalizing f with
  | zero => simp [nearest] at h
  | succ n ih =>
    unfold nearest at h
    split at h
    · cases h; exact ⟨by simp [chain], ‹_›⟩
    · split at h
      · exact absurd h (by simp)
      · rename_i g hg
        obtain ⟨h1, h2⟩ := ih h
        refine ⟨?_, h2⟩
        simp only [chain, hg]
        exact List.mem_cons_of_mem _ h1

theorem nearest_exists {t : TreeView F κ} {n : ℕ} {f L : F} (hL : L ∈ chain t n f)
    (hl : (t.lock L).isSome) : ∃ L', nearest t n f = some L' := by
  induction n generalizing f with
  | zero => simp [chain] at hL
  | succ n ih =>
    unfold nearest
    by_cases hf : (t.lock f).isSome
    · exact ⟨f, by simp [hf]⟩
    · simp only [hf, Bool.false_eq_true, ite_false]
      simp only [chain] at hL
      rcases List.mem_cons.1 hL with rfl | hL
      · exact absurd hl hf
      · split
        · rename_i hu; simp [hu] at hL
        · rename_i g hu; simp only [hu] at hL; exact ih hL

theorem findSome_some {α β : Type} {f : α → Option β} {l : List α} {b : β}
    (h : l.findSome? f = some b) : ∃ a ∈ l, f a = some b := by
  induction l with
  | nil => simp at h
  | cons a l ih =>
    simp only [List.findSome?] at h
    split at h
    · rename_i b' hb; cases h; exact ⟨a, List.mem_cons_self .., hb⟩
    · obtain ⟨a', ha', hb⟩ := ih h; exact ⟨a', List.mem_cons_of_mem _ ha', hb⟩

theorem findSome_exists {α β : Type} {f : α → Option β} {l : List α} {a : α} {b : β}
    (ha : a ∈ l) (hb : f a = some b) : ∃ b', l.findSome? f = some b' := by
  induction l with
  | nil => simp at ha
  | cons x l ih =>
    simp only [List.findSome?]
    split
    · exact ⟨_, rfl⟩
    · rename_i hx
      rcases List.mem_cons.1 ha with rfl | ha
      · rw [hb] at hx; exact absurd hx (by simp)
      · exact ih ha

/-- `L` is a locked folder at or above one of the item's folders. -/
def LockedAbove (t : TreeView F κ) (n : ℕ) (mem : List F) (L : F) : Prop :=
  ∃ f ∈ mem, L ∈ chain t n f ∧ (t.lock L).isSome

/-- The strong reading of V1 holds when all locks above the item agree. -/
theorem shown_single_lock {t : TreeView F κ} {n : ℕ} {mem : List F}
    {vers : List (Option κ)} {vaults current opn : Finset κ} {r : Option (Option κ)}
    (hsingle : ∀ L L', LockedAbove t n mem L → LockedAbove t n mem L' → t.lock L = t.lock L')
    (h : classify vers vaults current opn (keyOf t n mem) = .shown r) :
    ∀ L, LockedAbove t n mem L → ∀ k, t.lock L = some k → k ∈ opn := by
  intro L hL k hk
  obtain ⟨f, hf, hLc, hl⟩ := hL
  obtain ⟨L', hL'⟩ := nearest_exists hLc hl
  obtain ⟨V, hV⟩ := findSome_exists (f := nearest t n) hf hL'
  obtain ⟨g, hg, hgV⟩ := findSome_some hV
  obtain ⟨hVc, hVl⟩ := nearest_spec hgV
  have hkey : keyOf t n mem = t.lock V := by simp [keyOf, vaultOf, hV]
  have heq := hsingle L V ⟨f, hf, hLc, hl⟩ ⟨g, hg, hVc, hVl⟩
  exact (shown_keys_open h).2 k (by rw [hkey, ← heq, hk])

/-! ### The stronger reading fails -/

/-- Two top-level folders, `1` locked with key `10`, `2` locked with key `20`. -/
def twoLocks : TreeView ℕ ℕ := ⟨fun _ => none, fun f => if f = 1 then some 10 else if f = 2 then some 20 else none⟩

/-- An item in folders 1 and 2, sealed with key 10, is shown to a device that
opened only key 10, although folder 2 is locked with key 20. -/
theorem two_locks_counterexample :
    keyOf twoLocks 3 [1, 2] = some 10 ∧
    classify [some 10] {10, 20} {10, 20} {10} (keyOf twoLocks 3 [1, 2]) = .shown none ∧
    twoLocks.lock 2 = some 20 ∧ (20 : ℕ) ∉ ({10} : Finset ℕ) := by
  refine ⟨rfl, ?_, rfl, by decide⟩
  decide

/-- Folder 2 inside folder 1; both locked (keys 10 and 20). -/
def nested : TreeView ℕ ℕ := ⟨fun f => if f = 2 then some 1 else none,
  fun f => if f = 1 then some 10 else if f = 2 then some 20 else none⟩

/-- An item in the inner folder is shown with the inner key alone. -/
theorem nested_counterexample :
    keyOf nested 3 [2] = some 20 ∧
    classify [some 20] {10, 20} {10, 20} {20} (keyOf nested 3 [2]) = .shown none ∧
    LockedAbove nested 3 [2] 1 ∧ (10 : ℕ) ∉ ({20} : Finset ℕ) := by
  refine ⟨rfl, ?_, ⟨2, by simp, by decide, rfl⟩, by decide⟩
  decide

end Classify

/-! ### The cycle rule and locks -/

section Cycle
variable {F κ S : Type} [LinearOrder F] [LinearOrder S] [DecidableEq κ]

/-- The tree view of a folder set (`Tree::build`) with the merged locks. -/
noncomputable def ofTree (T : Tree.Input F S) (lock : F → Option κ) : TreeView F κ :=
  ⟨Tree.tree T, lock⟩

/-- A folder lifted by the cycle rule no longer has the locks of its stored
ancestors. -/
theorem lifted_escapes {T : Tree.Input F S} {lock : F → Option κ} {f : F} (hf : Tree.Lifted T f)
    (hl : lock f = none) (n : ℕ) : nearest (ofTree T lock) n f = none := by
  cases n with
  | zero => rfl
  | succ n =>
    have ht : Tree.tree T f = none := by unfold Tree.tree; simp [hf]
    simp [nearest, ofTree, hl, ht]

/-- Folder 1 (locked, key 10) and folder 2, moved into each other on two
devices: 2 under 1 (stamp 5), 1 under 2 (stamp 3). The later move is undone. -/
def cyc : Tree.Input ℕ ℕ := ⟨{1, 2}, fun f => if f = 1 then some 2 else if f = 2 then some 1 else none,
  fun f => if f = 2 then 5 else 3⟩

theorem cyc_lifted : Tree.Lifted cyc 2 := by
  have hc : Tree.iter (Tree.eff cyc) 2 2 = some 2 := by decide
  refine ⟨⟨2, by decide, hc⟩, fun y hy => ?_⟩
  obtain ⟨i, hi, hiy⟩ := Tree.orbit_lt (by decide) hc hy
  rcases (by omega : i = 0 ∨ i = 1) with rfl | rfl
  · cases hiy; exact le_refl _
  · have : Tree.iter (Tree.eff cyc) 1 2 = some 1 := by decide
    rw [this] at hiy; cases hiy; decide

/-- The device that moved folder 2 into locked folder 1 had sealed 2's items
with key 10. After the merge, folder 2 is at the top, unlocked: a device with
key 10 re-seals the item with the library key, and every device then shows it. -/
theorem cycle_unlocks_example (n : ℕ) :
    keyOf (ofTree cyc (fun f => if f = 1 then some (10 : ℕ) else none)) n [2] = none ∧
    classify [some 10] {10} {10} {10} (none : Option ℕ) = .shown (some none) := by
  refine ⟨?_, by decide⟩
  have h := lifted_escapes (κ := ℕ) (lock := fun f => if f = 1 then some 10 else none) cyc_lifted
    (by decide) n
  unfold keyOf vaultOf
  simp only [List.findSome?, h]
  rfl

end Cycle

/-! ## Re-seal (V2) -/

section Reseal
variable {κ : Type} [DecidableEq κ]

/-- `Access::Reseal` fires exactly when every sibling is readable, the computed
key is open (or the library key), and some sibling has another key. -/
theorem fires_iff {vers : List (Option κ)} {vaults current opn : Finset κ} {key k' : Option κ} :
    classify vers vaults current opn key = .shown (some k') ↔
      (∀ k, some k ∈ vers → k ∈ opn) ∧ (∀ k, key = some k → k ∈ opn) ∧
      (∃ v ∈ vers, v ≠ key) ∧ k' = key := by
  constructor
  · intro h
    obtain ⟨h1, h2⟩ := shown_keys_open h
    refine ⟨h1, h2, ?_⟩
    unfold classify at h
    simp only [missing_nil.2 h1, ↓reduceIte] at h
    split at h
    · split at h
      · exact absurd h (by simp)
      · rename_i hall
        cases h
        refine ⟨?_, rfl⟩
        by_contra hno
        push Not at hno
        exact hall (List.all_eq_true.2 (fun v hv => by simp [hno v hv]))
    · exact absurd h (by simp)
  · rintro ⟨h1, h2, ⟨v, hv, hne⟩, hk'⟩
    rw [hk']
    have hm := missing_nil.2 h1
    have hk : key.all (fun k => decide (k ∈ opn)) = true := by
      cases key with
      | none => rfl
      | some k => simpa using h2 k rfl
    have hall : vers.all (fun w => decide (w = key)) = false := by
      rw [Bool.eq_false_iff]
      intro hall
      exact hne (by simpa using List.all_eq_true.1 hall v hv)
    unfold classify
    simp only [hm, hk, hall, Bool.false_eq_true, ↓reduceIte]

/-- The re-seal's output (every sibling sealed with the computed key) does not
fire again. -/
theorem reseal_quiet {vers : List (Option κ)} {vaults current opn : Finset κ} {key : Option κ}
    (hopen : ∀ k, key = some k → k ∈ opn) (hall : ∀ v ∈ vers, v = key) :
    classify vers vaults current opn key = .shown none := by
  have h1 : ∀ k, some k ∈ vers → k ∈ opn := fun k hk => hopen k (hall _ hk).symm
  have hm := missing_nil.2 h1
  have hk : key.all (fun k => decide (k ∈ opn)) = true := by
    cases key with
    | none => rfl
    | some k => simpa using hopen k rfl
  have ha : vers.all (fun w => decide (w = key)) = true :=
    List.all_eq_true.2 (fun v hv => by simp [hall v hv])
  unfold classify
  simp only [hm, hk, ha, ↓reduceIte]

/-- Two devices with different trees re-sealed with keys 1 and 2: the joined
siblings fire once more (at a device that computes key 2). -/
theorem one_round_not_enough :
    classify [some (1 : ℕ), some 2] ∅ ∅ {1, 2} (some 2) = .shown (some (some 2)) := by decide

end Reseal

section ResealDoc
variable {K E V S : Type} [LinearOrder S]

/-- The re-sealed plaintext is the merged one: merging it alone changes
nothing, so its membership, and with the same tree its key, are unchanged
(with other siblings: `Merge.merge_collapse`). -/
theorem merge_nil (m : Merge.Doc K E V S) : Merge.merge m [] = m := by
  ext k <;> rfl

end ResealDoc

/-! ## The store: re-seals are bounded (V2), vault records survive (V3) -/

section Store
variable {Dev Rec : Type} [DecidableEq Dev] {ev : Dot Dev → Event Dev Rec}

/-- No write had seen itself. -/
theorem Reach.not_self {s : State Dev} (hs : Reach ev s) :
    ∀ d, cov s.V d → ¬ cov (ev d).ctx d := by
  induction hs with
  | init => intro d hd; exact absurd hd (not_cov_zero d)
  | @commit s i r p _ hev ih =>
    intro d hd
    rcases cov_update.1 hd with hd | rfl
    · exact ih d hd
    · rw [hev]; unfold cov; simp
  | prune _ _ ih => exact ih
  | delta _ _ _ _ iha ihb =>
    intro d hd
    rcases cov_join.1 hd with hd | hd
    · exact iha d hd
    · exact ihb d hd
  | full _ _ iha ihb =>
    intro d hd
    rcases cov_join.1 hd with hd | hd
    · exact iha d hd
    · exact ihb d hd

variable (ev) in
/-- `d` was superseded at a replica: it has seen a write to the same record
that had seen `d`. -/
def Gone (s : State Dev) (d : Dot Dev) : Prop := ∃ h, cov s.V h ∧ Sup ev d h

theorem gone_mono {s t : State Dev} {d : Dot Dev} (hV : vle s.V t.V) (h : Gone ev s d) :
    Gone ev t d := by
  obtain ⟨h, hc, hs⟩ := h
  exact ⟨h, cov_mono hV hc, hs⟩

theorem live_not_gone {s : State Dev} (hs : Reach ev s) {d : Dot Dev} (hd : d ∈ s.vers) :
    ¬ Gone ev s d := by
  rw [hs.vers_eq] at hd
  rintro ⟨h, hc, hsup⟩
  exact hd.2.2 h hc hsup

/-- A put of record `r` supersedes, at its writer, every version of `r` it held. -/
theorem commit_gone {s : State Dev} (hs : Reach ev s) {i : Dev} {r : Rec} {p : Bool}
    (hev : ev ⟨i, s.V i⟩ = ⟨r, p, s.V⟩) {d : Dot Dev} (hd : d ∈ s.vers) (hr : (ev d).rid = r) :
    Gone ev (commit ev s i r p) d := by
  refine ⟨⟨i, s.V i⟩, cov_update.2 (Or.inr rfl), ?_, ?_⟩
  · rw [hev, hr]
  · rw [hev]; exact hs.inv.vers_cov hd

/-! ### A system of devices -/

/-- Every device's replica. -/
abbrev Sys (Dev : Type) := Dev → State Dev

variable (ev) in
/-- One step of the system (devices `devs`); `true` marks a re-seal of record
`x`: a put of `x` at a device holding a live sibling from the stale set `S`
(siblings sealed with another key than the one it computes). -/
inductive Step (devs : Finset Dev) (x : Rec) (S : Finset (Dot Dev)) : Sys Dev → Sys Dev → Bool → Prop
  | commit {σ : Sys Dev} {i : Dev} {r : Rec} {p : Bool} : i ∈ devs →
      ev ⟨i, (σ i).V i⟩ = ⟨r, p, (σ i).V⟩ →
      Step devs x S σ (Function.update σ i (commit ev (σ i) i r p)) false
  | reseal {σ : Sys Dev} {i : Dev} {d : Dot Dev} : i ∈ devs →
      ev ⟨i, (σ i).V i⟩ = ⟨x, true, (σ i).V⟩ → d ∈ S → d ∈ (σ i).vers → (ev d).rid = x →
      Step devs x S σ (Function.update σ i (commit ev (σ i) i x true)) true
  | prune {σ : Sys Dev} {i : Dev} {t : Dot Dev} : i ∈ devs → t ∈ (σ i).tombs →
      Step devs x S σ (Function.update σ i (prune (σ i) t)) false
  | delta {σ : Sys Dev} {i j : Dev} {f : VC Dev} : i ∈ devs → j ∈ devs →
      vle f (σ i).V → vle (σ j).H f →
      Step devs x S σ (Function.update σ i (delta ev (σ i) (σ j) f)) false
  | full {σ : Sys Dev} {i j : Dev} : i ∈ devs → j ∈ devs →
      Step devs x S σ (Function.update σ i (full ev (σ i) (σ j))) false

variable (ev) in
/-- Runs, counting re-seals. -/
inductive Steps (devs : Finset Dev) (x : Rec) (S : Finset (Dot Dev)) : Sys Dev → Sys Dev → ℕ → Prop
  | refl (σ : Sys Dev) : Steps devs x S σ σ 0
  | tail {σ τ τ' : Sys Dev} {k : ℕ} {b : Bool} :
      Steps devs x S σ τ k → Step ev devs x S τ τ' b → Steps devs x S σ τ' (k + if b then 1 else 0)

variable (ev) in
open Classical in
/-- The measure: per device, the stale siblings it has not superseded yet. -/
noncomputable def mu (devs : Finset Dev) (S : Finset (Dot Dev)) (σ : Sys Dev) : ℕ :=
  ∑ i ∈ devs, (S.filter (fun d => ¬ Gone ev (σ i) d)).card

theorem Step.reach {devs : Finset Dev} {x : Rec} {S : Finset (Dot Dev)} {σ τ : Sys Dev} {b : Bool}
    (h : Step ev devs x S σ τ b) (hσ : ∀ i, Reach ev (σ i)) : ∀ i, Reach ev (τ i) := by
  intro k
  cases h with
  | @commit i r p _ hev =>
    by_cases hk : k = i
    · subst hk; simp only [Function.update_self]; exact Reach.commit (hσ k) hev
    · simp only [Function.update_of_ne hk]; exact hσ k
  | @reseal i d _ hev _ _ _ =>
    by_cases hk : k = i
    · subst hk; simp only [Function.update_self]; exact Reach.commit (hσ k) hev
    · simp only [Function.update_of_ne hk]; exact hσ k
  | @prune i t _ ht =>
    by_cases hk : k = i
    · subst hk; simp only [Function.update_self]; exact Reach.prune (hσ k) ht
    · simp only [Function.update_of_ne hk]; exact hσ k
  | @delta i j f _ _ hf hH =>
    by_cases hk : k = i
    · subst hk; simp only [Function.update_self]; exact Reach.delta (hσ k) (hσ j) hf hH
    · simp only [Function.update_of_ne hk]; exact hσ k
  | @full i j _ _ =>
    by_cases hk : k = i
    · subst hk; simp only [Function.update_self]; exact Reach.full (hσ k) (hσ j)
    · simp only [Function.update_of_ne hk]; exact hσ k

theorem Steps.reach {devs : Finset Dev} {x : Rec} {S : Finset (Dot Dev)} {σ τ : Sys Dev} {k : ℕ}
    (h : Steps ev devs x S σ τ k) (hσ : ∀ i, Reach ev (σ i)) : ∀ i, Reach ev (τ i) := by
  induction h with
  | refl => exact hσ
  | tail _ hs ih => exact hs.reach ih

/-- Vectors only grow. -/
theorem Step.vle {devs : Finset Dev} {x : Rec} {S : Finset (Dot Dev)} {σ τ : Sys Dev} {b : Bool}
    (h : Step ev devs x S σ τ b) : ∀ i, SyncModel.vle (σ i).V (τ i).V := by
  intro k
  cases h with
  | @commit i r p _ _ =>
    by_cases hk : k = i
    · subst hk; simp only [Function.update_self]; exact vle_update _ _
    · simp only [Function.update_of_ne hk]; exact vle_refl _
  | @reseal i d _ _ _ _ _ =>
    by_cases hk : k = i
    · subst hk; simp only [Function.update_self]; exact vle_update _ _
    · simp only [Function.update_of_ne hk]; exact vle_refl _
  | @prune i t _ _ =>
    by_cases hk : k = i
    · subst hk; simp only [Function.update_self]; exact vle_refl _
    · simp only [Function.update_of_ne hk]; exact vle_refl _
  | @delta i j f _ _ _ _ =>
    by_cases hk : k = i
    · subst hk; simp only [Function.update_self]; exact vle_join_left _ _
    · simp only [Function.update_of_ne hk]; exact vle_refl _
  | @full i j _ _ =>
    by_cases hk : k = i
    · subst hk; simp only [Function.update_self]; exact vle_join_left _ _
    · simp only [Function.update_of_ne hk]; exact vle_refl _

open Classical in
/-- Each step lowers the measure by one if it is a re-seal, and never raises it. -/
theorem Step.mu_le {devs : Finset Dev} {x : Rec} {S : Finset (Dot Dev)} {σ τ : Sys Dev} {b : Bool}
    (h : Step ev devs x S σ τ b) (hσ : ∀ i, Reach ev (σ i)) :
    mu ev devs S τ + (if b then 1 else 0) ≤ mu ev devs S σ := by
  have hsub : ∀ i, S.filter (fun d => ¬ Gone ev (τ i) d) ⊆ S.filter (fun d => ¬ Gone ev (σ i) d) := by
    intro i d hd
    simp only [Finset.mem_filter] at hd ⊢
    exact ⟨hd.1, fun hg => hd.2 (gone_mono (h.vle i) hg)⟩
  have hle : ∀ i ∈ devs, (S.filter (fun d => ¬ Gone ev (τ i) d)).card ≤
      (S.filter (fun d => ¬ Gone ev (σ i) d)).card := fun i _ => Finset.card_le_card (hsub i)
  cases h with
  | @reseal i d hi hev hdS hdv hdr =>
    have hlt : (S.filter (fun d => ¬ Gone ev ((Function.update σ i (SyncModel.commit ev (σ i) i x true)) i) d)).card <
        (S.filter (fun d => ¬ Gone ev (σ i) d)).card := by
      apply Finset.card_lt_card
      refine ⟨hsub i, fun hall => ?_⟩
      have hd : d ∈ S.filter (fun d => ¬ Gone ev (σ i) d) := by
        simp only [Finset.mem_filter]; exact ⟨hdS, live_not_gone (hσ i) hdv⟩
      have := hall hd
      simp only [Finset.mem_filter, Function.update_self] at this
      exact this.2 (commit_gone (hσ i) hev hdv hdr)
    have := Finset.sum_lt_sum hle ⟨i, hi, hlt⟩
    simp only [mu, ite_true]
    omega
  | commit _ _ =>
    simp only [mu, Bool.false_eq_true, ite_false, Nat.add_zero]
    exact Finset.sum_le_sum hle
  | prune _ _ =>
    simp only [mu, Bool.false_eq_true, ite_false, Nat.add_zero]
    exact Finset.sum_le_sum hle
  | delta _ _ _ _ =>
    simp only [mu, Bool.false_eq_true, ite_false, Nat.add_zero]
    exact Finset.sum_le_sum hle
  | full _ _ =>
    simp only [mu, Bool.false_eq_true, ite_false, Nat.add_zero]
    exact Finset.sum_le_sum hle

/-- **V2 (termination).** In any run of any number of devices (commits, deltas,
full reconciles, pruning, in any order), the re-seals of a record together
with the measure at the end are at most the measure at the start. -/
theorem reseal_bound {devs : Finset Dev} {x : Rec} {S : Finset (Dot Dev)} {σ τ : Sys Dev} {k : ℕ}
    (h : Steps ev devs x S σ τ k) (hσ : ∀ i, Reach ev (σ i)) :
    k + mu ev devs S τ ≤ mu ev devs S σ := by
  induction h with
  | refl => simp
  | tail hs hst ih =>
    have := hst.mu_le (hs.reach hσ)
    omega

open Classical in
theorem mu_le_card (devs : Finset Dev) (S : Finset (Dot Dev)) (σ : Sys Dev) :
    mu ev devs S σ ≤ devs.card * S.card := by
  unfold mu
  calc ∑ i ∈ devs, (S.filter (fun d => ¬ Gone ev (σ i) d)).card
      ≤ ∑ _i ∈ devs, S.card := Finset.sum_le_sum (fun i _ => Finset.card_filter_le _ _)
    _ = devs.card * S.card := by simp

/-- At most `|devices| · |stale siblings|` re-seals, whatever the interleaving. -/
theorem reseal_count_le {devs : Finset Dev} {x : Rec} {S : Finset (Dot Dev)} {σ τ : Sys Dev} {k : ℕ}
    (h : Steps ev devs x S σ τ k) (hσ : ∀ i, Reach ev (σ i)) : k ≤ devs.card * S.card :=
  le_trans (le_trans (Nat.le_add_right _ _) (reseal_bound h hσ)) (mu_le_card devs S σ)

/-! ### Vault records (V3) -/

variable {κ : Type}

/-- The vault rules of the code: vault record `k` is the one put `vdot k`
(`Error::Immutable`: never replaced or deleted, ids fresh), and a version is
sealed with `k` only by a writer that held record `k` (`Error::UnknownKey`,
checked in `Replica::commit`; a vault written in the same commit comes first). -/
structure VaultRules (ev : Dot Dev → Event Dev Rec) (vdot : κ → Dot Dev) (vrec : κ → Rec)
    (sealOf : Dot Dev → Option κ) : Prop where
  isRec : ∀ k, (ev (vdot k)).rid = vrec k
  isPut : ∀ k, (ev (vdot k)).put = true
  once : ∀ k d, (ev d).rid = vrec k → d = vdot k
  seen : ∀ d k, sealOf d = some k → cov (ev d).ctx (vdot k)

variable {vdot : κ → Dot Dev} {vrec : κ → Rec} {sealOf : Dot Dev → Option κ}

/-- A vault record is held by every replica that has seen it: nothing can
supersede it. -/
theorem vault_held (hv : VaultRules ev vdot vrec sealOf) {s : State Dev} (hs : Reach ev s) {k : κ}
    (hc : cov s.V (vdot k)) : vdot k ∈ s.vers := by
  rw [hs.vers_eq]
  refine ⟨hc, hv.isPut k, fun h hh hsup => ?_⟩
  have hhk : h = vdot k := hv.once k h (hsup.1.trans (hv.isRec k))
  subst hhk
  exact Reach.not_self hs _ hh hsup.2

/-- **V3.** In every execution, every replica holding a version sealed with
`k` holds vault record `k`. -/
theorem vault_survives (hv : VaultRules ev vdot vrec sealOf) {s : State Dev} (hs : Reach ev s)
    {x : Dot Dev} (hx : x ∈ s.vers) {k : κ} (hk : sealOf x = some k) : vdot k ∈ s.vers :=
  vault_held hv hs (cov_mono (hs.inv.closed x (hs.inv.vers_cov hx)) (hv.seen x k hk))

/-- So whoever knows the password set with `k` can open the version. -/
theorem old_password_opens (hv : VaultRules ev vdot vrec sealOf) {s : State Dev} (hs : Reach ev s)
    {x : Dot Dev} (hx : x ∈ s.vers) (knows : κ → Prop) (hknow : ∀ k, sealOf x = some k → knows k) :
    CanOpen (fun k => vdot k ∈ s.vers) knows (sealOf x) := by
  cases hk : sealOf x with
  | none => trivial
  | some k => exact ⟨vault_survives hv hs hx hk, hknow k hk⟩

/-- An item whose siblings are versions held by a replica is never `broken`:
hidden, needs an old key, or shown. -/
theorem never_broken [DecidableEq κ] (hv : VaultRules ev vdot vrec sealOf) {s : State Dev}
    (hs : Reach ev s) {vers : List (Option κ)} (hvers : ∀ k, some k ∈ vers → ∃ x ∈ s.vers, sealOf x = some k)
    {vaults current opn : Finset κ} (hvaults : ∀ k, vdot k ∈ s.vers → k ∈ vaults) (key : Option κ) :
    classify vers vaults current opn key ≠ .broken := by
  intro h
  unfold classify at h
  split at h
  · split at h <;> exact absurd h (by simp)
  · split at h
    · rename_i hb
      obtain ⟨k, hk, hkv⟩ := List.any_eq_true.1 hb
      obtain ⟨x, hx, hxk⟩ := hvers k (mem_missing.1 hk).1
      exact (by simpa using hkv : k ∉ vaults) (hvaults k (vault_survives hv hs hx hxk))
    · split at h <;> exact absurd h (by simp)

end Store

end SyncModel.Vault
