import SyncModel.Merge
import SyncModel.UserProps

/-!
# Following a rekey: replaying the own-edit log (R3)

`core/src/member/carry.rs`: a device that follows a rekey starts a fresh
replica, receives the new epoch's base, and replays its own-edit log onto
the merged current document of each record, with the **old stamps** of its
entries (no new stamp is drawn). Per record, in log order (`replay`):

- `create c`: into a record never held here, the whole document `c`; into a
  live one, merged as a sibling (`sibling` = `merge_item` of two); into a
  record held but deleted (the base deleted it), nothing;
- `set k v s`: the field takes `(v, s)` only if `s` is strictly later than
  its stamp (`carry::set`'s `newer`);
- `elem e a r`: a tag / folder add and remove stamp, joined (`carry::elem`);
- `del f`: my delete, which fires (`f`) only when no later entry of mine edits
  the record and every current version is one it replaced.

A log entry holds only what my commit changed (`edits_of`): fields whose
stamp the commit set, so every stamp in the log is mine. Here that is the
hypothesis on the pool `T` of (field, stamp, value) triples: the base, the
created documents and the set entries all draw from `T`, and in `T` a stamp
names one value (`UniqT`; `Hist.uniq` for one record's history, now across
epochs). A removed device that forges a stamp equal to a member's (same
string, another value) breaks exactly this (`forged_stamp_breaks`).

Results:
- `replay_keeps` (**R3**): every field edit in my log is, after the replay,
  in the document or under a strictly later stamp of the same field
  (`Keeps`), whatever the base holds — in particular when no version of mine
  survived (my version was replaced by the removed device's before the cut,
  and the issuer never saw it, or did: `superseded_example`). The two
  documented exceptions are the side conditions: the base deleted the record
  (held, no live version: `deleted_base_drops`), or the record was never
  held and I did not create it (its creator's creation never reached the
  base: `never_held_waits`); and a later delete of mine.
- `replay_elem`: the same for tag / folder adds and removes (add and remove
  stamps only grow), so `add_lost_only_to_later_remove` applies.
- `replay_preserves`, `keeps_shown`: once a version keeps the edit, any later
  replay (another follower's) or edit on top of it keeps it, and the screen
  shows the edit unless a sibling has a strictly later stamp for that field
  (`lost_only_to_later`, lifted to histories with replayed old stamps).
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Follow

open SyncModel.Merge SyncModel.UserProps

variable {K E V S : Type} [LinearOrder S] [OrderBot S] [DecidableEq K] [DecidableEq E]

/-- One own-edit log entry of one record (`carry::EditOp`). -/
inductive Ent (K E V S : Type)
  | create (c : Doc K E V S)
  | set (k : K) (v : V) (s : S)
  | elem (e : E) (a r : S)
  | del (fires : Bool)

/-- `carry::set`: only a strictly later stamp changes the field. -/
def setIf (k : K) (v : V) (s : S) (d : Doc K E V S) : Doc K E V S :=
  if d.h k < s then { d with val := Function.update d.val k v, h := Function.update d.h k s } else d

/-- `carry::elem`: add and remove stamps are joined. -/
def elemJoin (e : E) (a r : S) (d : Doc K E V S) : Doc K E V S :=
  { d with add := Function.update d.add e (max (d.add e) a),
           rem := Function.update d.rem e (max (d.rem e) r) }

/-- One entry, on the current state (`none`: no live version). `held`: the fresh
replica holds the record (possibly only as tombs). -/
def rstep (held : Bool) : Option (Doc K E V S) → Ent K E V S → Option (Doc K E V S)
  | none, .create c => if held then none else some c
  | some x, .create c => some (Merge.merge x [c])
  | st, .set k v s => st.map (setIf k v s)
  | st, .elem e a r => st.map (elemJoin e a r)
  | st, .del f => if f then none else st

/-- `carry::replay` on one record. -/
def replay (held : Bool) (cur : Option (Doc K E V S)) (L : List (Ent K E V S)) :
    Option (Doc K E V S) :=
  L.foldl (rstep held) cur

/-- In the pool `T` of (field, stamp, value), a stamp names one value. -/
def UniqT (T : Set (K × S × V)) : Prop :=
  ∀ k s v v', (k, s, v) ∈ T → (k, s, v') ∈ T → v = v'

/-- Every field of `d` is a triple of the pool. -/
def InT (T : Set (K × S × V)) (d : Doc K E V S) : Prop := ∀ k, (k, d.h k, d.val k) ∈ T

