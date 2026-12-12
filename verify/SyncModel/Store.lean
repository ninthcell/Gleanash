import Mathlib.Data.Set.Basic
import Mathlib.Logic.Function.Basic
import Mathlib.Tactic.Tauto
import Mathlib.Tactic.Push

/-!
# A model of the causal store (`core/src/store.rs`)

A replica is its version vector `V`, its tomb horizon `H`, the dots of the
versions it holds and the dots of the tombs it keeps. Payloads are left out:
what a dot means is fixed once for all replicas by `ev`, the *history*
(record, put or delete, and the vector its writer had when it wrote).

`ev` being a function is the one assumption the model makes about the
world: **a dot never names two different writes**. The code enforces it with
the durability gate and device-id rotation and detects breaks
with `Error::Collision`; whether the protocol keeps it is outside this file.

Steps (each mirrors one function of `Replica`):
- `commit`: one op of `Replica::commit` (put or delete of record `r` under
  device `i`; the dot is the next one of `i`, its writer's vector is `V`).
- `prune`: drop one tomb and raise `H` over it (`Replica::prune`).
- `delta`: `Replica::apply_delta` of `b.delta_for(f)`, with the two checks
  the code makes: `f ≤ a.V` (else `Gap`) and `b.H ≤ f` (else `NeedFull`).
- `full`: `Replica::apply_full` of `b`'s listing and the fetched versions.

`Reach` is every state any replica can be in, in any execution with any
number of replicas. The main results:
- `Reach.vers_eq`: a reachable replica holds exactly `live V`, the versions
  its vector covers that no covered write replaced. So the held versions
  are a function of the vector alone.
- `converge`: equal vectors ⇒ equal versions (⇒ equal digests).
- `delta_vers_eq_full`: a delta gives the same versions as a full reconcile.
- `full_comm`: merging either way round gives the same versions.
- `no_resurrection`, `concurrent_survives`: the two consequences of the join.

Dot numbers count from 0 here; Rust counts from 1 (Rust `n` = model `n + 1`).
-/

namespace SyncModel

/-- The name of one write: `(device, n)`. -/
structure Dot (Dev : Type) where
  dev : Dev
  n : Nat

/-- Version vector: `V i` writes of device `i` have been seen. -/
abbrev VC (Dev : Type) := Dev → Nat

section Vectors
variable {Dev : Type}

/-- `VClock::covers`. -/
def cov (v : VC Dev) (d : Dot Dev) : Prop := d.n < v d.dev
/-- `VClock::dominates`, the other way round: `vle v w` is `w.dominates(v)`. -/
def vle (v w : VC Dev) : Prop := ∀ j, v j ≤ w j
/-- `VClock::join`. -/
def vjoin (v w : VC Dev) : VC Dev := fun j => max (v j) (w j)
def vzero : VC Dev := fun _ => 0

theorem vle_refl (v : VC Dev) : vle v v := fun _ => Nat.le_refl _
theorem vle_trans {u v w : VC Dev} (h1 : vle u v) (h2 : vle v w) : vle u w :=
  fun j => Nat.le_trans (h1 j) (h2 j)
theorem cov_mono {v w : VC Dev} {d : Dot Dev} (h : vle v w) (c : cov v d) : cov w d :=
  Nat.lt_of_lt_of_le c (h _)
theorem cov_join {v w : VC Dev} {d : Dot Dev} : cov (vjoin v w) d ↔ cov v d ∨ cov w d := by
  unfold cov vjoin; omega
theorem vle_join_left (v w : VC Dev) : vle v (vjoin v w) := fun _ => Nat.le_max_left _ _
theorem vle_join_right (v w : VC Dev) : vle w (vjoin v w) := fun _ => Nat.le_max_right _ _
theorem join_vle {u v w : VC Dev} (h1 : vle v u) (h2 : vle w u) : vle (vjoin v w) u :=
  fun j => Nat.max_le.2 ⟨h1 j, h2 j⟩
theorem vjoin_comm (v w : VC Dev) : vjoin v w = vjoin w v := funext fun _ => Nat.max_comm _ _
theorem not_cov_zero (d : Dot Dev) : ¬ cov vzero d := Nat.not_lt_zero _

/-- Writing dot `(i, V i)` raises `V i` by one. -/
theorem cov_update [DecidableEq Dev] {V : VC Dev} {i : Dev} {d : Dot Dev} :
    cov (Function.update V i (V i + 1)) d ↔ cov V d ∨ d = ⟨i, V i⟩ := by
  rcases d with ⟨j, m⟩
  unfold cov
  by_cases hj : j = i
  · subst hj; simp only [Function.update_self, Dot.mk.injEq, true_and]; omega
  · simp only [Function.update_of_ne hj, Dot.mk.injEq, hj, false_and, or_false]

theorem vle_update [DecidableEq Dev] (V : VC Dev) (i : Dev) :
    vle V (Function.update V i (V i + 1)) := by
  intro j
  by_cases hj : j = i
  · subst hj; simp only [Function.update_self]; omega
  · simp only [Function.update_of_ne hj]; omega

/-- Raising `H` over a dropped tomb `t` (`VClock::raise`). -/
def raiseOver [DecidableEq Dev] (H : VC Dev) (t : Dot Dev) : VC Dev :=
  Function.update H t.dev (max (H t.dev) (t.n + 1))

theorem cov_raiseOver_self [DecidableEq Dev] (H : VC Dev) (t : Dot Dev) : cov (raiseOver H t) t := by
  unfold cov raiseOver; simp only [Function.update_self]; omega

theorem cov_raiseOver [DecidableEq Dev] {H : VC Dev} {t d : Dot Dev} (h : cov H d) :
    cov (raiseOver H t) d := by
  unfold cov raiseOver at *
  by_cases hj : d.dev = t.dev
  · rw [hj] at h ⊢; simp only [Function.update_self]; omega
  · simp only [Function.update_of_ne hj]; exact h

theorem raiseOver_vle [DecidableEq Dev] {H V : VC Dev} {t : Dot Dev} (hH : vle H V) (ht : cov V t) :
    vle (raiseOver H t) V := by
  intro j
  unfold raiseOver
  unfold cov at ht
  by_cases hj : j = t.dev
  · subst hj; simp only [Function.update_self]; have := hH t.dev; omega
  · simp only [Function.update_of_ne hj]; exact hH j

end Vectors

/-- What a dot wrote: its record, a version (`put`) or a deletion (tomb),
and the vector its writer held just before writing it. -/
structure Event (Dev Rec : Type) where
  rid : Rec
  put : Bool
  ctx : VC Dev

/-- A replica (`Replica`): vector, tomb horizon, held version dots, kept tomb dots. -/
structure State (Dev : Type) where
  V : VC Dev
  H : VC Dev
  vers : Set (Dot Dev)
  tombs : Set (Dot Dev)

section Model
variable {Dev Rec : Type} (ev : Dot Dev → Event Dev Rec)

/-- `h` replaced `d`: a write to the same record by a writer that had seen `d`. -/
def Sup (d h : Dot Dev) : Prop := (ev h).rid = (ev d).rid ∧ cov (ev h).ctx d

/-- `d` is `h` or was replaced by `h`. -/
def Below (d h : Dot Dev) : Prop := d = h ∨ Sup ev d h

/-- The versions a replica with vector `V` should hold: puts it has seen that
no write it has seen replaced. -/
def live (V : VC Dev) : Set (Dot Dev) :=
  {d | cov V d ∧ (ev d).put = true ∧ ∀ h, cov V h → ¬ Sup ev d h}

/-- `V` is causally closed: it covers everything the writers of its dots had seen. -/
def Closed (V : VC Dev) : Prop := ∀ d, cov V d → vle (ev d).ctx V

/-- The replica still has a trace of `h`: as a version, a tomb, or under `H`. -/
def Trace (s : State Dev) (h : Dot Dev) : Prop := h ∈ s.vers ∨ h ∈ s.tombs ∨ cov s.H h

/-- The invariant (the three in the doc comment of `store.rs`, made exact). -/
structure Inv (s : State Dev) : Prop where
  closed : Closed ev s.V
  ctxClosed : ∀ d, cov s.V d → Closed ev (ev d).ctx
  hle : vle s.H s.V
  vers_eq : s.vers = live ev s.V
  tombs_ok : ∀ t ∈ s.tombs, cov s.V t ∧ (ev t).put = false
  /-- Every covered dot is held, or replaced by something held, or under `H`. -/
  complete : ∀ d, cov s.V d → ∃ h, Below ev d h ∧ Trace s h

/-! ## Steps -/

def init : State Dev := ⟨vzero, vzero, ∅, ∅⟩

/-- One op of `Replica::commit`: device `i` writes record `r` (`p = false`:
delete). The new version or tomb replaces every version and tomb of `r`
(`set_record(id, kind, [ver], [])` / `set_record(id, kind, [], [dot])`). -/
def commit [DecidableEq Dev] (s : State Dev) (i : Dev) (r : Rec) (p : Bool) : State Dev where
  V := Function.update s.V i (s.V i + 1)
  H := s.H
  vers := {x | (x ∈ s.vers ∧ (ev x).rid ≠ r) ∨ (x = ⟨i, s.V i⟩ ∧ p = true)}
  tombs := {x | (x ∈ s.tombs ∧ (ev x).rid ≠ r) ∨ (x = ⟨i, s.V i⟩ ∧ p = false)}

/-- `Replica::prune` dropping tomb `t`. -/
def prune [DecidableEq Dev] (s : State Dev) (t : Dot Dev) : State Dev where
  V := s.V
  H := raiseOver s.H t
  vers := s.vers
  tombs := {x | x ∈ s.tombs ∧ x ≠ t}

/-- The record-wise `join` of `store.rs` on the records in `ids`, then
`V := V ⊔ Vs` and the new horizon `H`:

versions = (R ∩ S) ∪ (R not seen by Vs) ∪ (S not seen by Vr)
tombs    = R ∪ (S not seen by Vr) -/
def merge (a : State Dev) (bV : VC Dev) (bvers btombs : Set (Dot Dev)) (ids : Rec → Prop)
    (H : VC Dev) : State Dev where
  V := vjoin a.V bV
  H := H
  vers := {x | (x ∈ a.vers ∧ ¬ ids (ev x).rid) ∨
    (ids (ev x).rid ∧ ((x ∈ a.vers ∧ x ∈ bvers) ∨ (x ∈ a.vers ∧ ¬ cov bV x) ∨
      (x ∈ bvers ∧ x ∉ a.vers ∧ ¬ cov a.V x)))}
  tombs := {x | x ∈ a.tombs ∨ (ids (ev x).rid ∧ x ∈ btombs ∧ ¬ cov a.V x)}

/-- The records `b.delta_for(f)` carries: those holding a dot `f` does not cover. -/
def deltaIds (b : State Dev) (f : VC Dev) (r : Rec) : Prop :=
  ∃ x, (x ∈ b.vers ∨ x ∈ b.tombs) ∧ (ev x).rid = r ∧ ¬ cov f x

/-- `a.apply_delta(b.delta_for(f))`. -/
def delta (a b : State Dev) (f : VC Dev) : State Dev :=
  merge ev a b.V b.vers b.tombs (deltaIds ev b f) a.H

/-- `a.apply_full(b.listing(), fetched)`: every record; versions `a` has seen
but does not hold are not fetched (dead here); `H := H ⊔ Hs`. -/
def full (a b : State Dev) : State Dev :=
  merge ev a b.V {x | x ∈ b.vers ∧ (x ∈ a.vers ∨ ¬ cov a.V x)} b.tombs (fun _ => True)
    (vjoin a.H b.H)

/-- Every state a replica can reach. A delta or listing is made from some
reachable state of the sender (it may have moved on since). -/
inductive Reach [DecidableEq Dev] : State Dev → Prop
  | init : Reach init
  | commit {s : State Dev} {i : Dev} {r : Rec} {p : Bool} :
      Reach s → ev ⟨i, s.V i⟩ = ⟨r, p, s.V⟩ → Reach (commit ev s i r p)
  | prune {s : State Dev} {t : Dot Dev} : Reach s → t ∈ s.tombs → Reach (prune s t)
  | delta {a b : State Dev} {f : VC Dev} :
      Reach a → Reach b → vle f a.V → vle b.H f → Reach (delta ev a b f)
  | full {a b : State Dev} : Reach a → Reach b → Reach (full ev a b)

/-! ## Lemmas -/

variable {ev}

theorem below_rec {d h : Dot Dev} (hb : Below ev d h) : (ev h).rid = (ev d).rid := by
  rcases hb with rfl | ⟨hr, _⟩
  · rfl
  · exact hr

theorem cov_of_below {V : VC Dev} (hc : Closed ev V) {d h : Dot Dev} (hh : cov V h)
    (hb : Below ev d h) : cov V d := by
  rcases hb with rfl | ⟨_, hs⟩
  · exact hh
  · exact cov_mono (hc h hh) hs

theorem below_trans {V : VC Dev} (hcc : ∀ d, cov V d → Closed ev (ev d).ctx) {d h k : Dot Dev}
    (hk : cov V k) (h1 : Below ev d h) (h2 : Below ev h k) : Below ev d k := by
  rcases h2 with rfl | ⟨hr2, hc2⟩
  · exact h1
  · rcases h1 with rfl | ⟨hr1, hc1⟩
    · exact Or.inr ⟨hr2, hc2⟩
    · exact Or.inr ⟨hr2.trans hr1, cov_mono (hcc k hk h hc2) hc1⟩

theorem Inv.vers_cov {s : State Dev} (hs : Inv ev s) {x : Dot Dev} (hx : x ∈ s.vers) :
    cov s.V x := by
  rw [hs.vers_eq] at hx; exact hx.1

theorem Inv.trace_cov {s : State Dev} (hs : Inv ev s) {h : Dot Dev} (ht : Trace s h) :
    cov s.V h := by
  rcases ht with h1 | h1 | h1
  · exact hs.vers_cov h1
  · exact (hs.tombs_ok _ h1).1
  · exact cov_mono hs.hle h1

theorem live_mono_sup {V W : VC Dev} {x : Dot Dev} (hVW : vle V W) (hx : x ∈ live ev W)
    (hxV : cov V x) : x ∈ live ev V :=
  ⟨hxV, hx.2.1, fun h hh => hx.2.2 h (cov_mono hVW hh)⟩

/-! ## Init, commit, prune -/

theorem inv_init : Inv ev (init : State Dev) where
  closed := fun d hd => absurd hd (not_cov_zero d)
  ctxClosed := fun d hd => absurd hd (not_cov_zero d)
  hle := vle_refl _
  vers_eq := by
    ext x
    exact ⟨fun h => absurd h (Set.notMem_empty x), fun h => absurd h.1 (not_cov_zero x)⟩
  tombs_ok := fun t ht => absurd ht (Set.notMem_empty t)
  complete := fun d hd => absurd hd (not_cov_zero d)

theorem inv_commit [DecidableEq Dev] {s : State Dev} {i : Dev} {r : Rec} {p : Bool}
    (hs : Inv ev s) (hev : ev ⟨i, s.V i⟩ = ⟨r, p, s.V⟩) : Inv ev (commit ev s i r p) := by
  have hrec : (ev ⟨i, s.V i⟩).rid = r := by rw [hev]
  have hput : (ev ⟨i, s.V i⟩).put = p := by rw [hev]
  have hctx : (ev ⟨i, s.V i⟩).ctx = s.V := by rw [hev]
  have hnc : ¬ cov s.V ⟨i, s.V i⟩ := by unfold cov; simp
  have hcov : ∀ d, cov (commit ev s i r p).V d ↔ cov s.V d ∨ d = ⟨i, s.V i⟩ :=
    fun _ => cov_update
  have hle : vle s.V (commit ev s i r p).V := vle_update s.V i
  have hcn : cov (commit ev s i r p).V ⟨i, s.V i⟩ := (hcov _).2 (Or.inr rfl)
  have hcc : ∀ d, cov (commit ev s i r p).V d → Closed ev (ev d).ctx := by
    intro d hd
    rcases (hcov d).1 hd with hd | rfl
    · exact hs.ctxClosed d hd
    · rw [hctx]; exact hs.closed
  have hntrace : Trace (commit ev s i r p) ⟨i, s.V i⟩ := by
    cases p
    · exact Or.inr (Or.inl (Or.inr ⟨rfl, rfl⟩))
    · exact Or.inl (Or.inr ⟨rfl, rfl⟩)
  refine ⟨?closed, hcc, vle_trans hs.hle hle, ?vers, ?tombs, ?complete⟩
  case closed =>
    intro d hd
    rcases (hcov d).1 hd with hd | rfl
    · exact vle_trans (hs.closed d hd) hle
    · rw [hctx]; exact hle
  case vers =>
    ext x
    constructor
    · rintro (⟨hx, hxr⟩ | ⟨rfl, rfl⟩)
      · rw [hs.vers_eq] at hx
        obtain ⟨hcx, hpx, hsx⟩ := hx
        refine ⟨(hcov x).2 (Or.inl hcx), hpx, fun h hh hsup => ?_⟩
        rcases (hcov h).1 hh with hh | rfl
        · exact hsx h hh hsup
        · exact hxr (hsup.1.symm.trans hrec)
      · refine ⟨hcn, hput, fun h hh hsup => ?_⟩
        rcases (hcov h).1 hh with hh | rfl
        · exact hnc (cov_mono (hs.closed h hh) hsup.2)
        · have h2 := hsup.2; rw [hctx] at h2; exact hnc h2
    · rintro ⟨hcx, hpx, hsx⟩
      rcases (hcov x).1 hcx with hcx | rfl
      · by_cases hxr : (ev x).rid = r
        · exact absurd ⟨hrec.trans hxr.symm, by rw [hctx]; exact hcx⟩ (hsx _ hcn)
        · left
          refine ⟨?_, hxr⟩
          rw [hs.vers_eq]
          exact ⟨hcx, hpx, fun h hh => hsx h (cov_mono hle hh)⟩
      · right; exact ⟨rfl, hput.symm.trans hpx⟩
  case tombs =>
    rintro t (⟨ht, _⟩ | ⟨rfl, rfl⟩)
    · exact ⟨cov_mono hle (hs.tombs_ok t ht).1, (hs.tombs_ok t ht).2⟩
    · exact ⟨hcn, hput⟩
  case complete =>
    intro d hd
    rcases (hcov d).1 hd with hd | rfl
    · obtain ⟨h, hb, ht⟩ := hs.complete d hd
      have hhc := hs.trace_cov ht
      -- `h` survives unless it belongs to `r`; then the new dot replaced it.
      have viaNew : (ev h).rid = r → ∃ k, Below ev d k ∧ Trace (commit ev s i r p) k :=
        fun hhr => ⟨_, below_trans hcc hcn hb
          (Or.inr ⟨hrec.trans hhr.symm, by rw [hctx]; exact hhc⟩), hntrace⟩
      rcases ht with hv | ht | hH
      · by_cases hhr : (ev h).rid = r
        · exact viaNew hhr
        · exact ⟨h, hb, Or.inl (Or.inl ⟨hv, hhr⟩)⟩
      · by_cases hhr : (ev h).rid = r
        · exact viaNew hhr
        · exact ⟨h, hb, Or.inr (Or.inl (Or.inl ⟨ht, hhr⟩))⟩
      · exact ⟨h, hb, Or.inr (Or.inr hH)⟩
    · exact ⟨_, Or.inl rfl, hntrace⟩

theorem inv_prune [DecidableEq Dev] {s : State Dev} {t : Dot Dev} (hs : Inv ev s)
    (ht : t ∈ s.tombs) : Inv ev (prune s t) where
  closed := hs.closed
  ctxClosed := hs.ctxClosed
  hle := raiseOver_vle hs.hle (hs.tombs_ok t ht).1
  vers_eq := hs.vers_eq
  tombs_ok := fun x hx => hs.tombs_ok x hx.1
  complete := by
    intro d hd
    obtain ⟨h, hb, htr⟩ := hs.complete d hd
    refine ⟨h, hb, ?_⟩
    rcases htr with hv | htomb | hH
    · exact Or.inl hv
    · by_cases hht : h = t
      · subst hht; exact Or.inr (Or.inr (cov_raiseOver_self _ _))
      · exact Or.inr (Or.inl ⟨htomb, hht⟩)
    · exact Or.inr (Or.inr (cov_raiseOver hH))

/-! ## Merging -/

/-- The version part of `join` is exact: on one record it yields the live
versions of the joined vector. -/
theorem join_live {a b : State Dev} (ha : Inv ev a) (hb : Inv ev b) (x : Dot Dev) :
    ((x ∈ a.vers ∧ x ∈ b.vers) ∨ (x ∈ a.vers ∧ ¬ cov b.V x) ∨
      (x ∈ b.vers ∧ x ∉ a.vers ∧ ¬ cov a.V x)) ↔ x ∈ live ev (vjoin a.V b.V) := by
  rw [ha.vers_eq, hb.vers_eq]
  simp only [live, Set.mem_ofPred_eq, cov_join]
  constructor
  · rintro (⟨⟨ca, pa, sa⟩, ⟨_, _, sb⟩⟩ | ⟨⟨ca, pa, sa⟩, ncb⟩ | ⟨⟨cb, pb, sb⟩, _, nca⟩)
    · refine ⟨Or.inl ca, pa, fun h hh => ?_⟩
      rcases hh with hh | hh
      · exact sa h hh
      · exact sb h hh
    · refine ⟨Or.inl ca, pa, fun h hh hs => ?_⟩
      rcases hh with hh | hh
      · exact sa h hh hs
      · exact ncb (cov_mono (hb.closed h hh) hs.2)
    · refine ⟨Or.inr cb, pb, fun h hh hs => ?_⟩
      rcases hh with hh | hh
      · exact nca (cov_mono (ha.closed h hh) hs.2)
      · exact sb h hh hs
  · rintro ⟨cx, px, sx⟩
    have sa : ∀ h, cov a.V h → ¬ Sup ev x h := fun h hh => sx h (Or.inl hh)
    have sb : ∀ h, cov b.V h → ¬ Sup ev x h := fun h hh => sx h (Or.inr hh)
    by_cases ca : cov a.V x <;> by_cases cb : cov b.V x
    · exact Or.inl ⟨⟨ca, px, sa⟩, ⟨cb, px, sb⟩⟩
    · exact Or.inr (Or.inl ⟨⟨ca, px, sa⟩, cb⟩)
    · exact Or.inr (Or.inr ⟨⟨cb, px, sb⟩, fun h => ca h.1, ca⟩)
    · exact absurd cx (by tauto)

/-- A dot `b` has seen and `a` has not: `b` still has a trace of it. -/
theorem fresh_witness {a b : State Dev} (ha : Inv ev a) (hb : Inv ev b) {k : Dot Dev}
    (hk : cov b.V k) (hka : ¬ cov a.V k) :
    ∃ w, Below ev k w ∧ (((w ∈ b.vers ∨ w ∈ b.tombs) ∧ ¬ cov a.V w) ∨ cov b.H w) := by
  obtain ⟨w, hbw, ht⟩ := hb.complete k hk
  have fresh : ¬ cov a.V w := fun hw => hka (cov_of_below ha.closed hw hbw)
  rcases ht with hv | ht | hH
  · exact ⟨w, hbw, Or.inl ⟨Or.inl hv, fresh⟩⟩
  · exact ⟨w, hbw, Or.inl ⟨Or.inr ht, fresh⟩⟩
  · exact ⟨w, hbw, Or.inr hH⟩

/-- The parts of `Inv` every merge keeps. -/
theorem merge_closed {a b : State Dev} (ha : Inv ev a) (hb : Inv ev b) :
    Closed ev (vjoin a.V b.V) := by
  intro d hd
  rcases cov_join.1 hd with hd | hd
  · exact vle_trans (ha.closed d hd) (vle_join_left _ _)
  · exact vle_trans (hb.closed d hd) (vle_join_right _ _)

theorem merge_ctxClosed {a b : State Dev} (ha : Inv ev a) (hb : Inv ev b) :
    ∀ d, cov (vjoin a.V b.V) d → Closed ev (ev d).ctx := by
  intro d hd
  rcases cov_join.1 hd with hd | hd
  · exact ha.ctxClosed d hd
  · exact hb.ctxClosed d hd

/-- `complete` after a merge, given that every dot only `b` had seen keeps a trace. -/
theorem merge_complete {a b s : State Dev} (ha : Inv ev a) (hb : Inv ev b)
    (hV : s.V = vjoin a.V b.V) (hvers : s.vers = live ev s.V)
    (htombs : ∀ t ∈ s.tombs, cov s.V t) (hHle : vle s.H s.V)
    (hkeepT : ∀ t ∈ a.tombs, t ∈ s.tombs) (hkeepH : ∀ h, cov a.H h → cov s.H h)
    (hfresh : ∀ k, cov b.V k → ¬ cov a.V k → ∃ w, Below ev k w ∧ Trace s w) :
    ∀ d, cov s.V d → ∃ h, Below ev d h ∧ Trace s h := by
  have hcc : ∀ d, cov s.V d → Closed ev (ev d).ctx := hV ▸ merge_ctxClosed ha hb
  have tcov : ∀ w, Trace s w → cov s.V w := by
    rintro w (hw | hw | hw)
    · rw [hvers] at hw; exact hw.1
    · exact htombs w hw
    · exact cov_mono hHle hw
  intro d hd
  have hd' : cov a.V d ∨ cov b.V d := cov_join.1 (hV ▸ hd)
  by_cases hda : cov a.V d
  · obtain ⟨h, hbh, ht⟩ := ha.complete d hda
    rcases ht with hv | ht | hH
    · by_cases hv' : h ∈ s.vers
      · exact ⟨h, hbh, Or.inl hv'⟩
      · -- `h` was dropped: some write `k` only `b` had seen replaced it.
        rw [hvers] at hv'
        rw [ha.vers_eq] at hv
        obtain ⟨hca, hpa, hsa⟩ := hv
        have : ∃ k, cov s.V k ∧ Sup ev h k := by
          by_contra hne
          push Not at hne
          exact hv' ⟨hV ▸ cov_mono (vle_join_left _ _) hca, hpa, hne⟩
        obtain ⟨k, hk, hsk⟩ := this
        have hka : ¬ cov a.V k := fun hk' => hsa k hk' hsk
        have hkb : cov b.V k := (cov_join.1 (hV ▸ hk)).resolve_left hka
        obtain ⟨w, hkw, hw⟩ := hfresh k hkb hka
        exact ⟨w, below_trans hcc (tcov w hw) (below_trans hcc hk hbh (Or.inr hsk)) hkw, hw⟩
    · exact ⟨h, hbh, Or.inr (Or.inl (hkeepT h ht))⟩
    · exact ⟨h, hbh, Or.inr (Or.inr (hkeepH h hH))⟩
  · exact hfresh d (hd'.resolve_left hda) hda

/-- A delta carries a trace of everything the receiver lacks — this is where
`b.H ≤ f` (no `NeedFull`) and `f ≤ a.V` (no `Gap`) are needed. -/
theorem delta_fresh {a b : State Dev} {f : VC Dev} (ha : Inv ev a) (hb : Inv ev b)
    (hfa : vle f a.V) (hbf : vle b.H f) {k : Dot Dev} (hk : cov b.V k) (hka : ¬ cov a.V k) :
    ∃ w, Below ev k w ∧ (w ∈ b.vers ∨ w ∈ b.tombs) ∧ ¬ cov a.V w ∧
      deltaIds ev b f (ev k).rid := by
  obtain ⟨w, hkw, hw⟩ := fresh_witness ha hb hk hka
  rcases hw with ⟨hheld, hwa⟩ | hH
  · exact ⟨w, hkw, hheld, hwa, w, hheld, below_rec hkw, fun hf => hwa (cov_mono hfa hf)⟩
  · exact absurd (cov_of_below ha.closed (cov_mono (vle_trans hbf hfa) hH) hkw) hka

theorem inv_delta {a b : State Dev} {f : VC Dev} (ha : Inv ev a) (hb : Inv ev b)
    (hfa : vle f a.V) (hbf : vle b.H f) : Inv ev (delta ev a b f) := by
  have hvers : (delta ev a b f).vers = live ev (delta ev a b f).V := by
    ext x
    change _ ↔ x ∈ live ev (vjoin a.V b.V)
    by_cases hid : deltaIds ev b f (ev x).rid
    · rw [← join_live ha hb x]
      simp only [delta, merge, Set.mem_ofPred_eq, hid, not_true_eq_false, and_false, true_and,
        false_or]
    · simp only [delta, merge, Set.mem_ofPred_eq, hid, not_false_eq_true, and_true, false_and,
        or_false]
      constructor
      · intro hx
        rw [ha.vers_eq] at hx
        obtain ⟨hcx, hpx, hsx⟩ := hx
        refine ⟨cov_mono (vle_join_left _ _) hcx, hpx, fun h hh hs => ?_⟩
        by_cases hha : cov a.V h
        · exact hsx h hha hs
        · obtain ⟨_, _, _, _, hid'⟩ := delta_fresh ha hb hfa hbf ((cov_join.1 hh).resolve_left hha) hha
          rw [hs.1] at hid'
          exact hid hid'
      · intro hx
        by_cases hxa : cov a.V x
        · rw [ha.vers_eq]; exact live_mono_sup (vle_join_left _ _) hx hxa
        · obtain ⟨_, _, _, _, hid'⟩ :=
            delta_fresh ha hb hfa hbf ((cov_join.1 hx.1).resolve_left hxa) hxa
          exact absurd hid' hid
  have htombs : ∀ t ∈ (delta ev a b f).tombs, cov (delta ev a b f).V t ∧ (ev t).put = false := by
    rintro t (ht | ⟨_, ht, _⟩)
    · exact ⟨cov_mono (vle_join_left _ _) (ha.tombs_ok t ht).1, (ha.tombs_ok t ht).2⟩
    · exact ⟨cov_mono (vle_join_right _ _) (hb.tombs_ok t ht).1, (hb.tombs_ok t ht).2⟩
  refine ⟨merge_closed ha hb, merge_ctxClosed ha hb,
    vle_trans ha.hle (vle_join_left _ _), hvers, htombs, ?_⟩
  refine merge_complete ha hb rfl hvers (fun t ht => (htombs t ht).1)
    (vle_trans ha.hle (vle_join_left _ _)) (fun t ht => Or.inl ht) (fun _ h => h) ?_
  intro k hk hka
  obtain ⟨w, hkw, hheld, hwa, hid⟩ := delta_fresh ha hb hfa hbf hk hka
  have hidw : deltaIds ev b f (ev w).rid := by rw [below_rec hkw]; exact hid
  refine ⟨w, hkw, ?_⟩
  rcases hheld with hv | ht
  · exact Or.inl (Or.inr ⟨hidw, Or.inr (Or.inr ⟨hv, fun h => hwa (ha.vers_cov h), hwa⟩)⟩)
  · exact Or.inr (Or.inl (Or.inr ⟨hidw, ht, hwa⟩))

theorem full_vers {a b : State Dev} (ha : Inv ev a) (hb : Inv ev b) :
    (full ev a b).vers = live ev (vjoin a.V b.V) := by
  ext x
  rw [← join_live ha hb x]
  simp only [full, merge, Set.mem_ofPred_eq, not_true_eq_false, and_false, true_and, false_or]
  tauto

theorem inv_full {a b : State Dev} (ha : Inv ev a) (hb : Inv ev b) : Inv ev (full ev a b) := by
  have hvers : (full ev a b).vers = live ev (full ev a b).V := full_vers ha hb
  have htombs : ∀ t ∈ (full ev a b).tombs, cov (full ev a b).V t ∧ (ev t).put = false := by
    rintro t (ht | ⟨_, ht, _⟩)
    · exact ⟨cov_mono (vle_join_left _ _) (ha.tombs_ok t ht).1, (ha.tombs_ok t ht).2⟩
    · exact ⟨cov_mono (vle_join_right _ _) (hb.tombs_ok t ht).1, (hb.tombs_ok t ht).2⟩
  have hHle : vle (full ev a b).H (full ev a b).V :=
    join_vle (vle_trans ha.hle (vle_join_left _ _)) (vle_trans hb.hle (vle_join_right _ _))
  refine ⟨merge_closed ha hb, merge_ctxClosed ha hb, hHle, hvers, htombs, ?_⟩
  refine merge_complete ha hb rfl hvers (fun t ht => (htombs t ht).1) hHle
    (fun t ht => Or.inl ht) (fun _ h => cov_mono (vle_join_left _ _) h) ?_
  intro k hk hka
  obtain ⟨w, hkw, hw⟩ := fresh_witness ha hb hk hka
  refine ⟨w, hkw, ?_⟩
  rcases hw with ⟨hv | ht, hwa⟩ | hH
  · exact Or.inl (Or.inr ⟨trivial, Or.inr (Or.inr ⟨⟨hv, Or.inr hwa⟩,
      fun h => hwa (ha.vers_cov h), hwa⟩)⟩)
  · exact Or.inr (Or.inl (Or.inr ⟨trivial, ht, hwa⟩))
  · exact Or.inr (Or.inr (cov_mono (vle_join_right _ _) hH))

/-! ## Results -/

theorem Reach.inv [DecidableEq Dev] {s : State Dev} (h : Reach ev s) : Inv ev s := by
  induction h with
  | init => exact inv_init
  | commit _ hev ih => exact inv_commit ih hev
  | prune _ ht ih => exact inv_prune ih ht
  | delta _ _ hf hH iha ihb => exact inv_delta iha ihb hf hH
  | full _ _ iha ihb => exact inv_full iha ihb

/-- A reachable replica holds exactly the live versions of its vector. -/
theorem Reach.vers_eq [DecidableEq Dev] {s : State Dev} (h : Reach ev s) :
    s.vers = live ev s.V :=
  h.inv.vers_eq

/-- Equal vectors ⇒ equal versions (and so equal digests), whatever
paths of commits, deltas, full reconciles and pruning led there. -/
theorem converge [DecidableEq Dev] {a b : State Dev} (ha : Reach ev a) (hb : Reach ev b)
    (hV : a.V = b.V) : a.vers = b.vers := by
  rw [ha.vers_eq, hb.vers_eq, hV]

/-- A delta that passes both checks gives the versions a full reconcile gives. -/
theorem delta_vers_eq_full [DecidableEq Dev] {a b : State Dev} {f : VC Dev}
    (ha : Reach ev a) (hb : Reach ev b) (hfa : vle f a.V) (hbf : vle b.H f) :
    (delta ev a b f).V = (full ev a b).V ∧ (delta ev a b f).vers = (full ev a b).vers :=
  ⟨rfl, by rw [(inv_delta ha.inv hb.inv hfa hbf).vers_eq, full_vers ha.inv hb.inv]; rfl⟩

/-- Merging `b` into `a` or `a` into `b` gives the same vector and versions. -/
theorem full_comm [DecidableEq Dev] {a b : State Dev} (ha : Reach ev a) (hb : Reach ev b) :
    (full ev a b).V = (full ev b a).V ∧ (full ev a b).vers = (full ev b a).vers := by
  have hV : (full ev a b).V = (full ev b a).V := vjoin_comm _ _
  exact ⟨hV, by rw [full_vers ha.inv hb.inv, full_vers hb.inv ha.inv, vjoin_comm]⟩

/-- Nothing replaced or deleted by a write a replica has seen comes back
there, however long the writer was away. -/
theorem no_resurrection [DecidableEq Dev] {s : State Dev} (hs : Reach ev s) {x t : Dot Dev}
    (ht : cov s.V t) (hsup : Sup ev x t) : x ∉ s.vers := by
  rw [hs.vers_eq]
  exact fun hx => hx.2.2 t ht hsup

/-- A version the other side has not seen survives the merge, even if the
other side deleted the record meanwhile: concurrent edit beats delete. -/
theorem concurrent_survives [DecidableEq Dev] {a b : State Dev} (ha : Reach ev a)
    (hb : Reach ev b) {x : Dot Dev} (hx : x ∈ a.vers) (hxb : ¬ cov b.V x) :
    x ∈ (full ev a b).vers := by
  rw [full_vers ha.inv hb.inv, ← join_live ha.inv hb.inv x]
  exact Or.inr (Or.inl ⟨hx, hxb⟩)

/-! ## Progress: one exchange brings two replicas level

What the engine does when it learns a peer's current vector: a delta for it,
or a full reconcile when the delta is refused (`NeedFull`). Whether the
engine gets to run these exchanges (peers online together, retries) is the
protocol's business; here: once they run, the replicas are equal. -/

variable (ev) in
open Classical in
/-- `a` takes in `b`'s state: `b.delta_for(a.V)` if `b`'s horizon allows it,
else a full reconcile. -/
noncomputable def sync [DecidableEq Dev] (a b : State Dev) : State Dev :=
  if vle b.H a.V then delta ev a b a.V else full ev a b

theorem sync_V [DecidableEq Dev] (a b : State Dev) : (sync ev a b).V = vjoin a.V b.V := by
  unfold sync; split <;> rfl

theorem Reach.sync [DecidableEq Dev] {a b : State Dev} (ha : Reach ev a) (hb : Reach ev b) :
    Reach ev (sync ev a b) := by
  unfold SyncModel.sync
  split
  · exact Reach.delta ha hb (vle_refl _) ‹_›
  · exact Reach.full ha hb

/-- Two replicas that exchange once each way hold the same vector and versions. -/
theorem sync_both_ways [DecidableEq Dev] {a b : State Dev} (ha : Reach ev a) (hb : Reach ev b) :
    let a' := sync ev a b
    let b' := sync ev b a'
    a'.V = b'.V ∧ a'.vers = b'.vers := by
  intro a' b'
  have hV : a'.V = b'.V := by
    show (sync ev a b).V = (sync ev b (sync ev a b)).V
    rw [sync_V, sync_V, sync_V]
    funext j; simp only [vjoin]; omega
  exact ⟨hV, converge (ha.sync hb) (hb.sync (ha.sync hb)) hV⟩

/-- A device `c` away for any time (tombs pruned meanwhile, so its return
goes through a full reconcile) comes back level with `a` and `b`, which kept
syncing: `a`, `b` exchange, then `c` with `a`, then `a` with `c`, then `b`
with `a`. All three end with every write any of them had, nothing that one
of them had seen replaced, and the same versions. -/
theorem rejoin [DecidableEq Dev] {a b c : State Dev} (ha : Reach ev a) (hb : Reach ev b)
    (hc : Reach ev c) :
    let a1 := sync ev a b
    let c1 := sync ev c a1
    let a2 := sync ev a1 c1
    let b2 := sync ev b a2
    a2.V = vjoin (vjoin a.V b.V) c.V ∧ b2.V = a2.V ∧ c1.V = a2.V ∧
      b2.vers = a2.vers ∧ c1.vers = a2.vers := by
  intro a1 c1 a2 b2
  have ra1 := ha.sync hb
  have rc1 := hc.sync ra1
  have ra2 := ra1.sync rc1
  have rb2 := hb.sync ra2
  have e1 : a2.V = vjoin (vjoin a.V b.V) c.V := by
    show (sync ev (sync ev a b) (sync ev c (sync ev a b))).V = _
    simp only [sync_V]; funext j; simp only [vjoin]; omega
  have e2 : b2.V = a2.V := by
    show (sync ev b a2).V = a2.V
    rw [sync_V, e1]; funext j; simp only [vjoin]; omega
  have e3 : c1.V = a2.V := by
    show (sync ev c (sync ev a b)).V = a2.V
    rw [e1]; simp only [sync_V]; funext j; simp only [vjoin]; omega
  exact ⟨e1, e2, e3, converge rb2 ra2 e2, converge rc1 ra2 e3⟩

end Model

end SyncModel
