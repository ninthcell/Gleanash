import SyncModel.UserProps

/-!
# One model for the store and the screen (E5(a), M2, M3 with E1)

`Store.lean` says which versions a replica holds; `Merge.lean` says what the
screen shows of a set of siblings. Until now the user-level propositions were
stated on each separately and joined in prose (`notes/user-props.md`). Here
both live in one model.

**The model.** Next to the store's history `ev` (record, put/delete, writer's
vector per dot) every dot has a document `doc` (`Merge.Doc`: fields with
stamps, element add/remove stamps). `JReach` is `Store.Reach` with one more
premise on each put (`Written`): the document a device commits for record `r`
is an edit (`Edited`: zero or more ops, each stamped above the document it is
applied to) of the merge of versions that device holds at that moment, among
them every held version of `r`. This is `Session::edit_items`: `item_doc`
merges the held siblings (`merge_item`), `dedupe::plan_edit` merges the
entry's other records too, the edit ticks the clock for each field it sets,
and `Store.commit` replaces the record's versions by the new one. With nothing
held the edit applies to the blank document (a new record). `SUniq` is the one
assumption: a stamp names one value. `Merge.Hist.uniq` proves it for any
history of fresh stamps; `suniq_of_hist` turns one history of all versions
(the reading of `Dedupe.plan_edit_hist`) into `SUniq`, and `written_hist`
shows a one-op commit with a fresh stamp is a `Hist.write`.

**Results.**
- `JReach.reach`: every joint state is a store state, so `Store.lean`'s and
  `UserProps.lean`'s theorems (E1 `never_deleted`, `converge`, …) hold here.
- `JReach.carries` (the invariant): every held version keeps every field
  write of every version it replaced (same value at the same stamp, or a later
  stamp), and every add and remove stamp, unless the replacing writer had seen
  a deletion of the record made after that version.
- `screen_congr`: the screen of a record on a replica is a function of the
  replica (any enumeration of the held siblings gives the same document).
- `fate`, `field_fate`, `elem_fate`: **the user-level proposition over one
  model.** A put `d` a replica has seen either was deleted (the replica has
  seen a deletion of the record by a device that had seen `d`), or the record
  is on screen and, for every field, the screen shows `d`'s value at `d`'s
  stamp or the value of a held version with a strictly later stamp for that
  field; an element `d` added is shown, or a held version removed it with a
  later stamp.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Joint

open SyncModel SyncModel.UserProps

variable {Dev Rec K E V S : Type} [LinearOrder S] [OrderBot S] [DecidableEq K] [DecidableEq E]

/-- The screen of a list of siblings: their merge, or the blank document. -/
def mergeOf (doc : Dot Dev → Merge.Doc K E V S) (blank : Merge.Doc K E V S) :
    List (Dot Dev) → Merge.Doc K E V S
  | [] => blank
  | y :: ys => Merge.merge (doc y) (ys.map doc)

variable (ev : Dot Dev → Event Dev Rec) (doc : Dot Dev → Merge.Doc K E V S)
  (blank : Merge.Doc K E V S)

/-- `n` is `m` after zero or more ops, each stamped above the document it is
applied to (an edit that sets several fields ticks the clock for each). -/
inductive Edited : Merge.Doc K E V S → Merge.Doc K E V S → Prop
  | refl (m : Merge.Doc K E V S) : Edited m m
  | step {m n : Merge.Doc K E V S} (op : Merge.Op K E V) (t : S) :
      Merge.Above t m → Edited (Merge.apply op m t) n → Edited m n

/-- `sib` lists exactly the held versions of `r`. -/
def Enum (s : State Dev) (r : Rec) (sib : List (Dot Dev)) : Prop :=
  ∀ y, y ∈ sib ↔ y ∈ s.vers ∧ (ev y).rid = r