/-- The pool contains the triples of every entry. -/
def EntT (T : Set (K × S × V)) : Ent K E V S → Prop
  | .create c => InT T c
  | .set k v s => (k, s, v) ∈ T
  | .elem _ _ _ => True
  | .del _ => True

theorem uniq_of_T {T : Set (K × S × V)} (hT : UniqT T) {l : List (Doc K E V S)}
    (hl : ∀ d ∈ l, InT T d) : Uniq l := by
  intro x hx y hy k hk
  exact hT k _ _ _ (hl x hx k) (hk ▸ hl y hy k)

theorem inT_merge {T : Set (K × S × V)} {x c : Doc K E V S} (hx : InT T x) (hc : InT T c) :
    InT T (Merge.merge x [c]) := by
  intro k
  obtain ⟨w, hw, hh, hv⟩ := merge_pair (d := x) (xs := [c]) k
  rw [← hh, ← hv]
  simp only [List.mem_cons, List.not_mem_nil, or_false] at hw
  rcases hw with rfl | rfl
  · exact hx k
  · exact hc k

theorem inT_setIf {T : Set (K × S × V)} {k : K} {v : V} {s : S} {d : Doc K E V S}
    (hd : InT T d) (hk : (k, s, v) ∈ T) : InT T (setIf k v s d) := by
  intro j
  unfold setIf
  split
  · by_cases hj : j = k
    · subst hj; simpa using hk
    · simpa [Function.update_of_ne hj] using hd j
  · exact hd j

theorem inT_elem {T : Set (K × S × V)} {e : E} {a r : S} {d : Doc K E V S} (hd : InT T d) :
    InT T (elemJoin e a r d) := hd

/-- The state stays in the pool. -/
theorem rstep_inT {T : Set (K × S × V)} (held : Bool) {st : Option (Doc K E V S)}
    {x : Ent K E V S} (hst : ∀ d, st = some d → InT T d) (hx : EntT T x) :
    ∀ d, rstep held st x = some d → InT T d := by
  intro d hd
  cases x with
  | create c =>
    cases st with
    | none =>
      simp only [rstep] at hd; split at hd
      · cases hd
      · cases hd; exact hx
    | some y => simp only [rstep, Option.some.injEq] at hd; subst hd; exact inT_merge (hst y rfl) hx
  | set k v s =>
    cases st with
    | none => simp [rstep] at hd
    | some y => simp only [rstep, Option.map_some, Option.some.injEq] at hd; subst hd
                exact inT_setIf (hst y rfl) hx
  | elem e a r =>
    cases st with
    | none => simp [rstep] at hd
    | some y => simp only [rstep, Option.map_some, Option.some.injEq] at hd; subst hd
                exact inT_elem (hst y rfl)
  | del f =>
    simp only [rstep] at hd; split at hd
    · cases hd
    · exact hst d hd

theorem foldl_inT {T : Set (K × S × V)} (held : Bool) (L : List (Ent K E V S)) (hL : ∀ x ∈ L, EntT T x) :
    ∀ st : Option (Doc K E V S), (∀ d, st = some d → InT T d) →
      ∀ d, L.foldl (rstep held) st = some d → InT T d := by
  induction L with
  | nil => intro st h; simpa using h
  | cons x L ih =>
    intro st h
    exact ih (fun y hy => hL y (List.mem_cons_of_mem _ hy)) _
      (rstep_inT held h (hL x (List.mem_cons_self ..)))

/-- A live state stays live through entries with no firing delete. -/
theorem rstep_some (held : Bool) {y : Doc K E V S} {x : Ent K E V S} (hx : x ≠ .del true) :
    ∃ y', rstep held (some y) x = some y' := by
  cases x with
  | create c => exact ⟨_, rfl⟩
  | set k v s => exact ⟨_, rfl⟩
  | elem e a r => exact ⟨_, rfl⟩
  | del f =>
    cases f
    · exact ⟨y, rfl⟩
    · exact absurd rfl hx

theorem foldl_some (held : Bool) (L : List (Ent K E V S)) (hL : ∀ x ∈ L, x ≠ .del true) :
    ∀ y : Doc K E V S, ∃ y', L.foldl (rstep held) (some y) = some y' := by
  induction L with
  | nil => intro y; exact ⟨y, rfl⟩
  | cons x L ih =>
    intro y
    obtain ⟨y1, h1⟩ := rstep_some held (y := y) (hL x (List.mem_cons_self ..))
    obtain ⟨y2, h2⟩ := ih (fun z hz => hL z (List.mem_cons_of_mem _ hz)) y1
    exact ⟨y2, by simp only [List.foldl_cons, h1, h2]⟩

