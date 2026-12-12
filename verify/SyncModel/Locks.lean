import Mathlib.Data.Fintype.Card
import Mathlib.Data.List.Nodup
import Mathlib.Logic.Relation
import Mathlib.Tactic

/-!
# V1 in its strong form: every lock above must be open (`Tree::above`, `locks_of`, `access`)

After VERIFY_FINDINGS C1–C3 the code decides visibility by the *stored*
parents (`raw_parent`), not the shown tree, and requires every locked folder
above an item to be open. `Tree::above` walks up from each of the item's
folders (sorted), stopping a walk at a folder already seen (so cycles and
shared ancestors are visited once); `locks_of` collects their passwords;
`access` hides the item if one of them is not open.

`climb` and `above` are that traversal (with fuel, which `above_spec` shows
is enough). Results:
- `above_spec`: the traversal returns exactly the folders reachable from the
  item's folders by stored parents (reflexive-transitive), whatever the
  cycles — the link between the declarative "above" and the loop.
- `v1_strong`: a folder locked with key `k` above any of an item's folders
  hides the item on a device that has not opened `k`, however the folders
  were moved concurrently (cycles included: the cycle rule lifts a folder on
  screen only). This is V1 with "every locked folder above", which the old
  `Vault.lean` refuted for the old rule (`two_locks_counterexample`,
  `nested_counterexample`, `cycle_unlocks_example`).
-/

namespace SyncModel.Locks

variable {F : Type} [DecidableEq F] [Fintype F] (par : F → Option F)

/-- One walk upwards from `c`, appending unseen folders to `out`. -/
def climb : Nat → Option F → List F → List F
  | 0, _, out => out
  | _ + 1, none, out => out
  | n + 1, some f, out => if f ∈ out then out else climb n (par f) (out ++ [f])

/-- `Tree::above`: walk up from each folder in turn, sharing what was seen. -/
def above (fs : List F) : List F :=
  fs.foldl (fun out f => climb par (Fintype.card F + 1) (some f) out) []

/-- One stored-parent step. -/
def Up (a b : F) : Prop := par a = some b

variable {par}

/-- Everything a walk adds is above where it started. -/
theorem climb_sound : ∀ (n : Nat) (c : Option F) (out : List F) (y : F),
    y ∈ climb par n c out → y ∈ out ∨ ∃ f, c = some f ∧ Relation.ReflTransGen (Up par) f y
  | 0, _, _, _, h => Or.inl h
  | _ + 1, none, _, _, h => Or.inl h
  | n + 1, some f, out, y, h => by
    simp only [climb] at h
    split at h
    · exact Or.inl h
    · rcases climb_sound n (par f) (out ++ [f]) y h with h | ⟨g, hg, hr⟩
      · rcases List.mem_append.1 h with h | h
        · exact Or.inl h
        · simp at h; subst h; exact Or.inr ⟨y, rfl, Relation.ReflTransGen.refl⟩
      · exact Or.inr ⟨f, rfl, Relation.ReflTransGen.head hg hr⟩

/-- Closed upwards, except possibly into the folder `c` the walk is at. -/
def Closed (out : List F) (c : Option F) : Prop :=
  ∀ y ∈ out, ∀ z, par y = some z → z ∈ out ∨ some z = c

/-- With enough fuel a walk ends closed, has added its start, and keeps `out`. -/
theorem climb_closed : ∀ (n : Nat) (f : F) (out : List F), out.Nodup →
    Fintype.card F < n + out.length → Closed (par := par) out (some f) →
      (∀ y ∈ climb par n (some f) out, ∀ z, par y = some z → z ∈ climb par n (some f) out) ∧
      f ∈ climb par n (some f) out ∧ (climb par n (some f) out).Nodup ∧
      ∀ y ∈ out, y ∈ climb par n (some f) out
  | 0, f, out, hnd, hn, _ => by
    have := hnd.length_le_card; omega
  | n + 1, f, out, hnd, hn, hcl => by
    simp only [climb]
    split
    · rename_i hf
      refine ⟨fun y hy z hz => ?_, hf, hnd, fun y hy => hy⟩
      rcases hcl y hy z hz with h | h
      · exact h
      · cases h; exact hf
    · rename_i hf
      have hnd' : (out ++ [f]).Nodup := by
        rw [List.nodup_append]; exact ⟨hnd, List.nodup_singleton _, fun a ha b hb hab => hf (by rw [List.mem_singleton] at hb; rw [← hb, ← hab]; exact ha)⟩
      cases hp : par f with
      | none =>
        cases n with
        | zero =>
          simp only [climb]
          refine ⟨fun y hy z hz => ?_, by simp, hnd', fun y hy => List.mem_append_left _ hy⟩
          rcases List.mem_append.1 hy with hy | hy
          · rcases hcl y hy z hz with h | h
            · exact List.mem_append_left _ h
            · cases h; simp
          · simp at hy; subst hy; rw [hp] at hz; cases hz
        | succ n =>
          simp only [climb]
          refine ⟨fun y hy z hz => ?_, by simp, hnd', fun y hy => List.mem_append_left _ hy⟩
          rcases List.mem_append.1 hy with hy | hy
          · rcases hcl y hy z hz with h | h
            · exact List.mem_append_left _ h
            · cases h; simp
          · simp at hy; subst hy; rw [hp] at hz; cases hz
      | some g =>
        have hcl' : Closed (par := par) (out ++ [f]) (some g) := by
          intro y hy z hz
          rcases List.mem_append.1 hy with hy | hy
          · rcases hcl y hy z hz with h | h
            · exact Or.inl (List.mem_append_left _ h)
            · cases h; exact Or.inl (by simp)
          · simp at hy; subst hy; rw [hp] at hz; exact Or.inr hz.symm
        obtain ⟨h1, _, h3, h4⟩ := climb_closed n g (out ++ [f]) hnd'
          (by simp only [List.length_append, List.length_singleton]; omega) hcl'
        exact ⟨h1, h4 f (by simp), h3, fun y hy => h4 y (List.mem_append_left _ hy)⟩

