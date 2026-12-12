import SyncModel.Store
import SyncModel.Merge

/-!
# Keys: the library folder and the password bundle (ARCHITECTURE §3, §5)

Encryption is symbolic: a bundle is the data key `DK` wrapped for one
password (`Bundle`); it opens with exactly that password (`openBundle`).

## K1: the library folder and the password suffice (`store/src/lib.rs` `Store::open`)

The library folder holds the replica (snapshot + journal, which replay to a
store state: `Store.lean`'s `State`, plus the device id and its counter),
`keys.json` and the blobs. App data holds, per library folder: the device
marker (`devices/<hash>.json`), the remembered key (`keys/<hash>.bin`, DPAPI),
the library's relay and transport instance (`sync/<hash>.json`) and the sync
engine's `SyncState` (`sync/<hash>-state.json`). `openStore` is what
`Store::open` does with them.

- `open_same`: whatever app data holds (nothing included), the opened store
  state, bundle and blobs are those in the folder; `unlock_same`: the password
  gives the same `DK`.
- `open_rotates`, `open_keeps_id`: app data decides only the device id: with
  no marker (or one that does not fit) the id rotates.

## K2: password change (`Session::change_password`, `adopt_bundle`)

The bundle is the field `keys` of the library record, merged like every field
(`Merge.lean`). `KReach` is every reachable combination of the record's
history and each device's local `keys.json`: a change is two steps (commit
the field, then `replace_keys`) with a possible crash in between; `adopt`
replaces the local bundle by the merged field.

- `no_lockout`: in every reachable state every device's local bundle wraps
  `DK` and opens with a password some user set.
- `adopt_latest`: adopting gives the bundle of the latest-stamped change
  among the siblings (`Merge.shown_is_latest`); `adopted_agree`: devices that
  adopted from sibling sets holding the latest change have the same bundle,
  which exactly one password opens (`opens_iff`).
- `crash_window`: after a crash between the commit and `replace_keys` the
  device still opens with the old password only, until it adopts (at the
  first refresh after opening); `wrong_order_reverts`: the opposite order
  would silently undo the change.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Keys

/-- The data key wrapped for one password (`{salt, iter, wrapped_dk}`). -/
@[ext]
structure Bundle (P D : Type) where
  pw : P
  dk : D

variable {P D : Type} [DecidableEq P]

/-- `open_bundle`: the data key, for the right password only. -/
def openBundle (b : Bundle P D) (p : P) : Option D := if p = b.pw then some b.dk else none

theorem opens_iff {b : Bundle P D} {p : P} {d : D} : openBundle b p = some d ↔ p = b.pw ∧ d = b.dk := by
  unfold openBundle
  by_cases h : p = b.pw <;> simp [h, eq_comm]

/-! ## K1 -/

section K1
variable {St Bl Dev : Type} [DecidableEq Dev]

/-- What the library folder holds. -/
structure LibFolder (St Bl Dev P D : Type) where
  state : St
  dev : Dev
  counter : ℕ
  keys : Bundle P D
  blobs : Bl

/-- What `Store::open` produced. -/
structure Opened (St Bl Dev P D : Type) where
  state : St
  dev : Dev
  keys : Bundle P D
  blobs : Bl
  rotated : Bool

/-- `Store::open`: the marker fits if it names this device id and the folder
has written at least as far (`same`); otherwise a fresh id (`rotate`).
Rotation changes neither versions nor vectors (`Replica::rotate`). -/
def openStore (f : LibFolder St Bl Dev P D) (marker : Option (Dev × ℕ)) (fresh : Dev) :
    Opened St Bl Dev P D :=
  let same := match marker with
    | some (d, c) => decide (d = f.dev ∧ c ≤ f.counter)
    | none => false
  { state := f.state, dev := if same then f.dev else fresh, keys := f.keys, blobs := f.blobs,
    rotated := !same }

