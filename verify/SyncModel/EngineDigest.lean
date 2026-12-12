import SyncModel.Store
import Mathlib.Data.Fintype.Basic
import Mathlib.Data.Finset.Lattice.Fold

/-!
# Y4 with contents, and Y3: convergence along chains of meetings

**Y4.** `Store.lean` names versions by dots only; a dot names one write, so a
reachable replica's contents are a function of its dots. Here a replica's
versions are `(dot, content)` pairs and the checksum `dg` any function of
them. `finish_full` reports `Diverged` when, after a full reconcile, the
vector equals the listing's, the checksums differ and the version dots are
the same (`same_versions`): `Reports`.
- `Y4.sound`: a report means equal vectors and different version sets, and
  more: some dot is held on both sides with two different contents.
- `Y4.no_report_if_unique`: if both replicas are reachable and their contents
  agree with one content per dot (the uniqueness assumption, no damage),
  there is no report: so a report means uniqueness was violated or a replica
  was damaged.
- `Y4.detect`: conversely, with an injective checksum, equal vectors and
  different version sets always show different checksums (so `compare`
  asks for a repair). The real checksum (two 32-bit lanes of a sum of
  per-version hashes) is not injective: it misses any difference whose
  hashes sum to zero in both lanes.
- `Y4.again_drops`: the other branch (`again`). A healthy replica that takes
  in the listing of a replica that covers a version but lost it drops that
  version too: a version lost to damage on one side is deleted on the other.