/-- A record never held, whose state is still empty, comes alive at my create. -/
theorem foldl_some_of_create (L : List (Ent K E V S)) (hL : ∀ x ∈ L, x ≠ .del true)
    (hc : ∃ c, Ent.create c ∈ L) (st : Option (Doc K E V S)) :
    ∃ y', L.foldl (rstep false) st = some y' := by
  induction L generalizing st with
  | nil => obtain ⟨c, hc⟩ := hc; cases hc
  | cons x L ih =>
    simp only [List.foldl_cons]
    by_cases hcx : ∃ c, x = .create c
    · obtain ⟨c, rfl⟩ := hcx
      have : ∃ y, rstep false st (.create c) = some y := by
        cases st with
        | none => exact ⟨c, rfl⟩
        | some y => exact ⟨_, rfl⟩
      obtain ⟨y, hy⟩ := this
      rw [hy]; exact foldl_some false L (fun z hz => hL z (List.mem_cons_of_mem _ hz)) y
    · obtain ⟨c, hc⟩ := hc
      rcases List.mem_cons.1 hc with h | h
      · exact absurd ⟨c, h.symm⟩ hcx
      · exact ih (fun z hz => hL z (List.mem_cons_of_mem _ hz)) ⟨c, h⟩ _

/-! ## Keeping one edit -/

