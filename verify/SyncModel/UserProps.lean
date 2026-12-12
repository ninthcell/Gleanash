import SyncModel.Store
import SyncModel.Merge
import Mathlib.Order.Preorder.Finite
import Mathlib.Data.Set.Finite.Lattice
import Mathlib.Logic.Relation

/-!
# The product owner's five propositions (E1–E5), as far as they hold

Corollaries of `Store.lean` (what versions a replica holds) and `Merge.lean`
(what the screen shows of them), plus the counterexamples where the owner's
wording is stronger than the system. Notes: `verify/notes/user-props.md`.

- **E1** `never_deleted`: a record no covered write deleted has a held
  version on every replica that covered one of its writes (and the held
  version is that write or replaced it). `gone_only_by_delete` is the
  converse reading, `held_stays` the same along any later steps. The core is
  `frontier`: every covered write is below a maximal covered write of its
  record, which is held (a put) or a delete. This needs that a vector covers
  finitely many dots (`Wf.fin`) and that no dot is covered by its own
  writer's vector (`Wf.fresh`); both hold in every reachable state
  (`reach_wf`).
- **E3** `join_empty`, `pair_empty`: an empty replica that joins and syncs
  both ways ends with exactly the existing replica's vector and versions.
  `pair_nothing_lost`: for any two replicas of one library, a version
  disappears in the exchange only behind a write the *other* side had already
  made or seen; a record disappears only behind a delete one side had seen.
- **E4** `reach_issued`, `held_was_committed`, `sync_vers_sub`: sync makes no
  versions and no record ids; every held version is a put some device
  committed. `same_entry`: one record id gives one entry, the same on every
  replica with the same vector. `cx_duplicate`: two devices adding the same
  content under two record ids end with two entries (E4(b) and E2 do not
  hold today).
- **E5** `older_never_changes`: a sibling with an older (or equal) stamp for
  a field never changes that field on screen. `keeps_merge`, `keeps_write`:
  a version that has (or replaced) the user's write shows that write or a
  later-stamped one. `cx_clock_ahead`: "older" is stamp order; a device whose
  clock runs ahead wins with an edit made earlier in real time.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.UserProps

open SyncModel

/-! ## Two more facts of reachable states -/

section Store
variable {Dev Rec : Type} {ev : Dot Dev → Event Dev Rec}

/-- A vector covers finitely many devices' writes, and no covered dot is
covered by the vector its own writer held (the writer had not seen itself). -/
structure Wf (ev : Dot Dev → Event Dev Rec) (s : State Dev) : Prop where
  fin : {j | s.V j ≠ 0}.Finite
  fresh : ∀ d, cov s.V d → ¬ cov (ev d).ctx d

theorem wf_of_join {a b s : State Dev} (ha : Wf ev a) (hb : Wf ev b) (hV : s.V = vjoin a.V b.V) :
    Wf ev s := by
  refine ⟨(ha.fin.union hb.fin).subset ?_, ?_⟩
  · intro j hj
    simp only [Set.mem_ofPred_eq, Set.mem_union, hV, vjoin] at hj ⊢
    omega
  · intro d hd
    rcases cov_join.1 (hV ▸ hd) with hd | hd
    · exact ha.fresh d hd
    · exact hb.fresh d hd

theorem reach_wf [DecidableEq Dev] {s : State Dev} (h : Reach ev s) : Wf ev s := by
  induction h with
  | init =>
    refine ⟨?_, fun d hd => absurd hd (not_cov_zero d)⟩
    simp [init, vzero]
  | @commit s i r p _ hev ih =>
    refine ⟨(ih.fin.insert i).subset ?_, ?_⟩
    · intro j hj
      by_cases hji : j = i
      · exact Or.inl hji
      · right
        simpa [commit, Function.update_of_ne hji] using hj
    · intro d hd
      have hd' : cov (Function.update s.V i (s.V i + 1)) d := hd
      rcases cov_update.1 hd' with hd | rfl
      · exact ih.fresh d hd
      · rw [hev]; exact Nat.lt_irrefl _
  | prune _ _ ih => exact ⟨ih.fin, ih.fresh⟩
  | delta _ _ _ _ iha ihb => exact wf_of_join iha ihb rfl
  | full _ _ iha ihb => exact wf_of_join iha ihb rfl

