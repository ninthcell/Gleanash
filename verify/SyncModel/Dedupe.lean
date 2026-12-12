import SyncModel.Merge
import SyncModel.UserProps
import Mathlib.Data.Finset.Max
import Mathlib.Data.Finset.Image
import Mathlib.Data.Finset.Lattice.Fold

/-!
# Equal content shown as one entry (G1–G8, E2′/E4(b)′)

`core/src/dedupe.rs`, `verify/notes/dedupe.md` §6 and §7.

A shown record `r` (its siblings already merged, `merge_item`) has a document
`(A r).doc` — the fields and elements that merge like siblings (`name`,
`star`, `annotation`, `url`, tags, folders) as a `Merge.Doc` — and, outside
it, the parts the entry does not merge field by field: the content hash `ch`
(inside the file group; `none` = not known), the lock scope (`Tree::scope_of`:
every locked folder above it, `none` = outside), and the trash state
(`deleted > 0`, the stamps of `deleted` and of `file`, and `out_stamp`).

- Group key `key r = (scope, ch)` (none without a hash). The group of `r` is
  the shown records with its key (`r` alone without one), the representative
  the least id, the entries the representatives (`entries`).
- `entryDoc`: the members' documents merged as siblings, in id order
  (`merge_entry`'s fields; file fields are the representative's, outside).
- `inTrash`: the rule as implemented (`verify/notes/dedupe.md` §6, item 2):
  every member is in the trash, or was out of it only before the latest *covering* trash of a
  member (a trash written after the hash was known).

Results:
- **G1** `entryDoc_congr`, `entryDoc_idem`: the entry depends only on the set of
  member documents (any order), and merging the merged entry with itself
  changes nothing; `entries` is a function of the shown records and their
  attributes (`entries_congr`).
- **G2 = E2′/E4(b)′** `entries_distinct_keys`: two different entries never have
  the same (scope, content): the owner's proposition 4 at the view layer,
  for records with a hash.
- **G3** `rep_mem`, `shown_once`: every shown record is a member of exactly one
  entry, its representative's.
- **G4** `entry_lost_only_to_later`, `entry_keeps`: a member's field value is
  hidden only behind a strictly later stamp of the same field in another
  member (M2 across records); tags and folders: `entry_add_lost`.
- **G5** `trash_iff_all`, `out_copy_keeps_out`, `covered_trash`: without a
  covering trash the entry is in the trash iff every member is; a member out
  of the trash since after every covering trash keeps the entry out (add
  beats trash); a trash of the merged entry covers every copy out of the
  trash before it, also one this device had not seen.
- **G6** `plan_edit_hist`, `plan_edit_shown`, `plan_edit_keeps`: an edit of an
  entry is one write of `Hist` (the history of *all* item records read as one:
  that is how `Hist.uniq` is kept — the same stamp is written to several
  records with the same value) and wins over everything it saw, on every
  device that holds at least one member carrying it.
- **G7** `scopes_apart`, `entries_lock_invariant`: different lock scopes never
  group; adding or removing records a device does not show (in a locked
  folder whose key is not open) does not change its entries.
- **G8** the view is a function of the records (`entries`, `entryDoc` take no
  state to write; nothing here returns a new replica).
- `regroup_local`: the incremental grouper's locality: after records `X`
  changed, the group of every key not among the old and new keys of `X` is
  unchanged, so regrouping only those keys equals a full regroup.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Dedupe

open SyncModel.Merge SyncModel.UserProps

variable {R C L K E V S : Type} [LinearOrder R] [DecidableEq C] [DecidableEq L]
  [LinearOrder S] [OrderBot S]

/-- A shown record's attributes. -/
structure Rec (C L K E V S : Type) where
  doc : Doc K E V S
  ch : Option C
  scope : Option L
  tr : Bool
  hdel : S
  hfile : S
  out : S

variable (sh : Finset R) (A : R → Rec C L K E V S)