theorem keeps_setIf {T : Set (K × S × V)} {k k' : K} {s s' : S} {v v' : V} {d : Doc K E V S}
    (hk : Keeps k s v d) : Keeps k s v (setIf k' v' s' d) := by
  unfold setIf
  split
  · rename_i hlt
    by_cases hkk : k = k'
    · subst hkk
      left
      simp only [Function.update_self]
      rcases hk with h | ⟨h, _⟩
      · exact lt_trans h hlt
      · exact h ▸ hlt
    · simpa [Keeps, Function.update_of_ne hkk] using hk
  · exact hk

/-- Entries after the edit keep it (no firing delete among them). -/
theorem rstep_keeps {T : Set (K × S × V)} (hT : UniqT T) (held : Bool) {k : K} {s : S} {v : V}
    {y : Doc K E V S} (hy : InT T y) (hk : Keeps k s v y) {x : Ent K E V S} (hx : EntT T x)
    (hxd : x ≠ .del true) : ∀ y', rstep held (some y) x = some y' → Keeps k s v y' := by
  intro y' h
  cases x with
  | create c =>
    simp only [rstep, Option.some.injEq] at h; subst h
    refine keeps_merge (uniq_of_T hT ?_) (List.mem_cons_self ..) hk
    intro d hd
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hd
    rcases hd with rfl | rfl
    · exact hy
    · exact hx
  | set k' v' s' =>
    simp only [rstep, Option.map_some, Option.some.injEq] at h; subst h
    exact keeps_setIf (T := T) hk
  | elem e a r =>
    simp only [rstep, Option.map_some, Option.some.injEq] at h; subst h
    exact hk
  | del f =>
    cases f
    · simp only [rstep] at h; cases h; exact hk
    · exact absurd rfl hxd

theorem foldl_keeps {T : Set (K × S × V)} (hT : UniqT T) (held : Bool) {k : K} {s : S} {v : V}
    (L : List (Ent K E V S)) (hL : ∀ x ∈ L, EntT T x ∧ x ≠ .del true) :
    ∀ y : Doc K E V S, InT T y → Keeps k s v y →
      ∃ y', L.foldl (rstep held) (some y) = some y' ∧ Keeps k s v y' := by
  induction L with
  | nil => intro y _ hk; exact ⟨y, rfl, hk⟩
  | cons x L ih =>
    intro y hy hk
    have hx := hL x (List.mem_cons_self ..)
    obtain ⟨y1, h1⟩ := rstep_some held (y := y) hx.2
    have hk1 := rstep_keeps hT held hy hk hx.1 hx.2 y1 h1
    have hy1 := rstep_inT (T := T) held (st := some y) (fun d hd => by cases hd; exact hy) hx.1 y1 h1
    obtain ⟨y2, h2, hk2⟩ := ih (fun z hz => hL z (List.mem_cons_of_mem _ hz)) y1 hy1 hk1
    exact ⟨y2, by simp only [List.foldl_cons, h1, h2], hk2⟩

/-- **R3, one record.** My log for a record is `pre ++ [set k v s] ++ post`
(the edit `(k, v, s)` I made, in log order). If the record is live in the
new base, or it was never held and my log created it before the edit, and no
delete of mine fires (by the code's rule a delete followed by an edit of mine
never fires, so none in `pre`; one in `post` is my own later delete), then
after the replay the record is live and its document carries my value at my
stamp, or a strictly later stamp for that field. Nothing is assumed about the
base's content beyond stamp uniqueness: the base may hold the removed
device's version that replaced mine, or not hold anything of mine at all. -/
theorem replay_keeps {T : Set (K × S × V)} (hT : UniqT T) (held : Bool)
    (cur : Option (Doc K E V S)) (hcur : ∀ d, cur = some d → InT T d)
    (pre post : List (Ent K E V S)) (k : K) (v : V) (s : S)
    (hpool : ∀ x ∈ pre ++ Ent.set k v s :: post, EntT T x)
    (hdel : ∀ x ∈ pre ++ post, x ≠ .del true)
    (hstart : (∃ d, cur = some d) ∨ (held = false ∧ ∃ c, Ent.create c ∈ pre)) :
    ∃ d', replay held cur (pre ++ Ent.set k v s :: post) = some d' ∧ Keeps k s v d' := by
  have hpre : ∀ x ∈ pre, x ≠ .del true := fun x hx => hdel x (List.mem_append_left _ hx)
  have hpost : ∀ x ∈ post, EntT T x ∧ x ≠ .del true := fun x hx =>
    ⟨hpool x (List.mem_append_right _ (List.mem_cons_of_mem _ hx)),
      hdel x (List.mem_append_right _ hx)⟩
  -- After `pre` the record is live.
  obtain ⟨y, hy⟩ : ∃ y, pre.foldl (rstep held) cur = some y := by
    rcases hstart with ⟨d, rfl⟩ | ⟨rfl, hc⟩
    · exact foldl_some held pre hpre d
    · exact foldl_some_of_create pre hpre hc cur
  have hyT : InT T y := foldl_inT held pre (fun x hx => hpool x (List.mem_append_left _ hx))
    cur hcur y hy
  have hsT : (k, s, v) ∈ T := hpool _ (List.mem_append_right _ (List.mem_cons_self ..))
  -- The edit itself.
  have hk1 : Keeps k s v (setIf k v s y) := by
    unfold setIf
    split
    · right; simp
    · rename_i hge
      rcases lt_or_eq_of_le (not_lt.1 hge) with h | h
      · exact Or.inl h
      · exact Or.inr ⟨h.symm, hT k s _ _ (h ▸ hyT k) hsT⟩
  obtain ⟨d', h2, hk2⟩ := foldl_keeps hT held post hpost _ (inT_setIf hyT hsT) hk1
  refine ⟨d', ?_, hk2⟩
  simp only [replay, List.foldl_append, List.foldl_cons, hy, rstep, Option.map_some]
  exact h2

/-- Exception 1: the new base deleted the record (it is held, with no live
version): my entries are dropped (here the delete wins; within an epoch an
edit still beats a concurrent delete, `concurrent_survives`). -/
theorem deleted_base_drops (L : List (Ent K E V S)) : replay true none L = none := by
  unfold replay
  induction L with
  | nil => rfl
  | cons x L ih =>
    simp only [List.foldl_cons]
    have : rstep true (none : Option (Doc K E V S)) x = none := by
      cases x <;> simp [rstep]
    rw [this]; exact ih

/-- Exception 2: a record never held, which my log did not create (its
creator's creation never reached the base: a removed device's; or
another follower's, not replayed yet): nothing to replay onto. The code keeps
the entries pending. -/
theorem never_held_waits (L : List (Ent K E V S)) (hc : ∀ c, Ent.create c ∉ L) :
    replay false none L = none := by
  unfold replay
  induction L with
  | nil => rfl
  | cons x L ih =>
    simp only [List.foldl_cons]
    have : rstep false (none : Option (Doc K E V S)) x = none := by
      cases x with
      | create c => exact absurd (List.mem_cons_self ..) (hc c)
      | _ => simp [rstep]
    rw [this]; exact ih (fun c h => hc c (List.mem_cons_of_mem _ h))

/-! ## Tags and folder membership -/

theorem rstep_elem_ge (held : Bool) {e : E} {a : S} {y : Doc K E V S} (hy : a ≤ y.add e)
    {x : Ent K E V S} (hxd : x ≠ .del true) : ∀ y', rstep held (some y) x = some y' → a ≤ y'.add e := by
  intro y' h
  cases x with
  | create c =>
    simp only [rstep, Option.some.injEq] at h; subst h
    exact le_trans hy (top_ge (·.add e) y [c] (List.mem_cons_self ..))
  | set k v s =>
    simp only [rstep, Option.map_some, Option.some.injEq] at h; subst h
    unfold setIf; split <;> exact hy
  | elem e' a' r' =>
    simp only [rstep, Option.map_some, Option.some.injEq] at h; subst h
    by_cases he : e = e'
    · subst he; simp only [elemJoin, Function.update_self]; exact le_trans hy (le_max_left _ _)
    · simpa [elemJoin, Function.update_of_ne he] using hy
  | del f =>
    cases f
    · simp only [rstep] at h; cases h; exact hy
    · exact absurd rfl hxd

/-- **R3 for tags and folder membership.** An add (or a remove) of element
`e` at stamp `a` in my log is, after the replay, at most the record's add
(remove) stamp for `e`: so the element is shown as I left it unless a later
remove (add) is there (`add_lost_only_to_later_remove`). Same side conditions. -/
theorem replay_elem (held : Bool) (cur : Option (Doc K E V S)) (pre post : List (Ent K E V S))
    (e : E) (a r : S) (hdel : ∀ x ∈ pre ++ post, x ≠ .del true)
    (hstart : (∃ d, cur = some d) ∨ (held = false ∧ ∃ c, Ent.create c ∈ pre)) :
    ∃ d', replay held cur (pre ++ Ent.elem e a r :: post) = some d' ∧ a ≤ d'.add e ∧ r ≤ d'.rem e := by
  have hpre : ∀ x ∈ pre, x ≠ .del true := fun x hx => hdel x (List.mem_append_left _ hx)
  obtain ⟨y, hy⟩ : ∃ y, pre.foldl (rstep held) cur = some y := by
    rcases hstart with ⟨d, rfl⟩ | ⟨rfl, hc⟩
    · exact foldl_some held pre hpre d
    · exact foldl_some_of_create pre hpre hc cur
  have key : ∀ (L : List (Ent K E V S)), (∀ x ∈ L, x ≠ .del true) → ∀ z : Doc K E V S,
      a ≤ z.add e → r ≤ z.rem e → ∃ z', L.foldl (rstep held) (some z) = some z' ∧
        a ≤ z'.add e ∧ r ≤ z'.rem e := by
    intro L
    induction L with
    | nil => intro _ z h1 h2; exact ⟨z, rfl, h1, h2⟩
    | cons x L ih =>
      intro hL z h1 h2
      obtain ⟨z1, hz1⟩ := rstep_some held (y := z) (hL x (List.mem_cons_self ..))
      have g1 := rstep_elem_ge held h1 (hL x (List.mem_cons_self ..)) z1 hz1
      -- The remove stamp behaves the same way (by symmetry on `rem`).
      have g2 : r ≤ z1.rem e := by
        cases x with
        | create c =>
          simp only [rstep, Option.some.injEq] at hz1; subst hz1
          exact le_trans h2 (top_ge (·.rem e) z [c] (List.mem_cons_self ..))
        | set k v s =>
          simp only [rstep, Option.map_some, Option.some.injEq] at hz1; subst hz1
          unfold setIf; split <;> exact h2
        | elem e' a' r' =>
          simp only [rstep, Option.map_some, Option.some.injEq] at hz1; subst hz1
          by_cases he : e = e'
          · subst he; simp only [elemJoin, Function.update_self]; exact le_trans h2 (le_max_left _ _)
          · simpa [elemJoin, Function.update_of_ne he] using h2
        | del f =>
          cases f
          · simp only [rstep] at hz1; cases hz1; exact h2
          · exact absurd rfl (hL _ (List.mem_cons_self ..))
      obtain ⟨z2, hz2, g3, g4⟩ := ih (fun w hw => hL w (List.mem_cons_of_mem _ hw)) z1 g1 g2
      exact ⟨z2, by simp only [List.foldl_cons, hz1, hz2], g3, g4⟩
  have h1 : a ≤ (elemJoin e a r y).add e := by simp [elemJoin]
  have h2 : r ≤ (elemJoin e a r y).rem e := by simp [elemJoin]
  obtain ⟨d', hd', g1, g2⟩ := key post (fun x hx => hdel x (List.mem_append_right _ hx)) _ h1 h2
  refine ⟨d', ?_, g1, g2⟩
  simp only [replay, List.foldl_append, List.foldl_cons, hy, rstep, Option.map_some]
  exact hd'

/-! ## After the follow: the edit stays -/

/-- Another follower's replay on top of a version that keeps my edit keeps it
(its entries are its own stamps, from the same pool). -/
theorem replay_preserves {T : Set (K × S × V)} (hT : UniqT T) (held : Bool) {k : K} {s : S} {v : V}
    {y : Doc K E V S} (hy : InT T y) (hk : Keeps k s v y) (L : List (Ent K E V S))
    (hL : ∀ x ∈ L, EntT T x ∧ x ≠ .del true) :
    ∃ y', replay held (some y) L = some y' ∧ Keeps k s v y' :=
  foldl_keeps hT held L hL y hy hk

/-- **R3 on the screen.** Among a record's siblings in the new epoch is a
version that keeps my edit (the replay write, or any write made on top of
it: `replay_preserves`, `keeps_apply`). With stamps unique in the pool, the
screen shows my value, or the field's shown stamp is a sibling's strictly
later one: `lost_only_to_later` for histories where replays reuse old stamps. -/
theorem keeps_shown {T : Set (K × S × V)} (hT : UniqT T) {d z : Doc K E V S}
    {xs : List (Doc K E V S)} (hin : ∀ y ∈ d :: xs, InT T y) (hz : z ∈ d :: xs)
    {k : K} {s : S} {v : V} (hk : Keeps k s v z) :
    (Merge.merge d xs).val k = v ∨ ∃ w ∈ d :: xs, s < w.h k ∧ w.h k = (Merge.merge d xs).h k := by
  rcases keeps_merge (uniq_of_T hT hin) hz hk with h | h
  · right
    obtain ⟨w, hw, hwk⟩ := top_mem (·.h k) d xs
    exact ⟨w, hw, hwk ▸ h, hwk⟩
  · exact Or.inl h.2

end SyncModel.Follow

/-! ## Examples -/

namespace SyncModel.Follow.Ex

open SyncModel.Merge SyncModel.UserProps

/-- Two fields (`false` = name, `true` = star), no tags, stamps `Nat`. -/
abbrev FDoc := Doc Bool Empty String Nat

def mkd (n : String) (hn : Nat) (st : String) (hs : Nat) : FDoc :=
  ⟨fun k => if k then st else n, fun k => if k then hs else hn, Empty.elim, Empty.elim⟩

/-- **The scenario that broke the first design.** Y renames (stamp 2);
the removed device X merges Y's version and stars it (stamp 3), replacing Y's
version; the issuer had seen neither, its base has the original name (stamp
1). Y has no version of its own left: replaying "Y's surviving versions"
gives the base, and the rename is lost. Replaying Y's log entry restores it. -/
theorem superseded_example :
    let base := mkd "orig" 1 "0" 1
    let first_design := base     -- no version of Y's survives to replay
    let logged := replay false (some base) [Ent.set false "renamed by Y" 2]
    first_design.val false ≠ "renamed by Y" ∧
      logged = some (mkd "renamed by Y" 2 "0" 1) := by
  refine ⟨by decide, ?_⟩
  simp only [replay, List.foldl_cons, List.foldl_nil, rstep, Option.map_some, setIf, mkd]
  congr 1
  ext k <;> cases k <;> simp

/-- **Forged stamps break R3.** The removed device writes the name under the
very stamp of Y's edit (a forged stamp under Y's device id, the same HLC
string) with another value, before the cut; the base has it. Y's replay does
not apply (the stamp is not strictly later): the screen shows the forgery at
Y's stamp, neither Y's value nor a later stamp. Stamp uniqueness (`UniqT`) is
exactly what fails. -/
theorem forged_stamp_breaks :
    let base := mkd "forged by X" 2 "0" 1
    replay false (some base) [Ent.set false "renamed by Y" 2] = some base ∧
      ¬ Keeps false 2 "renamed by Y" base := by
  refine ⟨?_, ?_⟩
  · simp [replay, rstep, setIf, mkd]
  · simp [Keeps, mkd]

end SyncModel.Follow.Ex