/-- A vector with finite support covers finitely many dots. -/
theorem cov_finite {V : VC Dev} (h : {j | V j ≠ 0}.Finite) : {d : Dot Dev | cov V d}.Finite := by
  refine (h.biUnion fun j _ => (Set.finite_lt_nat (V j)).image (fun n => (⟨j, n⟩ : Dot Dev))).subset ?_
  rintro ⟨j, n⟩ hd
  have hd' : n < V j := hd
  simp only [Set.mem_iUnion, Set.mem_image, Set.mem_ofPred_eq]
  exact ⟨j, by omega, n, hd', rfl⟩

/-! ## E1: nothing disappears without a delete -/

/-- Every covered write is the write, or was replaced by the write, of a
maximal covered write of its record; that one is held if it is a put, and
is a delete otherwise. -/
theorem frontier [DecidableEq Dev] {s : State Dev} (hs : Reach ev s) {d : Dot Dev}
    (hd : cov s.V d) :
    ∃ k, cov s.V k ∧ Below ev d k ∧ (((ev k).put = true ∧ k ∈ s.vers) ∨ (ev k).put = false) := by
  have hi := hs.inv
  have hw := reach_wf hs
  obtain ⟨k, ⟨hk, hdk⟩, hmax⟩ := Set.Finite.exists_maximalFor (fun k => (ev k).ctx)
    {k | cov s.V k ∧ Below ev d k} ((cov_finite hw.fin).subset fun k hk => hk.1) ⟨d, hd, Or.inl rfl⟩
  have top : ∀ h, cov s.V h → ¬ Sup ev k h := by
    intro h hh hsup
    have hdh : Below ev d h := below_trans hi.ctxClosed hh hdk (Or.inr hsup)
    have hle : (ev k).ctx ≤ (ev h).ctx := fun j => hi.ctxClosed h hh k hsup.2 j
    have hge : (ev h).ctx ≤ (ev k).ctx := hmax ⟨hh, hdh⟩ hle
    exact hw.fresh k hk (cov_mono (fun j => hge j) hsup.2)
  cases hp : (ev k).put
  · exact ⟨k, hk, hdk, Or.inr hp⟩
  · refine ⟨k, hk, hdk, Or.inl ⟨hp, ?_⟩⟩
    rw [hs.vers_eq]
    exact ⟨hk, hp, top⟩

/-- **E1.** If no write a replica has seen deleted record `r`, then for every
write of `r` it has seen, it holds a version of `r`: that write itself or one
that replaced it. -/
theorem never_deleted [DecidableEq Dev] {s : State Dev} (hs : Reach ev s) {r : Rec}
    (hnodel : ∀ t, cov s.V t → (ev t).rid = r → (ev t).put = true) {d : Dot Dev}
    (hd : cov s.V d) (hr : (ev d).rid = r) :
    ∃ x ∈ s.vers, (ev x).rid = r ∧ Below ev d x := by
  obtain ⟨k, hk, hdk, h | h⟩ := frontier hs hd
  · exact ⟨k, h.2, (below_rec hdk).trans hr, hdk⟩
  · rw [hnodel k hk ((below_rec hdk).trans hr)] at h
    cases h

/-- **E1, the converse reading.** A record a replica has seen a write of and
holds no version of: the replica has seen a delete of it, made by a writer
that had seen that write (or the write is the delete). -/
theorem gone_only_by_delete [DecidableEq Dev] {s : State Dev} (hs : Reach ev s) {d : Dot Dev}
    (hd : cov s.V d) (hgone : ∀ x ∈ s.vers, (ev x).rid ≠ (ev d).rid) :
    ∃ t, cov s.V t ∧ (ev t).rid = (ev d).rid ∧ (ev t).put = false ∧ Below ev d t := by
  obtain ⟨k, hk, hdk, h | h⟩ := frontier hs hd
  · exact absurd (below_rec hdk) (hgone k h.2)
  · exact ⟨k, hk, below_rec hdk, h, hdk⟩