theorem above_closed (fs : List F) :
    (∀ y ∈ above par fs, ∀ z, par y = some z → z ∈ above par fs) ∧
      (∀ f ∈ fs, f ∈ above par fs) ∧ (above par fs).Nodup := by
  unfold above
  have key : ∀ (l : List F) (out : List F), out.Nodup →
      (∀ y ∈ out, ∀ z, par y = some z → z ∈ out) →
      let r := l.foldl (fun out f => climb par (Fintype.card F + 1) (some f) out) out
      (∀ y ∈ r, ∀ z, par y = some z → z ∈ r) ∧ (∀ f ∈ l, f ∈ r) ∧ r.Nodup ∧ ∀ y ∈ out, y ∈ r := by
    intro l
    induction l with
    | nil => intro out hnd hcl; exact ⟨hcl, by simp, hnd, fun _ h => h⟩
    | cons f l ih =>
      intro out hnd hcl
      simp only [List.foldl_cons]
      obtain ⟨c1, c2, c3, c4⟩ := climb_closed (par := par) (Fintype.card F + 1) f out hnd (by omega)
        (fun y hy z hz => Or.inl (hcl y hy z hz))
      obtain ⟨r1, r2, r3, r4⟩ := ih _ c3 c1
      refine ⟨r1, ?_, r3, fun y hy => r4 y (c4 y hy)⟩
      intro g hg
      rcases List.mem_cons.1 hg with rfl | hg
      · exact r4 _ c2
      · exact r2 g hg
  obtain ⟨h1, h2, h3, _⟩ := key fs [] List.nodup_nil (by simp)
  exact ⟨h1, h2, h3⟩

/-- **The traversal is the declarative "above".** -/
theorem above_spec (fs : List F) (y : F) :
    y ∈ above par fs ↔ ∃ f ∈ fs, Relation.ReflTransGen (Up par) f y := by
  constructor
  · intro hy
    unfold above at hy
    have key : ∀ (l : List F) (out : List F) (y : F),
        y ∈ l.foldl (fun out f => climb par (Fintype.card F + 1) (some f) out) out →
          y ∈ out ∨ ∃ f ∈ l, Relation.ReflTransGen (Up par) f y := by
      intro l
      induction l with
      | nil => intro out y h; exact Or.inl h
      | cons f l ih =>
        intro out y h
        simp only [List.foldl_cons] at h
        rcases ih _ y h with h | ⟨g, hg, hr⟩
        · rcases climb_sound _ _ _ y h with h | ⟨g, hg, hr⟩
          · exact Or.inl h
          · cases hg; exact Or.inr ⟨_, List.mem_cons_self .., hr⟩
        · exact Or.inr ⟨g, List.mem_cons_of_mem _ hg, hr⟩
    rcases key fs [] y hy with h | h
    · cases h
    · exact h
  · rintro ⟨f, hf, hr⟩
    obtain ⟨hcl, hfs, _⟩ := above_closed (par := par) fs
    induction hr with
    | refl => exact hfs f hf
    | tail _ hstep ih => exact hcl _ ih _ hstep

/-- `locks_of` and `access`: hidden iff some lock above is not open. -/
def Shown (lock : F → Option String) (opened : String → Prop) (fs : List F) : Prop :=
  ∀ g ∈ above par fs, ∀ k, lock g = some k → opened k

/-- **V1, strong form.** A folder locked with key `k` above (by stored parents,
any number of steps, cycles or not) one of an item's folders hides the item
on every device that has not opened `k`. -/
theorem v1_strong (lock : F → Option String) (opened : String → Prop) {fs : List F} {f g : F}
    (hf : f ∈ fs) (hup : Relation.ReflTransGen (Up par) f g) {k : String} (hk : lock g = some k)
    (hno : ¬ opened k) : ¬ Shown (par := par) lock opened fs :=
  fun h => hno (h g ((above_spec fs g).2 ⟨f, hf, hup⟩) k hk)

/-- And conversely the item is shown once every lock above is open. -/
theorem shown_iff (lock : F → Option String) (opened : String → Prop) (fs : List F) :
    Shown (par := par) lock opened fs ↔
      ∀ f ∈ fs, ∀ g, Relation.ReflTransGen (Up par) f g → ∀ k, lock g = some k → opened k := by
  constructor
  · intro h f hf g hg k hk; exact h g ((above_spec fs g).2 ⟨f, hf, hg⟩) k hk
  · intro h g hg k hk
    obtain ⟨f, hf, hr⟩ := (above_spec fs g).1 hg
    exact h f hf g hr k hk

end SyncModel.Locks