/-- The group key `(scope, ch)`, none without a hash. -/
def key (r : R) : Option (Option L × C) := (A r).ch.map fun c => ((A r).scope, c)

/-- The group of `r` (itself included). -/
def cls (r : R) : Finset R :=
  insert r (if key A r = none then ∅ else sh.filter fun r' => key A r' = key A r)

def rep (r : R) : R := (cls sh A r).min' (Finset.insert_nonempty _ _)

/-- The entries on screen: one per group, named by its representative. -/
def entries : Finset R := sh.image (rep sh A)

variable {sh A}

theorem mem_cls_self (r : R) : r ∈ cls sh A r := Finset.mem_insert_self _ _

theorem cls_sub {r : R} (hr : r ∈ sh) : cls sh A r ⊆ sh := by
  intro x hx
  simp only [cls, Finset.mem_insert] at hx
  rcases hx with rfl | hx
  · exact hr
  · split at hx
    · simp at hx
    · exact (Finset.mem_filter.1 hx).1

theorem key_of_mem_cls {r x : R} (hx : x ∈ cls sh A r) (hk : key A r ≠ none) : key A x = key A r := by
  simp only [cls, Finset.mem_insert] at hx
  rcases hx with rfl | hx
  · rfl
  · rw [if_neg hk] at hx; exact (Finset.mem_filter.1 hx).2

theorem cls_of_none {r : R} (hk : key A r = none) : cls sh A r = {r} := by
  simp [cls, hk]

/-- Members of one keyed group have one group. -/
theorem cls_eq {r x : R} (hr : r ∈ sh) (hx : x ∈ sh) (hk : key A r ≠ none) (he : key A x = key A r) :
    cls sh A x = cls sh A r := by
  have hkx : key A x ≠ none := he ▸ hk
  ext y
  simp only [cls, Finset.mem_insert, if_neg hk, if_neg hkx, Finset.mem_filter, he]
  constructor
  · rintro (rfl | h)
    · exact Or.inr ⟨hx, he⟩
    · exact Or.inr h
  · rintro (rfl | h)
    · exact Or.inr ⟨hr, rfl⟩
    · exact Or.inr h

theorem minc (s t : Finset R) (hs : s.Nonempty) (ht : t.Nonempty) (h : s = t) : s.min' hs = t.min' ht := by
  subst h; rfl

theorem rep_mem_cls (r : R) : rep sh A r ∈ cls sh A r := Finset.min'_mem _ _

/-- **G3.** The representative is a shown member of the group, and represents itself. -/
theorem rep_mem {r : R} (hr : r ∈ sh) : rep sh A r ∈ sh ∧ rep sh A (rep sh A r) = rep sh A r := by
  have hm := rep_mem_cls (sh := sh) (A := A) r
  refine ⟨cls_sub hr hm, ?_⟩
  by_cases hk : key A r = none
  · rw [cls_of_none hk, Finset.mem_singleton] at hm; rw [hm]; exact hm
  · have := cls_eq hr (cls_sub hr hm) hk (key_of_mem_cls hm hk)
    exact minc _ _ _ _ this