variable (ev) in
/-- One step of one replica (`Reach`'s constructors, seen from the replica
that moves; the sender of a delta or listing is any reachable state). -/
inductive Step [DecidableEq Dev] : State Dev → State Dev → Prop
  | commit {s : State Dev} {i : Dev} {r : Rec} {p : Bool} :
      ev ⟨i, s.V i⟩ = ⟨r, p, s.V⟩ → Step s (commit ev s i r p)
  | prune {s : State Dev} {t : Dot Dev} : t ∈ s.tombs → Step s (prune s t)
  | delta {a b : State Dev} {f : VC Dev} :
      Reach ev b → vle f a.V → vle b.H f → Step a (delta ev a b f)
  | full {a b : State Dev} : Reach ev b → Step a (full ev a b)

theorem Step.reach [DecidableEq Dev] {a a' : State Dev} (ha : Reach ev a) (h : Step ev a a') :
    Reach ev a' := by
  cases h with
  | commit hev => exact Reach.commit ha hev
  | prune ht => exact Reach.prune ha ht
  | delta hb hf hH => exact Reach.delta ha hb hf hH
  | full hb => exact Reach.full ha hb

theorem Step.vle [DecidableEq Dev] {a a' : State Dev} (h : Step ev a a') : vle a.V a'.V := by
  cases h with
  | commit _ => exact vle_update _ _
  | prune _ => exact vle_refl _
  | delta _ _ _ => exact vle_join_left _ _
  | full _ => exact vle_join_left _ _