**Y3.** `Chain.run` applies a list of meetings `(i, j)` ("`i` takes in `j`'s
state", `Store.sync`: a delta, or a full reconcile on `NeedFull`). `Flows ms
z x`: `z`'s state reaches `x` along a time-respecting path of meetings.
- `Chain.flows_vle`: `x` ends with at least everything `z` started with.
- `Chain.converge`: if every device's state reaches every device, all end
  with the same vector (the join of all) and the same versions, `live` of it.
-/

namespace SyncModel

namespace Y4
variable {Dev P D : Type}

/-- A replica's versions with their contents. -/
abbrev Cs (Dev P : Type) := Set (Dot Dev × P)

def dots (c : Cs Dev P) : Set (Dot Dev) := {d | ∃ p, (d, p) ∈ c}

/-- Within one replica a dot has one content (the replica's index by dot). -/
def Func (c : Cs Dev P) : Prop := ∀ d p q, (d, p) ∈ c → (d, q) ∈ c → p = q

/-- What `finish_full` reports as `Diverged`. -/
def Reports (dg : Cs Dev P → D) (Vr Vb : VC Dev) (cr cb : Cs Dev P) : Prop :=
  Vr = Vb ∧ dg cr ≠ dg cb ∧ dots cr = dots cb

/-- **Soundness of the alarm.** -/
theorem sound {dg : Cs Dev P → D} {Vr Vb : VC Dev} {cr cb : Cs Dev P}
    (h : Reports dg Vr Vb cr cb) (hr : Func cr) (hb : Func cb) :
    Vr = Vb ∧ cr ≠ cb ∧ ∃ d p q, (d, p) ∈ cr ∧ (d, q) ∈ cb ∧ p ≠ q := by
  obtain ⟨hV, hdg, hd⟩ := h
  have hne : cr ≠ cb := fun e => hdg (by rw [e])
  refine ⟨hV, hne, ?_⟩
  by_contra hno
  push Not at hno
  apply hne
  ext ⟨d, p⟩
  constructor
  · intro hp
    obtain ⟨q, hq⟩ : d ∈ dots cb := hd ▸ ⟨p, hp⟩
    rw [hno d p q hp hq]; exact hq
  · intro hq
    obtain ⟨p', hp'⟩ : d ∈ dots cr := hd ▸ ⟨p, hq⟩
    rw [← hno d p' p hp' hq]; exact hp'

/-- **The alarm means a broken assumption.** Two reachable replicas whose
contents agree with one content per dot (`pay`) are never reported. -/
theorem no_report_if_unique {Rec : Type} [DecidableEq Dev] {ev : Dot Dev → Event Dev Rec}
    {a b : State Dev} (ha : Reach ev a) (hb : Reach ev b) (pay : Dot Dev → P)
    {cr cb : Cs Dev P} (hcr : ∀ d p, (d, p) ∈ cr ↔ d ∈ a.vers ∧ p = pay d)
    (hcb : ∀ d p, (d, p) ∈ cb ↔ d ∈ b.vers ∧ p = pay d) (dg : Cs Dev P → D) :
    ¬ Reports dg a.V b.V cr cb := by
  rintro ⟨hV, hdg, -⟩
  apply hdg
  have hv := converge ha hb hV
  congr 1
  ext ⟨d, p⟩
  rw [hcr, hcb, hv]

/-- **Detection.** With an injective checksum a difference is always seen. -/
theorem detect {dg : Cs Dev P → D} (hinj : Function.Injective dg) {cr cb : Cs Dev P}
    (hne : cr ≠ cb) : dg cr ≠ dg cb := fun h => hne (hinj h)

/-- **The `again` branch deletes.** `a` holds `x`; `b` covers `x` but does not
hold it (lost there): after `a` takes in `b`'s listing, `a` no longer holds `x`. -/
theorem again_drops {Rec : Type} [DecidableEq Dev] (ev : Dot Dev → Event Dev Rec)
    {a b : State Dev} {x : Dot Dev} (hcov : cov b.V x) (hxb : x ∉ b.vers) :
    x ∉ (full ev a b).vers := by
  simp only [full, merge, Set.mem_setOf_eq, not_true_eq_false, and_false, true_and, false_or]
  rintro (⟨_, hx, _⟩ | ⟨_, h⟩ | ⟨⟨hx, _⟩, _⟩)
  · exact hxb hx
  · exact h hcov
  · exact hxb hx

end Y4

namespace Chain
set_option linter.unusedSectionVars false
variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] (ev : Dot Dev → Event Dev Rec)

/-- Run a list of meetings: `(i, j)` = `i` takes in `j`'s current state. -/
noncomputable def run (s : N → State Dev) : List (N × N) → N → State Dev
  | [] => s
  | (i, j) :: ms => run (Function.update s i (sync ev (s i) (s j))) ms

/-- `z`'s state reaches `x` by the end of the meetings `ms`. -/
def Flows : List (N × N) → N → N → Prop
  | [], z, x => z = x
  | (i, j) :: ms, z, x => Flows ms z x ∨ (z = j ∧ Flows ms i x)

variable {ev}

theorem run_reach {s : N → State Dev} (hs : ∀ z, Reach ev (s z)) (ms : List (N × N)) :
    ∀ x, Reach ev (run ev s ms x) := by
  induction ms generalizing s with
  | nil => exact hs
  | cons m ms ih =>
    obtain ⟨i, j⟩ := m
    apply ih
    intro z
    by_cases hz : z = i
    · subst hz; simp only [Function.update_self]; exact (hs z).sync (hs j)
    · simp only [Function.update_of_ne hz]; exact hs z

theorem sync_vle_left (a b : State Dev) : vle a.V (sync ev a b).V := by
  rw [sync_V]; exact vle_join_left _ _

theorem flows_vle (s : N → State Dev) (ms : List (N × N)) :
    ∀ z x, Flows ms z x → vle (s z).V (run ev s ms x).V := by
  induction ms generalizing s with
  | nil => intro z x h; cases h; exact vle_refl _
  | cons m ms ih =>
    obtain ⟨i, j⟩ := m
    intro z x h
    simp only [run]
    rcases h with h | ⟨rfl, h⟩
    · refine vle_trans ?_ (ih _ z x h)
      by_cases hz : z = i
      · subst hz; simp only [Function.update_self]; exact sync_vle_left _ _
      · simp only [Function.update_of_ne hz]; exact vle_refl _
    · refine vle_trans ?_ (ih _ i x h)
      simp only [Function.update_self, sync_V]; exact vle_join_right _ _

theorem run_vle_bound (s : N → State Dev) {U : VC Dev} (hU : ∀ z, vle (s z).V U)
    (ms : List (N × N)) : ∀ x, vle (run ev s ms x).V U := by
  induction ms generalizing s with
  | nil => exact hU
  | cons m ms ih =>
    obtain ⟨i, j⟩ := m
    apply ih
    intro z
    by_cases hz : z = i
    · subst hz; simp only [Function.update_self, sync_V]; exact join_vle (hU z) (hU j)
    · simp only [Function.update_of_ne hz]; exact hU z

/-- The join of every device's vector. -/
def top [Fintype N] (s : N → State Dev) : VC Dev := fun k => Finset.univ.sup (fun z => (s z).V k)

theorem le_top [Fintype N] (s : N → State Dev) (z : N) : vle (s z).V (top s) :=
  fun k => Finset.le_sup (f := fun z => (s z).V k) (Finset.mem_univ z)

/-- **Y3.** If along the meetings every device's state reaches every device,
every device ends with the join of all vectors and the same versions: the
live versions of that join. Devices that never met directly converge through
the chain. -/
theorem converge [Fintype N] {s : N → State Dev} (hs : ∀ z, Reach ev (s z)) {ms : List (N × N)}
    (hflow : ∀ z x, Flows ms z x) (x : N) :
    (run ev s ms x).V = top s ∧ (run ev s ms x).vers = live ev (top s) := by
  have hV : (run ev s ms x).V = top s := by
    funext k
    apply Nat.le_antisymm
    · exact run_vle_bound s (le_top s) ms x k
    · exact Finset.sup_le (fun z _ => flows_vle s ms z x (hflow z x) k)
  exact ⟨hV, by rw [(run_reach hs ms x).vers_eq, hV]⟩

/-- A path relays: if `z` reaches `w` by the end of `ms₁` and `w` reaches `x`
along `ms₂`, then `z` reaches `x` along `ms₁ ++ ms₂`. -/
theorem flows_append (ms₁ ms₂ : List (N × N)) {z w x : N} (h1 : Flows ms₁ z w)
    (h2 : Flows ms₂ w x) : Flows (ms₁ ++ ms₂) z x := by
  induction ms₁ generalizing z with
  | nil => cases h1; exact h2
  | cons m ms ih =>
    obtain ⟨i, j⟩ := m
    rcases h1 with h | ⟨rfl, h⟩
    · exact Or.inl (ih h)
    · exact Or.inr ⟨rfl, ih h⟩

/-- Meetings that only ever widen: a device keeps what it had. -/
theorem flows_self (ms : List (N × N)) (z : N) : Flows ms z z := by
  induction ms with
  | nil => rfl
  | cons m ms ih => obtain ⟨i, j⟩ := m; exact Or.inl ih

/-- One meeting `(i, j)` carries `j` to `i`. -/
theorem flows_meet (i j : N) : Flows [(i, j)] j i := Or.inr ⟨rfl, rfl⟩

/-- Any meeting `(i, j)` somewhere in the list carries `j`'s state to `i`. -/
theorem flows_mem {ms : List (N × N)} {i j : N} (h : (i, j) ∈ ms) : Flows ms j i := by
  obtain ⟨A, B, rfl⟩ := List.mem_iff_append.1 h
  exact flows_append A ((i, j) :: B) (flows_self A j) (Or.inr ⟨rfl, flows_self B i⟩)

/-- **Y3, hub form.** Every device meets one hub `h` (in any order), then every
device meets it again: all devices end level, though no two of them except
the hub ever met. -/
theorem hub [Fintype N] {s : N → State Dev} (hs : ∀ z, Reach ev (s z)) (h : N)
    (L₁ L₂ : List N) (h₁ : ∀ z, z ∈ L₁) (h₂ : ∀ z, z ∈ L₂) (x : N) :
    let ms := L₁.map (fun z => (h, z)) ++ L₂.map (fun z => (z, h))
    (run ev s ms x).V = top s ∧ (run ev s ms x).vers = live ev (top s) := by
  intro ms
  refine converge hs (fun z x => flows_append (w := h) _ _ (flows_mem ?_) (flows_mem ?_)) x
  · exact List.mem_map.2 ⟨z, h₁ z, rfl⟩
  · exact List.mem_map.2 ⟨x, h₂ x, rfl⟩

end Chain

end SyncModel