/-- **G3.** A shown record belongs to exactly one entry: if it is a member of the
group of an entry, that entry is its representative. -/
theorem shown_once {r e : R} (hr : r ∈ sh) (he : e ∈ entries sh A) (hm : r ∈ cls sh A e) :
    e = rep sh A r := by
  obtain ⟨x, hx, rfl⟩ := Finset.mem_image.1 he
  by_cases hk : key A x = none
  · rw [cls_of_none (sh := sh) (A := A) (r := rep sh A x) ?_] at hm
    · rw [Finset.mem_singleton] at hm; rw [hm, (rep_mem hx).2]
    · have := rep_mem_cls (sh := sh) (A := A) x
      rw [cls_of_none hk, Finset.mem_singleton] at this; rw [this]; exact hk
  · have hrx : rep sh A x ∈ cls sh A x := rep_mem_cls x
    have hkr : key A (rep sh A x) = key A x := key_of_mem_cls hrx hk
    have hkr' : key A (rep sh A x) ≠ none := hkr ▸ hk
    have h1 : key A r = key A x := (key_of_mem_cls hm hkr').trans hkr
    exact minc _ _ _ _ (cls_eq hx hr hk h1).symm

/-- **G2 (= E2′, E4(b)′).** Two different entries never have the same lock scope
and content hash. -/
theorem entries_distinct_keys {e₁ e₂ : R} (h₁ : e₁ ∈ entries sh A) (h₂ : e₂ ∈ entries sh A)
    (hk : key A e₁ = key A e₂) (hsome : key A e₁ ≠ none) : e₁ = e₂ := by
  obtain ⟨x₁, hx₁, rfl⟩ := Finset.mem_image.1 h₁
  obtain ⟨x₂, hx₂, rfl⟩ := Finset.mem_image.1 h₂
  have hm₁ := rep_mem_cls (sh := sh) (A := A) x₁
  have hm₂ := rep_mem_cls (sh := sh) (A := A) x₂
  have hk₁ : key A x₁ ≠ none := by
    intro h; rw [cls_of_none h, Finset.mem_singleton] at hm₁; rw [hm₁] at hsome; exact hsome h
  have hk₂ : key A x₂ ≠ none := by
    intro h; rw [cls_of_none h, Finset.mem_singleton] at hm₂
    rw [hm₂] at hk; exact hsome (hk.trans h)
  have e1 := key_of_mem_cls hm₁ hk₁
  have e2 := key_of_mem_cls hm₂ hk₂
  have : key A x₂ = key A x₁ := e2.symm.trans (hk.symm.trans e1)
  exact minc _ _ _ _ (cls_eq hx₂ hx₁ hk₂ this.symm)

/-- **G7.** Records in different lock scopes are never in one group. -/
theorem scopes_apart {r x : R} (hx : x ∈ cls sh A r) (hne : (A x).scope ≠ (A r).scope) : x = r := by
  by_cases hk : key A r = none
  · rw [cls_of_none hk, Finset.mem_singleton] at hx; exact hx
  · have := key_of_mem_cls hx hk
    unfold key at this hk
    cases hcx : (A x).ch <;> cases hcr : (A r).ch <;> simp [hcx, hcr] at this hk
    exact absurd this.1 hne

/-- **G1, G7.** The entries depend only on the shown records and their attributes:
records a device does not show (a locked folder whose key it has not opened,
broken, hidden) do not change them, however many there are. -/
theorem entries_congr {sh' : Finset R} {A' : R → Rec C L K E V S} (hs : sh = sh')
    (hA : ∀ r ∈ sh, A r = A' r) : entries sh A = entries sh' A' := by
  subst hs
  have hkey : ∀ r ∈ sh, key A r = key A' r := fun r hr => by simp [key, hA r hr]
  have hcls : ∀ r ∈ sh, cls sh A r = cls sh A' r := by
    intro r hr
    ext y
    simp only [cls, Finset.mem_insert, hkey r hr]
    constructor
    · rintro (h | h)
      · exact Or.inl h
      · right; split at h
        · simp at h
        · rw [if_neg ‹_›]
          exact Finset.mem_filter.2 ⟨(Finset.mem_filter.1 h).1,
            (hkey y (Finset.mem_filter.1 h).1).symm.trans (Finset.mem_filter.1 h).2⟩
    · rintro (h | h)
      · exact Or.inl h
      · right; split at h
        · simp at h
        · rw [if_neg ‹_›]
          exact Finset.mem_filter.2 ⟨(Finset.mem_filter.1 h).1,
            (hkey y (Finset.mem_filter.1 h).1).trans (Finset.mem_filter.1 h).2⟩
  unfold entries
  apply Finset.image_congr
  intro r hr
  exact minc _ _ _ _ (hcls r hr)

/-- **G7.** A device that does not show the records `X` (they are in a locked
folder whose key it has not opened) has the same entries with or without
them: its shown set is the same. -/
theorem entries_lock_invariant (X : Finset R) (hX : Disjoint X sh) :
    entries (sh \ X) A = entries sh A := by
  rw [Finset.sdiff_eq_self_of_disjoint hX.symm]

/-! ## The merged document -/

/-- The members' documents merged as siblings (`merge_entry`'s merged fields),
the representative first. -/
def entryDoc (d : Doc K E V S) (ds : List (Doc K E V S)) : Doc K E V S := Merge.merge d ds

/-- **G1.** Only the set of member documents matters. -/
theorem entryDoc_congr {d d' : Doc K E V S} {ds ds' : List (Doc K E V S)} (hu : Uniq (d :: ds))
    (hm : ∀ y, y ∈ d :: ds ↔ y ∈ d' :: ds') : entryDoc d ds = entryDoc d' ds' :=
  merge_congr hu hm

/-- **G1.** One member: its document. Merging the entry with itself: the same. -/
theorem entryDoc_one (d : Doc K E V S) : entryDoc d [] = d := by
  ext k <;> rfl

theorem entryDoc_idem (m : Doc K E V S) : entryDoc m [m] = m := by
  ext k
  · show (winner k m [m]).val k = m.val k
    simp [winner]
  · show max (m.h k) (m.h k) = m.h k; exact max_self _
  · show max (m.add k) (m.add k) = m.add k; exact max_self _
  · show max (m.rem k) (m.rem k) = m.rem k; exact max_self _

/-- **G4.** A member's field value is hidden by the entry only behind a strictly
later stamp of that field in some member (the policy M2, across records). -/
theorem entry_lost_only_to_later {d : Doc K E V S} {ds : List (Doc K E V S)} (hu : Uniq (d :: ds))
    {n : Doc K E V S} (hn : n ∈ d :: ds) {k : K} (hlost : (entryDoc d ds).val k ≠ n.val k) :
    ∃ z ∈ d :: ds, n.h k < z.h k := by
  by_contra hno
  push Not at hno
  exact hlost (merge_val hu hn (le_antisymm (top_ge (·.h k) d ds hn)
    (by obtain ⟨z, hz, hzk⟩ := top_mem (·.h k) d ds; show top (·.h k) d ds ≤ _; rw [← hzk]; exact hno z hz)))

/-- **G4, tags and folders.** An add is undone in the entry only by a remove in
some member stamped after it (M3 across records). -/
theorem entry_add_lost {d : Doc K E V S} {ds : List (Doc K E V S)} {e : E} {s : S}
    {n : Doc K E V S} (hn : n ∈ d :: ds) (hna : n.add e = s) (hs : ⊥ < s)
    (hout : ¬ present (entryDoc d ds) e) : ∃ z ∈ d :: ds, s < z.rem e :=
  add_lost_only_to_later_remove hn hna hs hout

/-! ## G6: an edit of an entry -/

/-- **G6, the history.** `plan_edit` is one `Hist.write`: the merged members
(any earlier versions of any records), one op, one fresh stamp above all of
them; the result is written to every member. Read `Hist` as the history of
all item records together; then `Hist.uniq` (one stamp, one value) holds
across records — which is what the entry's merge needs. -/
theorem plan_edit_hist [DecidableEq K] [DecidableEq E] {H : List (Doc K E V S)} (hH : Hist H)
    {d : Doc K E V S} {ds : List (Doc K E V S)} (hsub : ∀ y ∈ d :: ds, y ∈ H) (op : Op K E V)
    {s : S} (habove : Above s (entryDoc d ds)) (hfresh : ∀ y ∈ H, ∀ k, y.h k ≠ s) :
    Hist (apply op (entryDoc d ds) s :: H) :=
  Hist.write op s hH hsub habove hfresh

/-- Pairs of documents made of a history's pairs agree (one stamp, one value). -/
def FromH (H : List (Doc K E V S)) (x : Doc K E V S) : Prop :=
  ∀ k, ∃ y ∈ H, y.h k = x.h k ∧ y.val k = x.val k

theorem uniq_fromH {H : List (Doc K E V S)} (hu : Uniq H) {l : List (Doc K E V S)}
    (hl : ∀ x ∈ l, FromH H x) : Uniq l := by
  intro x hx y hy k hk
  obtain ⟨a, ha, hah, hav⟩ := hl x hx k
  obtain ⟨b, hb, hbh, hbv⟩ := hl y hy k
  rw [← hav, ← hbv]
  exact hu a ha b hb k (hah.trans (hk.trans hbh.symm))

/-- A record's merged siblings are made of the history's pairs. -/
theorem fromH_merge {H : List (Doc K E V S)} {d : Doc K E V S} {ds : List (Doc K E V S)}
    (hsub : ∀ y ∈ d :: ds, y ∈ H) : FromH H (Merge.merge d ds) := by
  intro k
  obtain ⟨w, hw, hh, hv⟩ := merge_pair (d := d) (xs := ds) k
  exact ⟨w, hsub w hw, hh, hv⟩

/-- **G6, right after the edit.** Every member now holds the edited document `m'`
(with its own file and trash state, outside the merged fields): the entry
shows exactly `m'`'s fields. -/
theorem plan_edit_shown (m' : Doc K E V S) (n : Nat) :
    entryDoc m' (List.replicate n m') = m' := by
  induction n with
  | zero => exact entryDoc_one m'
  | succ n ih =>
    ext k
    · show (winner k m' (m' :: List.replicate n m')).val k = m'.val k
      have := congrArg (fun x => x.val k) ih
      simp only [entryDoc] at this
      show (winner k m' (List.replicate (n + 1) m')).val k = m'.val k
      have hw := winner_mem k m' (List.replicate (n + 1) m')
      simp only [List.mem_cons, List.mem_replicate] at hw
      rcases hw with h | ⟨_, h⟩ <;> rw [h]
    · show top (·.h k) m' (List.replicate (n + 1) m') = m'.h k
      exact top_eq (fun y hy => by simp only [List.mem_cons, List.mem_replicate] at hy
                                   rcases hy with rfl | ⟨_, rfl⟩ <;> exact le_refl _) ⟨m', List.mem_cons_self .., rfl⟩
    · show top (·.add k) m' (List.replicate (n + 1) m') = m'.add k
      exact top_eq (fun y hy => by simp only [List.mem_cons, List.mem_replicate] at hy
                                   rcases hy with rfl | ⟨_, rfl⟩ <;> exact le_refl _) ⟨m', List.mem_cons_self .., rfl⟩
    · show top (·.rem k) m' (List.replicate (n + 1) m') = m'.rem k
      exact top_eq (fun y hy => by simp only [List.mem_cons, List.mem_replicate] at hy
                                   rcases hy with rfl | ⟨_, rfl⟩ <;> exact le_refl _) ⟨m', List.mem_cons_self .., rfl⟩