/-- What a commit of a put of `r` on replica `s` writes as the document of
`x`: an edit of the merge of held versions that include every held version
of `r` (and, for a deduplicated entry, those of the entry's other records:
`dedupe::plan_edit`). -/
def Written (s : State Dev) (r : Rec) (x : Dot Dev) : Prop :=
  ∃ sib, (∀ y, y ∈ s.vers → (ev y).rid = r → y ∈ sib) ∧ (∀ y ∈ sib, y ∈ s.vers) ∧
    Edited (mergeOf doc blank sib) (doc x)

/-- A stamp names one value (over the versions, i.e. puts; across records, as
`Dedupe.plan_edit_hist` reads one history of all records). -/
def SUniq : Prop :=
  ∀ x y, (ev x).put = true → (ev y).put = true →
    ∀ k, (doc x).h k = (doc y).h k → (doc x).val k = (doc y).val k

/-- `Store.Reach` with the documents. -/
inductive JReach [DecidableEq Dev] : State Dev → Prop
  | init : JReach init
  | commit {s : State Dev} {i : Dev} {r : Rec} {p : Bool} :
      JReach s → ev ⟨i, s.V i⟩ = ⟨r, p, s.V⟩ → (p = true → Written ev doc blank s r ⟨i, s.V i⟩) →
      JReach (commit ev s i r p)
  | prune {s : State Dev} {t : Dot Dev} : JReach s → t ∈ s.tombs → JReach (prune s t)
  | delta {a b : State Dev} {f : VC Dev} :
      JReach a → JReach b → vle f a.V → vle b.H f → JReach (delta ev a b f)
  | full {a b : State Dev} : JReach a → JReach b → JReach (full ev a b)

variable {ev doc blank}

theorem JReach.reach [DecidableEq Dev] {s : State Dev} (h : JReach ev doc blank s) : Reach ev s := by
  induction h with
  | init => exact Reach.init
  | commit _ hev _ ih => exact Reach.commit ih hev
  | prune _ ht ih => exact Reach.prune ih ht
  | delta _ _ hf hH iha ihb => exact Reach.delta iha ihb hf hH
  | full _ _ iha ihb => exact Reach.full iha ihb

/-- One history holding every version's document gives `SUniq`. -/
theorem suniq_of_hist {H : List (Merge.Doc K E V S)} (hH : Merge.Hist H)
    (hmem : ∀ x, (ev x).put = true → doc x ∈ H) : SUniq ev doc := by
  intro x y hx hy k hk
  exact hH.uniq _ (hmem x hx) _ (hmem y hy) k hk

/-- A one-op commit on versions that are in a history, with a fresh stamp,
extends that history: `Written` is `Hist.write`. -/
theorem written_hist {H : List (Merge.Doc K E V S)} (hH : Merge.Hist H) {sib : List (Dot Dev)}
    (hne : sib ≠ []) (hsub : ∀ y ∈ sib, doc y ∈ H) {op : Merge.Op K E V} {t : S}
    (hab : Merge.Above t (mergeOf doc blank sib)) (hfresh : ∀ y ∈ H, ∀ k, y.h k ≠ t) :
    Merge.Hist (Merge.apply op (mergeOf doc blank sib) t :: H) := by
  cases sib with
  | nil => exact absurd rfl hne
  | cons y0 ys =>
    refine Merge.Hist.write op t hH ?_ hab hfresh
    intro y hy
    rcases List.mem_cons.1 hy with rfl | hy
    · exact hsub y0 (List.mem_cons_self ..)
    · obtain ⟨z, hz, rfl⟩ := List.mem_map.1 hy
      exact hsub z (List.mem_cons_of_mem _ hz)

/-! ## Keeping a write -/

/-- `b` keeps every write of `a`: each field shows `a`'s value at `a`'s stamp
or has a later stamp; add and remove stamps are at least `a`'s. -/
def KeepsAll (a b : Merge.Doc K E V S) : Prop :=
  (∀ k, Keeps k (a.h k) (a.val k) b) ∧ (∀ e, a.add e ≤ b.add e) ∧ (∀ e, a.rem e ≤ b.rem e)

theorem KeepsAll.refl (a : Merge.Doc K E V S) : KeepsAll a a :=
  ⟨fun _ => Or.inr ⟨rfl, rfl⟩, fun _ => le_rfl, fun _ => le_rfl⟩