/-- **K1.** Whatever app data holds, nothing included, the store state, the
bundle and the blobs are the folder's. -/
theorem open_same (f : LibFolder St Bl Dev P D) (m : Option (Dev × ℕ)) (fresh : Dev) :
    (openStore f m fresh).state = f.state ∧ (openStore f m fresh).keys = f.keys ∧
      (openStore f m fresh).blobs = f.blobs :=
  ⟨rfl, rfl, rfl⟩

/-- The password opens the folder's bundle: the same data key with or without
app data. -/
theorem unlock_same (f : LibFolder St Bl Dev P D) (m m' : Option (Dev × ℕ)) (fresh fresh' : Dev)
    (p : P) : openBundle (openStore f m fresh).keys p = openBundle (openStore f m' fresh').keys p :=
  rfl

/-- Without app data the device id rotates. -/
theorem open_rotates (f : LibFolder St Bl Dev P D) (fresh : Dev) :
    (openStore f none fresh).dev = fresh ∧ (openStore f none fresh).rotated = true := by
  simp [openStore]

/-- With its own marker the id stays. -/
theorem open_keeps_id (f : LibFolder St Bl Dev P D) {c : ℕ} (hc : c ≤ f.counter) (fresh : Dev) :
    (openStore f (some (f.dev, c)) fresh).dev = f.dev := by
  simp [openStore, hc]

end K1

/-! ## K2 -/

section K2
variable {Dev S : Type} [DecidableEq Dev] [LinearOrder S] [OrderBot S]

/-- A version of the library record, reduced to its `keys` field. -/
abbrev LibDoc (P D S : Type) := Merge.Doc Unit Empty (Bundle P D) S

/-- The record's history, each device's `keys.json`, and the passwords users set. -/
structure KState (Dev P D S : Type) where
  H : List (LibDoc P D S)
  loc : Dev → Bundle P D
  pws : Set P

variable (DK : D)

/-- Every reachable state. -/
inductive KReach : KState Dev P D S → Prop
  /-- `Session::create`: the record carries the first bundle, every device
  (joined by pairing: `offer.keys`) has it. -/
  | init (p0 : P) (d0 : LibDoc P D S) : d0.val () = ⟨p0, DK⟩ →
      KReach ⟨[d0], fun _ => ⟨p0, DK⟩, {p0}⟩
  /-- `change_password`, first half: the old password must open the local
  bundle; the new bundle is written to the record (a write of `Merge.Hist`). -/
  | commit {st : KState Dev P D S} {i : Dev} {old new : P} {d : LibDoc P D S}
      {xs : List (LibDoc P D S)} {s : S} : KReach st →
      openBundle (st.loc i) old = some DK → (∀ y ∈ d :: xs, y ∈ st.H) →
      Merge.Above s (Merge.merge d xs) → (∀ y ∈ st.H, ∀ k, y.h k ≠ s) →
      KReach ⟨Merge.apply (.set () ⟨new, DK⟩) (Merge.merge d xs) s :: st.H, st.loc, insert new st.pws⟩
  /-- Second half: `replace_keys` (any password a user set: more than the code does). -/
  | replace {st : KState Dev P D S} {i : Dev} {new : P} : KReach st → new ∈ st.pws →
      KReach ⟨st.H, Function.update st.loc i ⟨new, DK⟩, st.pws⟩
  /-- `adopt_bundle`: the merged field of the device's siblings. -/
  | adopt {st : KState Dev P D S} {i : Dev} {d : LibDoc P D S} {xs : List (LibDoc P D S)} :
      KReach st → (∀ y ∈ d :: xs, y ∈ st.H) →
      KReach ⟨st.H, Function.update st.loc i ((Merge.merge d xs).val ()), st.pws⟩
  /-- Pairing: a new device gets an existing device's local bundle. -/
  | join {st : KState Dev P D S} {i j : Dev} : KReach st →
      KReach ⟨st.H, Function.update st.loc j (st.loc i), st.pws⟩