/-- **G6, on any device, later.** If one member (as this device merges its
siblings) still carries the edit `(k, s, v)` — it holds the edit's version or
a version written on top of it — the entry shows `v`, or a strictly later
stamp for `k` (written after the edit was seen, or concurrently by a clock
ahead). Devices holding only some members show it too. -/
theorem plan_edit_keeps {H : List (Doc K E V S)} (hu : Uniq H) {d z : Doc K E V S}
    {ds : List (Doc K E V S)} (hfrom : ∀ x ∈ d :: ds, FromH H x) (hz : z ∈ d :: ds) {k : K}
    {s : S} {v : V} (hk : Keeps k s v z) :
    (entryDoc d ds).val k = v ∨ s < (entryDoc d ds).h k := by
  rcases keeps_merge (uniq_fromH hu hfrom) hz hk with h | h
  · exact Or.inr h
  · exact Or.inl h.2

/-! ## G5: the trash rule as implemented -/

section Trash
variable (A : R → Rec C L K E V S)

/-- A trash written after the hash was known (`covers`). -/
def Covers (r : R) : Prop := (A r).tr = true ∧ (A r).ch ≠ none ∧ (A r).hfile < (A r).hdel

/-- `in_trash`: every member is trashed, or out only before a covering trash. -/
def InTrash (ms : Finset R) : Prop :=
  ms.Nonempty ∧ ∀ r ∈ ms, (A r).tr = true ∨ ∃ c ∈ ms, Covers A c ∧ (A r).out < (A c).hdel