theorem KeepsAll.trans {a b c : Merge.Doc K E V S} (hab : KeepsAll a b) (hbc : KeepsAll b c) :
    KeepsAll a c := by
  refine ⟨fun k => ?_, fun e => le_trans (hab.2.1 e) (hbc.2.1 e),
    fun e => le_trans (hab.2.2 e) (hbc.2.2 e)⟩
  rcases hab.1 k with h | ⟨h1, h2⟩
  · left
    rcases hbc.1 k with h' | ⟨h1', _⟩
    · exact lt_trans h h'
    · rw [h1']; exact h
  · rw [← h1, ← h2]; exact hbc.1 k

theorem keepsAll_merge {d z : Merge.Doc K E V S} {xs : List (Merge.Doc K E V S)}
    (hu : Merge.Uniq (d :: xs)) (hz : z ∈ d :: xs) : KeepsAll z (Merge.merge d xs) :=
  ⟨fun _ => keeps_merge hu hz (Or.inr ⟨rfl, rfl⟩), fun e => Merge.top_ge (·.add e) d xs hz,
    fun e => Merge.top_ge (·.rem e) d xs hz⟩

theorem keepsAll_apply {m : Merge.Doc K E V S} {t : S} (hab : Merge.Above t m)
    (op : Merge.Op K E V) : KeepsAll m (Merge.apply op m t) := by
  refine ⟨fun _ => keeps_apply hab (Or.inr ⟨rfl, rfl⟩) op, fun e => ?_, fun e => ?_⟩
  · cases op with
    | add e0 =>
      by_cases he : e = e0
      · subst he; simp only [Merge.apply, Function.update_self]; exact le_of_lt (hab.2.1 e)
      · simp [Merge.apply, he]
    | set _ _ => simp [Merge.apply]
    | rem _ => simp [Merge.apply]
  · cases op with
    | rem e0 =>
      by_cases he : e = e0
      · subst he; simp only [Merge.apply, Function.update_self]; exact le_of_lt (hab.2.2 e)
      · simp [Merge.apply, he]
    | set _ _ => simp [Merge.apply]
    | add _ => simp [Merge.apply]

theorem keepsAll_edited {m n : Merge.Doc K E V S} (h : Edited m n) : KeepsAll m n := by
  induction h with
  | refl m => exact KeepsAll.refl m
  | step op t hab _ ih => exact (keepsAll_apply hab op).trans ih

/-- Siblings whose documents agree on stamps. -/
def SibUniq (doc : Dot Dev → Merge.Doc K E V S) (sib : List (Dot Dev)) : Prop :=
  ∀ x ∈ sib, ∀ y ∈ sib, ∀ k, (doc x).h k = (doc y).h k → (doc x).val k = (doc y).val k

theorem uniq_map {sib : List (Dot Dev)} {y0 : Dot Dev} {ys : List (Dot Dev)} (he : sib = y0 :: ys)
    (hu : SibUniq doc sib) : Merge.Uniq (doc y0 :: ys.map doc) := by
  subst he
  intro a ha b hb k hk
  rw [show doc y0 :: ys.map doc = (y0 :: ys).map doc from rfl] at ha hb
  obtain ⟨x, hx, rfl⟩ := List.mem_map.1 ha
  obtain ⟨y, hy, rfl⟩ := List.mem_map.1 hb
  exact hu x hx y hy k hk

theorem keepsAll_mergeOf {sib : List (Dot Dev)} (hu : SibUniq doc sib) {y : Dot Dev} (hy : y ∈ sib) :
    KeepsAll (doc y) (mergeOf doc blank sib) := by
  cases sib with
  | nil => simp at hy
  | cons y0 ys =>
    apply keepsAll_merge (uniq_map rfl hu)
    rw [show doc y0 :: ys.map doc = (y0 :: ys).map doc from rfl]
    exact List.mem_map_of_mem hy

/-! ## The invariant -/

section Inv
variable [DecidableEq Dev]

theorem held_put {s : State Dev} (hs : Reach ev s) {x : Dot Dev} (hx : x ∈ s.vers) :
    (ev x).put = true := by
  rw [hs.inv.vers_eq] at hx; exact hx.2.1

theorem sib_uniq (hu : SUniq ev doc) {s : State Dev} (hs : Reach ev s)
    {sib : List (Dot Dev)} (hsub : ∀ y ∈ sib, y ∈ s.vers) : SibUniq doc sib :=
  fun x hx y hy k hk => hu x y (held_put hs (hsub x hx)) (held_put hs (hsub y hy)) k hk

theorem Enum.sub {s : State Dev} {r : Rec} {sib : List (Dot Dev)} (he : Enum ev s r sib) :
    ∀ y ∈ sib, y ∈ s.vers :=
  fun y hy => ((he y).1 hy).1

variable (ev doc) in
/-- `x` keeps every put it replaced, unless its writer had seen a deletion of
the record made after that put. -/
def Carries (x : Dot Dev) : Prop :=
  ∀ d, Sup ev d x → (ev d).put = true →
    (∀ t, cov (ev x).ctx t → (ev t).put = false → ¬ Sup ev d t) → KeepsAll (doc d) (doc x)

/-- On a replica whose held versions carry what they replaced: a seen put not
deleted after it has a held version of its record that keeps it. -/
theorem held_keeps {s : State Dev} (hs : Reach ev s) (hc : ∀ x ∈ s.vers, Carries ev doc x)
    {d : Dot Dev} (hd : cov s.V d) (hput : (ev d).put = true)
    (hnodel : ∀ t, cov s.V t → (ev t).put = false → ¬ Sup ev d t) :
    ∃ k ∈ s.vers, (ev k).rid = (ev d).rid ∧ KeepsAll (doc d) (doc k) := by
  obtain ⟨k, hk, hdk, h | h⟩ := frontier hs hd
  · refine ⟨k, h.2, below_rec hdk, ?_⟩
    rcases hdk with rfl | hsup
    · exact KeepsAll.refl _
    · apply hc k h.2 d hsup hput
      intro t ht htp hst
      exact hnodel t (cov_mono (hs.inv.closed k hk) ht) htp hst
  · exfalso
    rcases hdk with rfl | hsup
    · rw [hput] at h; cases h
    · exact hnodel k hk h hsup

theorem merge_vers_sub {a : State Dev} {bV : VC Dev} {bvers btombs : Set (Dot Dev)}
    {ids : Rec → Prop} {H : VC Dev} {x : Dot Dev}
    (hx : x ∈ (SyncModel.merge ev a bV bvers btombs ids H).vers) : x ∈ a.vers ∨ x ∈ bvers := by
  simp only [SyncModel.merge, Set.mem_ofPred_eq] at hx
  tauto

theorem JReach.carries (hu : SUniq ev doc) {s : State Dev} (h : JReach ev doc blank s) :
    ∀ x ∈ s.vers, Carries ev doc x := by
  induction h with
  | init => intro x hx; simp [SyncModel.init] at hx
  | @commit s i r p hs hev hw ih =>
    intro x hx
    simp only [SyncModel.commit, Set.mem_ofPred_eq] at hx
    rcases hx with ⟨hx, _⟩ | ⟨rfl, hp⟩
    · exact ih x hx
    · obtain ⟨sib, hall, hsub, hed⟩ := hw hp
      have hsr := hs.reach
      intro d hsup hput hnodel
      unfold Sup at hsup
      rw [hev] at hsup hnodel
      obtain ⟨hrd, hcov⟩ := hsup
      obtain ⟨k, hk, hkr, hkeep⟩ := held_keeps hsr ih hcov hput hnodel
      have hks : k ∈ sib := hall k hk (hkr.trans hrd.symm)
      exact hkeep.trans ((keepsAll_mergeOf (sib_uniq hu hsr hsub) hks).trans (keepsAll_edited hed))
  | prune _ _ ih => intro x hx; exact ih x hx
  | delta _ _ _ _ iha ihb =>
    intro x hx
    rcases merge_vers_sub hx with hx | hx
    · exact iha x hx
    · exact ihb x hx
  | full _ _ iha ihb =>
    intro x hx
    rcases merge_vers_sub hx with hx | hx
    · exact iha x hx
    · exact ihb x hx.1

/-! ## The screen -/

/-- A reachable replica's held versions of a record can be listed. -/
theorem exists_enum {s : State Dev} (hs : Reach ev s) (r : Rec) : ∃ sib, Enum ev s r sib := by
  have hfin : {y | y ∈ s.vers ∧ (ev y).rid = r}.Finite :=
    (cov_finite (reach_wf hs).fin).subset fun y hy => hs.inv.vers_cov hy.1
  obtain ⟨F, hF⟩ := hfin.exists_finset_coe
  refine ⟨F.toList, fun y => ?_⟩
  rw [Finset.mem_toList, ← Finset.mem_coe, hF]
  rfl

/-- **The screen is a function of the replica** (M1 over the joint model):
any two listings of a record's held versions give the same document. -/
theorem screen_congr (hu : SUniq ev doc) {s : State Dev} (hs : Reach ev s) {r : Rec}
    {sib sib' : List (Dot Dev)} (he : Enum ev s r sib) (he' : Enum ev s r sib') :
    mergeOf doc blank sib = mergeOf doc blank sib' := by
  cases sib with
  | nil =>
    cases sib' with
    | nil => rfl
    | cons y ys => exact absurd ((he y).2 ((he' y).1 (List.mem_cons_self ..))) (by simp)
  | cons y0 ys =>
    cases sib' with
    | nil => exact absurd ((he' y0).2 ((he y0).1 (List.mem_cons_self ..))) (by simp)
    | cons y0' ys' =>
      apply Merge.merge_congr (uniq_map rfl (sib_uniq hu hs he.sub))
      intro z
      rw [show doc y0 :: ys.map doc = (y0 :: ys).map doc from rfl,
        show doc y0' :: ys'.map doc = (y0' :: ys').map doc from rfl]
      simp only [List.mem_map]
      constructor
      · rintro ⟨x, hx, rfl⟩; exact ⟨x, (he' x).2 ((he x).1 hx), rfl⟩
      · rintro ⟨x, hx, rfl⟩; exact ⟨x, (he x).2 ((he' x).1 hx), rfl⟩

/-- **What becomes of a write.** A put `d` that a replica has seen was deleted
by a device that had seen it (and the replica has seen that deletion), or its
record is on screen and the screen keeps every write of `d`. -/
theorem fate (hu : SUniq ev doc) {s : State Dev} (hs : JReach ev doc blank s) {d : Dot Dev}
    (hd : cov s.V d) (hput : (ev d).put = true) :
    (∃ t, cov s.V t ∧ (ev t).put = false ∧ Sup ev d t) ∨
      ∀ sib, Enum ev s (ev d).rid sib → sib ≠ [] ∧ KeepsAll (doc d) (mergeOf doc blank sib) := by
  by_cases hdel : ∃ t, cov s.V t ∧ (ev t).put = false ∧ Sup ev d t
  · exact Or.inl hdel
  · right
    intro sib he
    have hnodel : ∀ t, cov s.V t → (ev t).put = false → ¬ Sup ev d t :=
      fun t h1 h2 h3 => hdel ⟨t, h1, h2, h3⟩
    obtain ⟨k, hk, hkr, hkeep⟩ := held_keeps hs.reach (hs.carries hu) hd hput hnodel
    have hks : k ∈ sib := (he k).2 ⟨hk, hkr⟩
    exact ⟨List.ne_nil_of_mem hks,
      hkeep.trans (keepsAll_mergeOf (sib_uniq hu hs.reach he.sub) hks)⟩

/-- A field of the screen comes from a held sibling. -/
theorem screen_field {sib : List (Dot Dev)} (hne : sib ≠ []) (k : K) :
    ∃ x ∈ sib, (doc x).h k = (mergeOf doc blank sib).h k ∧
      (doc x).val k = (mergeOf doc blank sib).val k := by
  cases sib with
  | nil => exact absurd rfl hne
  | cons y0 ys =>
    obtain ⟨w, hw, hh, hv⟩ := Merge.merge_pair (d := doc y0) (xs := ys.map doc) k
    rw [show doc y0 :: ys.map doc = (y0 :: ys).map doc from rfl] at hw
    obtain ⟨x, hx, rfl⟩ := List.mem_map.1 hw
    exact ⟨x, hx, hh, hv⟩

/-- **E5(a) and M2 over one model.** A value `v` that a put `d` wrote to field
`k` at stamp `t` and that a replica has seen: unless the replica has seen a
deletion of the record by a device that had seen `d`, the record is on the
replica's screen and field `k` shows `v` at stamp `t`, or shows the value of a
held version whose stamp for `k` is strictly later than `t`. -/
theorem field_fate (hu : SUniq ev doc) {s : State Dev} (hs : JReach ev doc blank s) {d : Dot Dev}
    (hd : cov s.V d) (hput : (ev d).put = true) (k : K) :
    (∃ t, cov s.V t ∧ (ev t).put = false ∧ Sup ev d t) ∨
      ∀ sib, Enum ev s (ev d).rid sib → sib ≠ [] ∧
        (((mergeOf doc blank sib).h k = (doc d).h k ∧ (mergeOf doc blank sib).val k = (doc d).val k) ∨
          ∃ x ∈ sib, (doc d).h k < (doc x).h k ∧ (doc x).h k = (mergeOf doc blank sib).h k ∧
            (doc x).val k = (mergeOf doc blank sib).val k) := by
  rcases fate hu hs hd hput with h | h
  · exact Or.inl h
  · right
    intro sib he
    obtain ⟨hne, hkeep⟩ := h sib he
    refine ⟨hne, ?_⟩
    rcases hkeep.1 k with hlt | heq
    · obtain ⟨x, hx, hh, hv⟩ := screen_field (doc := doc) (blank := blank) hne k
      exact Or.inr ⟨x, hx, hh ▸ hlt, hh, hv⟩
    · exact Or.inl heq

/-- **M3 over one model.** An element (tag, folder membership) that a seen put
added with stamp `a`: unless deleted as above, it is shown, or a held version
removed it with a stamp later than `a`. -/
theorem elem_fate (hu : SUniq ev doc) {s : State Dev} (hs : JReach ev doc blank s) {d : Dot Dev}
    (hd : cov s.V d) (hput : (ev d).put = true) {e : E} (hadd : ⊥ < (doc d).add e) :
    (∃ t, cov s.V t ∧ (ev t).put = false ∧ Sup ev d t) ∨
      ∀ sib, Enum ev s (ev d).rid sib → sib ≠ [] ∧
        (Merge.present (mergeOf doc blank sib) e ∨ ∃ x ∈ sib, (doc d).add e < (doc x).rem e) := by
  rcases fate hu hs hd hput with h | h
  · exact Or.inl h
  · right
    intro sib he
    obtain ⟨hne, hkeep⟩ := h sib he
    refine ⟨hne, ?_⟩
    have hle : (doc d).add e ≤ (mergeOf doc blank sib).add e := hkeep.2.1 e
    by_cases hp : Merge.present (mergeOf doc blank sib) e
    · exact Or.inl hp
    · right
      have hrem : (mergeOf doc blank sib).add e < (mergeOf doc blank sib).rem e := by
        by_contra hc
        push Not at hc
        exact hp ⟨lt_of_lt_of_le hadd hle, hc⟩
      cases sib with
      | nil => exact absurd rfl hne
      | cons y0 ys =>
        obtain ⟨w, hw, hwr⟩ := Merge.top_mem (·.rem e) (doc y0) (ys.map doc)
        rw [show doc y0 :: ys.map doc = (y0 :: ys).map doc from rfl] at hw
        obtain ⟨x, hx, rfl⟩ := List.mem_map.1 hw
        refine ⟨x, hx, lt_of_le_of_lt hle ?_⟩
        rw [hwr]
        exact hrem

end Inv

end SyncModel.Joint