/-- Every bundle anywhere wraps `DK` for a password some user set. -/
def Good (st : KState Dev P D S) : Prop :=
  (∀ y ∈ st.H, (y.val ()).dk = DK ∧ (y.val ()).pw ∈ st.pws) ∧
    (∀ i, (st.loc i).dk = DK ∧ (st.loc i).pw ∈ st.pws)

theorem merge_val_mem {d : LibDoc P D S} {xs : List (LibDoc P D S)} :
    ∃ y ∈ d :: xs, (Merge.merge d xs).val () = y.val () :=
  ⟨_, Merge.winner_mem () d xs, rfl⟩

theorem KReach.good {st : KState Dev P D S} (h : KReach DK st) : Good DK st := by
  induction h with
  | init p0 d0 hd0 =>
    refine ⟨fun y hy => ?_, fun _ => ⟨rfl, rfl⟩⟩
    rw [List.mem_singleton] at hy; subst hy; rw [hd0]; exact ⟨rfl, rfl⟩
  | @commit st i old new d xs s _ _ hsub _ _ ih =>
    refine ⟨fun y hy => ?_, fun j => ⟨(ih.2 j).1, Or.inr (ih.2 j).2⟩⟩
    rcases List.mem_cons.1 hy with rfl | hy
    · simp only [Merge.apply, Function.update_self]; exact ⟨trivial, Or.inl rfl⟩
    · exact ⟨(ih.1 y hy).1, Or.inr (ih.1 y hy).2⟩
  | @replace st i new _ hnew ih =>
    refine ⟨ih.1, fun j => ?_⟩
    by_cases hj : j = i
    · subst hj; simp [hnew]
    · simp only [Function.update_of_ne hj]; exact ih.2 j
  | @adopt st i d xs _ hsub ih =>
    refine ⟨ih.1, fun j => ?_⟩
    by_cases hj : j = i
    · subst hj; simp only [Function.update_self]
      obtain ⟨y, hy, hv⟩ := merge_val_mem (d := d) (xs := xs)
      rw [hv]; exact ih.1 y (hsub y hy)
    · simp only [Function.update_of_ne hj]; exact ih.2 j
  | @join st i j _ ih =>
    refine ⟨ih.1, fun k => ?_⟩
    by_cases hk : k = j
    · subst hk; simp only [Function.update_self]; exact ih.2 i
    · simp only [Function.update_of_ne hk]; exact ih.2 k

/-- **K2 (no lock-out).** In every reachable state, every device's stored bundle
opens, with a password some user set, to the library's data key. -/
theorem no_lockout {st : KState Dev P D S} (h : KReach DK st) (i : Dev) :
    ∃ p ∈ st.pws, openBundle (st.loc i) p = some DK := by
  obtain ⟨hdk, hpw⟩ := (h.good DK).2 i
  exact ⟨_, hpw, by rw [opens_iff]; exact ⟨rfl, hdk.symm⟩⟩

theorem KReach.hist {st : KState Dev P D S} (h : KReach DK st) : Merge.Hist st.H := by
  induction h with
  | init _ d0 _ => exact Merge.Hist.init d0
  | commit _ _ hsub habove hfresh ih => exact Merge.Hist.write _ _ ih hsub habove hfresh
  | replace _ _ ih => exact ih
  | adopt _ _ ih => exact ih
  | join _ ih => exact ih

/-- **K2 (latest wins).** Adopting from siblings gives the bundle of their
latest-stamped `keys` write. -/
theorem adopt_latest {st : KState Dev P D S} (h : KReach DK st) {d : LibDoc P D S}
    {xs : List (LibDoc P D S)} (hsub : ∀ y ∈ d :: xs, y ∈ st.H) {y : LibDoc P D S}
    (hy : y ∈ d :: xs) (hmax : ∀ z ∈ d :: xs, z.h () ≤ y.h ()) :
    (Merge.merge d xs).val () = y.val () :=
  Merge.shown_is_latest (h.hist DK) hsub hy hmax