variable {A}

/-- **G5.** Without a covering trash, the entry is in the trash iff every member
is: merging alone never puts an entry in the trash. -/
theorem trash_iff_all {ms : Finset R} (hno : ∀ c ∈ ms, ¬ Covers A c) :
    InTrash A ms ↔ ms.Nonempty ∧ ∀ r ∈ ms, (A r).tr = true := by
  constructor
  · rintro ⟨hn, h⟩
    refine ⟨hn, fun r hr => ?_⟩
    rcases h r hr with h | ⟨c, hc, hcov, _⟩
    · exact h
    · exact absurd hcov (hno c hc)
  · rintro ⟨hn, h⟩
    exact ⟨hn, fun r hr => Or.inl (h r hr)⟩

/-- **G5, add beats trash.** A member out of the trash since after every
covering trash of the group keeps the entry out. -/
theorem out_copy_keeps_out {ms : Finset R} {r : R} (hr : r ∈ ms) (hout : (A r).tr = false)
    (hlater : ∀ c ∈ ms, Covers A c → (A c).hdel ≤ (A r).out) : ¬ InTrash A ms := by
  rintro ⟨_, h⟩
  rcases h r hr with h | ⟨c, hc, hcov, hlt⟩
  · rw [hout] at h; cases h
  · exact absurd (hlater c hc hcov) (not_le.2 hlt)