theorem steps_reach_vle [DecidableEq Dev] {a a' : State Dev} (ha : Reach ev a)
    (h : Relation.ReflTransGen (Step ev) a a') : Reach ev a' ∧ vle a.V a'.V := by
  induction h with
  | refl => exact ⟨ha, vle_refl _⟩
  | tail _ hst ih => exact ⟨hst.reach ih.1, vle_trans ih.2 hst.vle⟩

/-- **E1 along an execution.** A version a replica holds keeps a successor
(itself or a version that replaced it) through any later steps of that
replica, unless the replica has by then seen a delete of the record. -/
theorem held_stays [DecidableEq Dev] {a a' : State Dev} (ha : Reach ev a)
    (h : Relation.ReflTransGen (Step ev) a a') {x : Dot Dev} (hx : x ∈ a.vers)
    (hnodel : ∀ t, cov a'.V t → (ev t).rid = (ev x).rid → (ev t).put = true) :
    ∃ y ∈ a'.vers, (ev y).rid = (ev x).rid ∧ Below ev x y := by
  obtain ⟨ha', hle⟩ := steps_reach_vle ha h
  exact never_deleted ha' hnodel (cov_mono hle (ha.inv.vers_cov hx)) rfl

/-! ## E3: pairing loses nothing -/

theorem vjoin_zero (v : VC Dev) : vjoin vzero v = v := by
  funext j; simp only [vjoin, vzero]; omega

theorem vjoin_self (v : VC Dev) : vjoin v v = v := by
  funext j; simp only [vjoin]; omega

/-- **E3, as pairing is today.** An empty replica that takes in an existing
one holds exactly its vector and versions. -/
theorem join_empty [DecidableEq Dev] {a : State Dev} (ha : Reach ev a) :
    (sync ev init a).V = a.V ∧ (sync ev init a).vers = a.vers := by
  have hV : (sync ev init a).V = a.V := by rw [sync_V]; exact vjoin_zero _
  exact ⟨hV, by rw [(Reach.init.sync ha).vers_eq, hV, ← ha.vers_eq]⟩

/-- **E3, both ways.** After the joiner pulls and the existing replica pulls
back, both have exactly what the existing replica had: nothing is lost,
nothing is added. -/
theorem pair_empty [DecidableEq Dev] {a : State Dev} (ha : Reach ev a) :
    let e := sync ev init a
    let a' := sync ev a e
    e.V = a.V ∧ e.vers = a.vers ∧ a'.V = a.V ∧ a'.vers = a.vers := by
  intro e a'
  obtain ⟨he, hev⟩ := join_empty ha
  have hV : a'.V = a.V := by
    show (sync ev a (sync ev init a)).V = a.V
    rw [sync_V, he, vjoin_self]
  exact ⟨he, hev, hV, by rw [(ha.sync (Reach.init.sync ha)).vers_eq, hV, ← ha.vers_eq]⟩

/-- A version held before an exchange is held after it, unless the other
side had already made or seen a write that replaced it. -/
theorem kept_or_replaced_by_other [DecidableEq Dev] {a b : State Dev} (ha : Reach ev a)
    (hb : Reach ev b) {x : Dot Dev} (hx : x ∈ a.vers) :
    x ∈ (sync ev a b).vers ∨ ∃ h, cov b.V h ∧ ¬ cov a.V h ∧ Sup ev x h := by
  rw [(ha.sync hb).vers_eq, sync_V]
  rw [ha.vers_eq] at hx
  obtain ⟨hcx, hpx, hsx⟩ := hx
  by_contra hno
  push Not at hno
  obtain ⟨hnl, hno⟩ := hno
  apply hnl
  refine ⟨cov_mono (vle_join_left _ _) hcx, hpx, fun h hh hsup => ?_⟩
  rcases cov_join.1 hh with hh | hh
  · exact hsx h hh hsup
  · exact hno h hh (fun hha => hsx h hha hsup) hsup

/-- **E3, two non-empty replicas of one library** (`sync_both_ways` and E1).
After one exchange each way both hold the same versions, a version of
either side is gone only behind a write the other side had made or seen
before the exchange, and a record of either side is gone only behind a
delete one of them had seen. -/
theorem pair_nothing_lost [DecidableEq Dev] {a b : State Dev} (ha : Reach ev a) (hb : Reach ev b) :
    let a' := sync ev a b
    let b' := sync ev b a'
    a'.V = b'.V ∧ a'.vers = b'.vers ∧ a'.V = vjoin a.V b.V ∧
    (∀ x ∈ a.vers, x ∈ a'.vers ∨ ∃ h, cov b.V h ∧ ¬ cov a.V h ∧ Sup ev x h) ∧
    (∀ x ∈ b.vers, x ∈ b'.vers ∨ ∃ h, cov a.V h ∧ ¬ cov b.V h ∧ Sup ev x h) ∧
    (∀ x, x ∈ a.vers ∨ x ∈ b.vers →
      (∃ y ∈ a'.vers, (ev y).rid = (ev x).rid ∧ Below ev x y) ∨
      ∃ t, (cov a.V t ∨ cov b.V t) ∧ (ev t).rid = (ev x).rid ∧ (ev t).put = false ∧
        Below ev x t) := by
  intro a' b'
  obtain ⟨hV, hvers⟩ := sync_both_ways ha hb
  have ra' : Reach ev a' := ha.sync hb
  have hVa : a'.V = vjoin a.V b.V := sync_V a b
  refine ⟨hV, hvers, hVa, fun x hx => ?_, fun x hx => ?_, fun x hx => ?_⟩
  · rcases kept_or_replaced_by_other ha hb hx with h | h
    · exact Or.inl h
    · exact Or.inr h
  · -- `b'` took in `a'`; what `a'` covers beyond `b` comes from `a`.
    have h1 := kept_or_replaced_by_other hb ra' hx
    rcases h1 with h1 | ⟨h, hh, hnb, hsup⟩
    · exact Or.inl h1
    · rw [hVa] at hh
      exact Or.inr ⟨h, (cov_join.1 hh).resolve_right hnb, hnb, hsup⟩
  · have hcx : cov a'.V x := by
      rw [hVa]
      rcases hx with hx | hx
      · exact cov_join.2 (Or.inl (ha.inv.vers_cov hx))
      · exact cov_join.2 (Or.inr (hb.inv.vers_cov hx))
    obtain ⟨k, hk, hxk, h | h⟩ := frontier ra' hcx
    · exact Or.inl ⟨k, h.2, below_rec hxk, hxk⟩
    · rw [hVa] at hk
      exact Or.inr ⟨k, cov_join.1 hk, below_rec hxk, h, hxk⟩

/-! ## E4(a): sync makes no entries -/

/-- Every covered dot was issued by a `commit` of some device from some
reachable state: the writer's dot and vector are those of that state. -/
theorem reach_issued [DecidableEq Dev] {s : State Dev} (h : Reach ev s) :
    ∀ d, cov s.V d → ∃ s0 : State Dev, Reach ev s0 ∧ d = ⟨d.dev, s0.V d.dev⟩ ∧
      ev d = ⟨(ev d).rid, (ev d).put, s0.V⟩ := by
  induction h with
  | init => exact fun d hd => absurd hd (not_cov_zero d)
  | @commit s i r p hs hev ih =>
    intro d hd
    have hd' : cov (Function.update s.V i (s.V i + 1)) d := hd
    rcases cov_update.1 hd' with hd | rfl
    · exact ih d hd
    · exact ⟨s, hs, rfl, by rw [hev]⟩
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

/-- **E4(a).** Every held version is a put that some device committed (with
`Reach.commit`'s premise: it is the next dot of a reachable state and its
writer's vector is that state's). -/
theorem held_was_committed [DecidableEq Dev] {s : State Dev} (hs : Reach ev s) {x : Dot Dev}
    (hx : x ∈ s.vers) :
    ∃ s0 : State Dev, Reach ev s0 ∧ x = ⟨x.dev, s0.V x.dev⟩ ∧ ev x = ⟨(ev x).rid, true, s0.V⟩ ∧
      Reach ev (commit ev s0 x.dev (ev x).rid true) := by
  have hput : (ev x).put = true := by rw [hs.vers_eq] at hx; exact hx.2.1
  obtain ⟨s0, hs0, hd, hev⟩ := reach_issued hs x (hs.inv.vers_cov hx)
  rw [hput] at hev
  refine ⟨s0, hs0, hd, hev, Reach.commit hs0 ?_⟩
  rw [← hev, ← hd]

/-- **E4(a).** An exchange makes no version: what it holds after, one of the
two sides held before. -/
theorem sync_vers_sub [DecidableEq Dev] (a b : State Dev) {x : Dot Dev}
    (hx : x ∈ (sync ev a b).vers) : x ∈ a.vers ∨ x ∈ b.vers := by
  unfold sync at hx
  split at hx
  · rcases hx with ⟨h, _⟩ | ⟨_, ⟨h, _⟩ | ⟨h, _⟩ | ⟨h, _⟩⟩
    · exact Or.inl h
    · exact Or.inl h
    · exact Or.inl h
    · exact Or.inr h
  · rcases hx with ⟨h, _⟩ | ⟨_, ⟨h, _⟩ | ⟨h, _⟩ | ⟨⟨h, _⟩, _⟩⟩
    · exact Or.inl h
    · exact Or.inl h
    · exact Or.inl h
    · exact Or.inr h

/-- **E4(a).** …and so no record id: every record held after an exchange was
held by one of the sides. -/
theorem sync_rids_sub [DecidableEq Dev] (a b : State Dev) {r : Rec}
    (hr : ∃ x ∈ (sync ev a b).vers, (ev x).rid = r) :
    (∃ x ∈ a.vers, (ev x).rid = r) ∨ (∃ x ∈ b.vers, (ev x).rid = r) := by
  obtain ⟨x, hx, hxr⟩ := hr
  rcases sync_vers_sub a b hx with h | h
  · exact Or.inl ⟨x, h, hxr⟩
  · exact Or.inr ⟨x, h, hxr⟩

end Store

/-! ## E4(a): one record, one entry -/

section Entry
open SyncModel.Merge
variable {Dev Rec K E V S : Type} [LinearOrder S] {ev : Dot Dev → Event Dev Rec}

/-- **E4(a).** The entry shown for record `r` is the merge of its held
versions' plaintexts (`pay`). However the siblings are listed, and on every
replica with the same vector, it is one and the same document. -/
theorem same_entry [DecidableEq Dev] {a b : State Dev} (ha : Reach ev a) (hb : Reach ev b)
    (hV : a.V = b.V) (pay : Dot Dev → Doc K E V S) {r : Rec} {x y : Dot Dev} {xs ys : List (Dot Dev)}
    (hla : ∀ z, z ∈ x :: xs ↔ z ∈ a.vers ∧ (ev z).rid = r)
    (hlb : ∀ z, z ∈ y :: ys ↔ z ∈ b.vers ∧ (ev z).rid = r)
    (hu : Uniq ((x :: xs).map pay)) :
    Merge.merge (pay x) (xs.map pay) = Merge.merge (pay y) (ys.map pay) := by
  have hab : a.vers = b.vers := converge ha hb hV
  refine merge_congr hu fun z => ?_
  change z ∈ (x :: xs).map pay ↔ z ∈ (y :: ys).map pay
  simp only [List.mem_map]
  constructor
  · rintro ⟨w, hw, rfl⟩
    exact ⟨w, (hlb w).2 (hab ▸ (hla w).1 hw), rfl⟩
  · rintro ⟨w, hw, rfl⟩
    exact ⟨w, (hla w).2 (hab ▸ (hlb w).1 hw), rfl⟩

end Entry

/-! ## E4(b), E2: equal content under two record ids stays two entries -/

section Duplicate

/-- Two devices (`false`, `true`) each add a picture: record `0` and record
`1`. Every other dot is unused. -/
def cxEv : Dot Bool → Event Bool Nat
  | ⟨false, 0⟩ => ⟨0, true, vzero⟩
  | ⟨true, 0⟩ => ⟨1, true, vzero⟩
  | _ => ⟨2, false, vzero⟩

/-- The two additions carry the same file (the model has no payload: this is
what the two devices sealed). -/
def cxContent : Dot Bool → String := fun _ => "IMG_0001.jpg, the same bytes"

def cxA : State Bool := commit cxEv init false 0 true
def cxB : State Bool := commit cxEv init true 1 true
noncomputable def cxA' : State Bool := sync cxEv cxA cxB
noncomputable def cxB' : State Bool := sync cxEv cxB cxA'

theorem cxA_reach : Reach cxEv cxA := Reach.commit Reach.init rfl
theorem cxB_reach : Reach cxEv cxB := Reach.commit Reach.init rfl

theorem cx_mem {s : State Bool} (hs : Reach cxEv s) (hV : ∀ j, s.V j = 1) (x : Dot Bool)
    (hx : x.n = 0) : x ∈ s.vers := by
  rw [hs.vers_eq]
  rcases x with ⟨xd, xn⟩
  simp only at hx
  subst hx
  refine ⟨by show 0 < s.V xd; rw [hV]; omega, by cases xd <;> rfl, ?_⟩
  rintro ⟨hd, hn⟩ hh hsup
  have hn0 : hn = 0 := by
    have : hn < s.V hd := hh
    rw [hV] at this; omega
  subst hn0
  have h2 := hsup.2
  cases hd <;> exact absurd h2 (not_cov_zero _)

/-- **E4(b) and E2 do not hold today.** After the two devices sync both ways,
both hold both additions: two records, two entries, the same content. -/
theorem cx_duplicate :
    let x : Dot Bool := ⟨false, 0⟩
    let y : Dot Bool := ⟨true, 0⟩
    Reach cxEv cxA' ∧ Reach cxEv cxB' ∧
    x ∈ cxA'.vers ∧ y ∈ cxA'.vers ∧ x ∈ cxB'.vers ∧ y ∈ cxB'.vers ∧
    (cxEv x).rid ≠ (cxEv y).rid ∧ cxContent x = cxContent y := by
  intro x y
  have ra : Reach cxEv cxA' := cxA_reach.sync cxB_reach
  have rb : Reach cxEv cxB' := cxB_reach.sync ra
  have hVa : ∀ j, cxA'.V j = 1 := by
    intro j
    show (sync cxEv cxA cxB).V j = 1
    rw [sync_V]; cases j <;> rfl
  have hVb : ∀ j, cxB'.V j = 1 := by
    intro j
    show (sync cxEv cxB cxA').V j = 1
    rw [sync_V]; simp only [vjoin, hVa]; cases j <;> rfl
  exact ⟨ra, rb, cx_mem ra hVa x rfl, cx_mem ra hVa y rfl, cx_mem rb hVb x rfl,
    cx_mem rb hVb y rfl, by decide, rfl⟩

end Duplicate

/-! ## E5(a): another device's older write never shows over the user's -/

section Edit
open SyncModel.Merge
variable {K E V S : Type} [LinearOrder S]

theorem mem_append_lift {d y z : Doc K E V S} {xs : List (Doc K E V S)} (hz : z ∈ d :: xs) :
    z ∈ d :: (xs ++ [y]) := by
  simp only [List.mem_cons, List.mem_append] at hz ⊢
  tauto

/-- Adding a sibling whose `f` is not above the current largest leaves the
largest unchanged. -/
theorem top_append_le (f : Doc K E V S → S) {d y : Doc K E V S} {xs : List (Doc K E V S)}
    (hy : f y ≤ top f d xs) : top f d (xs ++ [y]) = top f d xs := by
  apply top_eq
  · intro z hz
    rcases List.mem_cons.1 hz with rfl | hz
    · exact top_ge f z xs (List.mem_cons_self ..)
    rcases List.mem_append.1 hz with hz | hz
    · exact top_ge f d xs (List.mem_cons_of_mem _ hz)
    · rw [List.mem_singleton.1 hz]; exact hy
  · obtain ⟨z, hz, hfz⟩ := top_mem f d xs
    exact ⟨z, mem_append_lift hz, hfz⟩

/-- **E5(a).** A version arriving from another device whose stamp for field
`k` is not later than the one shown leaves field `k` on screen as it was:
same value, same stamp. (Siblings are a set, `merge_congr`: appending is
any position.) -/
theorem older_never_changes {d y : Doc K E V S} {xs : List (Doc K E V S)} {k : K}
    (hu : Uniq (d :: (xs ++ [y]))) (hold : y.h k ≤ (Merge.merge d xs).h k) :
    (Merge.merge d (xs ++ [y])).val k = (Merge.merge d xs).val k ∧
      (Merge.merge d (xs ++ [y])).h k = (Merge.merge d xs).h k := by
  have htop : top (·.h k) d (xs ++ [y]) = top (·.h k) d xs := top_append_le (·.h k) hold
  refine ⟨?_, htop⟩
  have hw := winner_mem k d xs
  refine merge_val hu (mem_append_lift hw) ?_
  show (winner k d xs).h k = top (·.h k) d (xs ++ [y])
  rw [htop, winner_top]

/-- The same for a tag or folder membership: an incoming version whose add
and remove stamps for `e` are not later than the shown ones does not change
whether `e` is shown. -/
theorem older_never_changes_elem {d y : Doc K E V S} {xs : List (Doc K E V S)} {e : E}
    (hadd : y.add e ≤ (Merge.merge d xs).add e) (hrem : y.rem e ≤ (Merge.merge d xs).rem e) :
    (Merge.merge d (xs ++ [y])).add e = (Merge.merge d xs).add e ∧
      (Merge.merge d (xs ++ [y])).rem e = (Merge.merge d xs).rem e :=
  ⟨top_append_le (·.add e) hadd, top_append_le (·.rem e) hrem⟩

/-- `z` still carries the user's write `v` at stamp `s` to field `k`, or a
later-stamped write to `k`. -/
def Keeps (k : K) (s : S) (v : V) (z : Doc K E V S) : Prop :=
  s < z.h k ∨ (z.h k = s ∧ z.val k = v)

/-- If one sibling keeps the user's write, the screen shows it or a
later-stamped write. -/
theorem keeps_merge {d z : Doc K E V S} {xs : List (Doc K E V S)} {k : K} {s : S} {v : V}
    (hu : Uniq (d :: xs)) (hz : z ∈ d :: xs) (hk : Keeps k s v z) : Keeps k s v (Merge.merge d xs) := by
  have hle : z.h k ≤ (Merge.merge d xs).h k := top_ge (·.h k) d xs hz
  rcases hk with hlt | ⟨heq, hv⟩
  · exact Or.inl (lt_of_lt_of_le hlt hle)
  · rcases lt_or_eq_of_le hle with hlt | heq'
    · exact Or.inl (heq ▸ hlt)
    · exact Or.inr ⟨heq'.symm.trans heq, (merge_val hu hz heq').trans hv⟩

/-- A write made on top of a merge that keeps the user's write keeps it. -/
theorem keeps_apply [DecidableEq K] [DecidableEq E] {m : Doc K E V S} {k : K} {s s' : S} {v : V}
    (hab : Above s' m) (hk : Keeps k s v m) (op : Op K E V) : Keeps k s v (apply op m s') := by
  cases op with
  | set k0 v0 =>
    by_cases hk0 : k = k0
    · subst hk0
      left
      have hlt := hab.1 k
      have : (apply (Op.set k v0) m s').h k = s' := (apply_set_self m k v0 s').1
      rw [this]
      rcases hk with h | ⟨h, _⟩
      · exact lt_trans h hlt
      · exact h ▸ hlt
    · simpa [Keeps, apply, Function.update_of_ne hk0] using hk
  | add e => exact hk
  | rem e => exact hk

/-- **E5(a), across devices.** A version another device wrote after merging
siblings one of which kept the user's write (it had seen the user's write)
keeps it too: it carries the user's value or a later-stamped one. -/
theorem keeps_write [OrderBot S] [DecidableEq K] [DecidableEq E] {H : List (Doc K E V S)}
    (hH : Hist H) {d z : Doc K E V S} {xs : List (Doc K E V S)}
    (hsub : ∀ y ∈ d :: xs, y ∈ H) (hz : z ∈ d :: xs) {k : K} {s s' : S} {v : V}
    (hk : Keeps k s v z) (hab : Above s' (Merge.merge d xs)) (op : Op K E V) :
    Keeps k s v (apply op (Merge.merge d xs) s') :=
  keeps_apply hab (keeps_merge (fun a ha b hb => hH.uniq a (hsub a ha) b (hsub b hb)) hz hk) op

/-- **E5(a), the user's own screen.** The user wrote `v` at stamp `s` to
field `k`; among the siblings is that write or a version that kept it. The
screen then shows `v`, unless some sibling has a strictly later stamp for
`k`, which is then what the screen's stamp is. -/
theorem user_write_shown [OrderBot S] [DecidableEq K] [DecidableEq E] {H : List (Doc K E V S)}
    (hH : Hist H) {d z : Doc K E V S} {xs : List (Doc K E V S)}
    (hsub : ∀ y ∈ d :: xs, y ∈ H) (hz : z ∈ d :: xs) {k : K} {s : S} {v : V}
    (hk : Keeps k s v z) :
    (Merge.merge d xs).val k = v ∨ ∃ w ∈ d :: xs, s < w.h k ∧ w.h k = (Merge.merge d xs).h k := by
  rcases keeps_merge (fun a ha b hb => hH.uniq a (hsub a ha) b (hsub b hb)) hz hk with h | h
  · right
    obtain ⟨w, hw, hwk⟩ := top_mem (·.h k) d xs
    exact ⟨w, hw, hwk ▸ h, hwk⟩
  · exact Or.inl h.2

end Edit

/-! ## E5: "older" is stamp order, not real time -/

section Clock
open SyncModel.Merge

/-- One field (`Unit`), no tags (`Empty`), stamps `Nat`. -/
abbrev CDoc := Doc Unit Empty String Nat

def cx0 : CDoc := ⟨fun _ => "", fun _ => 0, Empty.elim, Empty.elim⟩
/-- Device B, whose clock runs ahead, renames at 10:00 real time; its stamp is 100. -/
def cxOld : CDoc := apply (.set () "B, at 10:00") (Merge.merge cx0 []) 100
/-- Device A renames at 10:05 real time, not having seen B's edit; its stamp is 5. -/
def cxNew : CDoc := apply (.set () "A, at 10:05") (Merge.merge cx0 []) 5
/-- Real time of B's and A's writes, in minutes after midnight (not part of
the system: the stamps are all the merge sees). -/
def cxTimeOld : Nat := 600
def cxTimeNew : Nat := 605

theorem cx_hist : Hist [cxNew, cxOld, cx0] := by
  unfold cxNew cxOld
  refine Hist.write _ 5 (Hist.write _ 100 (Hist.init cx0) ?_ ?_ ?_) ?_ ?_ ?_
  · intro y hy; simpa using hy
  · exact ⟨fun k => by cases k; decide, fun e => e.elim, fun e => e.elim⟩
  · intro y hy k; simp only [List.mem_singleton] at hy; subst hy; cases k; decide
  · intro y hy; simp only [List.mem_singleton] at hy; subst hy; simp
  · exact ⟨fun k => by cases k; decide, fun e => e.elim, fun e => e.elim⟩
  · intro y hy k
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hy
    cases k; rcases hy with rfl | rfl <;> decide

/-- **The clock caveat.** Both edits are siblings after a sync; the screen
shows B's, made five minutes earlier in real time, on both devices and in
either order, because B's stamp is larger. -/
theorem cx_clock_ahead :
    cxTimeOld < cxTimeNew ∧ cxNew.h () < cxOld.h () ∧
    (Merge.merge cxNew [cxOld]).val () = "B, at 10:00" ∧
    (Merge.merge cxOld [cxNew]).val () = "B, at 10:00" := by
  refine ⟨by decide, by decide, rfl, rfl⟩

end Clock

end SyncModel.UserProps