/-- After propagation (each device adopted from a sibling set holding the
latest change `y`), every device has `y`'s bundle: the same data key, and
exactly `y`'s password opens it. -/
theorem adopted_agree {st : KState Dev P D S} (h : KReach DK st) {y : LibDoc P D S}
    (hyH : y ∈ st.H) (hmax : ∀ z ∈ st.H, z.h () ≤ y.h ())
    (sib : Dev → LibDoc P D S × List (LibDoc P D S))
    (hsub : ∀ i, ∀ z ∈ (sib i).1 :: (sib i).2, z ∈ st.H)
    (hy : ∀ i, y ∈ (sib i).1 :: (sib i).2) (i : Dev) (p : P) :
    (Merge.merge (sib i).1 (sib i).2).val () = y.val () ∧
      (openBundle ((Merge.merge (sib i).1 (sib i).2).val ()) p = some DK ↔ p = (y.val ()).pw) := by
  have e := adopt_latest DK h (hsub i) (hy i) (fun z hz => hmax z (hsub i z hz))
  refine ⟨e, ?_⟩
  rw [e, opens_iff, ((h.good DK).1 y hyH).1]
  simp

/-- A device's bundle changes only by its own `replace`, `adopt` or `join`:
a device offline during a change keeps opening with the old password. -/
theorem others_keep {loc : Dev → Bundle P D} {i j : Dev} (hij : i ≠ j) (b : Bundle P D) :
    Function.update loc j b i = loc i :=
  Function.update_of_ne hij _ _

/-- The crash window of `change_password` (commit, then `replace_keys`): after
the commit alone the device opens with the old password only; adopting its own
change (the first refresh after opening) moves it to the new one. -/
theorem crash_window {p0 p1 : P} (hne : p1 ≠ p0) {d0 : LibDoc P D S} (hd0 : d0.val () = ⟨p0, DK⟩)
    {s : S} (habove : Merge.Above s (Merge.merge d0 [])) (hfresh : ∀ k, d0.h k ≠ s) (i : Dev) :
    let n := Merge.apply (.set () ⟨p1, DK⟩) (Merge.merge d0 []) s
    let st : KState Dev P D S := ⟨[n, d0], fun _ => ⟨p0, DK⟩, insert p1 {p0}⟩
    KReach DK st ∧ openBundle (st.loc i) p0 = some DK ∧ openBundle (st.loc i) p1 = none ∧
      KReach DK ⟨st.H, Function.update st.loc i ((Merge.merge n []).val ()), st.pws⟩ ∧
      openBundle ((Merge.merge n []).val ()) p1 = some DK := by
  intro n st
  have h0 : KReach DK (⟨[d0], fun _ => ⟨p0, DK⟩, {p0}⟩ : KState Dev P D S) := KReach.init p0 d0 hd0
  have h1 : KReach DK st :=
    KReach.commit (i := i) (old := p0) h0 (by simp [openBundle]) (by simp) habove
      (by intro y hy k; rw [List.mem_singleton] at hy; subst hy; exact hfresh k)
  refine ⟨h1, by simp [st, openBundle], by simp [st, openBundle, hne], KReach.adopt h1 (by simp [st]), ?_⟩
  simp [n, openBundle, Merge.merge, Merge.winner, Merge.apply]

/-- The opposite order (`replace_keys`, crash, commit never made) would undo the
change silently at the next adoption: the record still says the old bundle. -/
theorem wrong_order_reverts {p0 p1 : P} {d0 : LibDoc P D S} (hd0 : d0.val () = ⟨p0, DK⟩) (i : Dev) :
    let loc : Dev → Bundle P D := Function.update (fun _ => ⟨p0, DK⟩) i ⟨p1, DK⟩
    (Function.update loc i ((Merge.merge d0 []).val ())) i = ⟨p0, DK⟩ := by
  simp [Merge.merge, Merge.winner, hd0]

end K2

end SyncModel.Keys