/-- **G5, a trash of the merged entry covers its copies.** The edit that trashes
an entry writes a covering trash at stamp `t` to every member it saw. A copy
this device had not seen, out of the trash only since before `t` (added
earlier elsewhere), does not bring the entry back. -/
theorem covered_trash {ms : Finset R} {c : R} (hc : c ∈ ms) (hcov : Covers A c)
    (hall : ∀ r ∈ ms, (A r).tr = true ∨ (A r).out < (A c).hdel) : InTrash A ms :=
  ⟨⟨c, hc⟩, fun r hr => (hall r hr).imp id fun h => ⟨c, hc, hcov, h⟩⟩

end Trash

/-! ## The incremental grouper is local -/

/-- **Locality (`Grouper::update`).** After the attributes change from `A` to `A'`
only on records in `X` (and the shown set from `sh` to `sh'` only on `X`), the
group of every key that is neither an old nor a new key of a record in `X`
has the same members: regrouping only the dirty keys gives the full result. -/
theorem regroup_local {sh' : Finset R} {A' : R → Rec C L K E V S} {X : Finset R}
    (hsh : ∀ r ∉ X, r ∈ sh ↔ r ∈ sh') (hA : ∀ r ∉ X, A r = A' r) {k : Option L × C}
    (hk : ∀ r ∈ X, key A r ≠ some k ∧ key A' r ≠ some k) :
    sh.filter (fun r => key A r = some k) = sh'.filter (fun r => key A' r = some k) := by
  ext r
  simp only [Finset.mem_filter]
  by_cases hr : r ∈ X
  · constructor
    · rintro ⟨_, h⟩; exact absurd h (hk r hr).1
    · rintro ⟨_, h⟩; exact absurd h (hk r hr).2
  · have : key A r = key A' r := by simp [key, hA r hr]
    rw [hsh r hr, this]

end SyncModel.Dedupe
