import SyncModel.Store

/-!
# Device identity and local durability

`Store.lean` assumes that a dot names one write (`ev` is a function). This
file models what is supposed to guarantee it on the desktop
(`store/src/lib.rs`, `store/src/disk.rs`, `core/src/store.rs`) and proves
when it does.

## The model

A *folder* is the library folder at one path: its journal as a list of
units (`U`), how many of them are fsynced (`dur`), and the process running
on it, if any (`Run`). The snapshot + journal pair is one unit list here;
`Durable.lean` proves that compaction and torn tails do not change what a
list replays to (D1, D2), so this is no loss.

Units (`disk::Unit`): `init` (the snapshot `Store::create` writes), `loc`
(a local commit: its dot and its write), `dlt` / `ful` (an applied remote
delta / full reconcile, carrying the sender's exposed state and the writes
it holds), `prn` (a tomb dropped) and `rot` (device-id rotation). A *write*
`W` is a `Store.lean` event plus a payload (a nonce: two writes with equal
events but different sealed payloads are still different writes).

`replay` runs the units like `disk::replay` does; the in-memory replica of a
running folder is always the replay of its units (every change is applied
and appended under one lock, `lib.rs`).

The world (`World`): folders by path, the device markers in app data (by
path, `disk::Marker`), saved copies of folders (`bk`), and what was ever
shown to peers: whole states (`E`, deltas / listings / fetches) and single
writes (`X`, which also covers hello vectors).

Steps (`Step`), in any interleaving and for any number of folders:
- `create` (`Store::create`), `openKeep` / `openRot` (`Store::open` and its
  marker rule, which is a parameter `rule` of the model);
- `commit`, `recvD`, `recvF`, `prune`, `rotate` (each appends one unit);
- `send` (a delta / listing / fetch: only when the gate is open, i.e. the
  durable mark covers every own dot), `hello` (own dots up to the mark);
- the writer's flush in its three steps: `fsync` (captures device and
  counter, makes every written unit durable), `marker` (writes the marker),
  `raise` (`mark_durable`, only if the device id is still the captured one);
  one flush at a time (the writer lock), anything may happen in between;
- `close` (a clean `Store::close`: everything flushed, marker written);
- `cut`: power cut or kill: the process dies, the journal keeps any prefix
  that contains the fsynced units (H4: fsynced bytes survive; the commit
  markers make the unit the grain, `Durable.lean`);
- `copy`: save a copy of the folder as visible on disk (any prefix of the
  written units, fsynced or not: a copy reads the OS cache);
- `restore`: an older copy put back in place (same path, so same marker);
- `place`: a copy put at a new path or on another computer (no marker);
- `wipe`: the folder (or browser storage) deleted.

Assumptions, as definitions rather than axioms: H4 is the definition of
`cut` (and marker writes are atomic and durable when they return); H7 is
that the steps above are the only ways a folder or marker is rolled back or
duplicated; fresh device ids are distinct (drawn from `fresh`; the code
draws 70 random bits).

## Results

- `u2_survives`, `u6_new_id_durable` (any marker rule, so for the code as
  written): an own dot a folder has shown is in its fsynced prefix, and no
  power cut brings back an older device id once a dot of the new one may
  be shown.
- `IdentityNecessity.lean`: with the code's marker rule (`codeRule`), U1 is
  false: concrete executions where two different writes are shown under one
  dot (a copy taken before the fsync, then a power cut; a restored copy
  with an equal counter).
- `u1_clean`: with the corrected rule `cleanRule` (keep the id only if the
  marker says the last session at this path closed cleanly) no dot ever
  names two writes anywhere (folders, copies, peers), so in particular U1.
- `store_assumption_holds`: the payoff. Under `cleanRule`, one history `ev`
  explains every exposed state and every running replica: they are all
  `Reach ev`, so `Reach.vers_eq`, `converge`, `rejoin` apply to them.
- `one_live_per_device`: (U5) a replica never holds two live versions of one
  record written under one device id; so siblings come from different
  device ids and their stamps differ in the device part.
-/

namespace SyncModel.Identity

set_option linter.unusedSectionVars false
open SyncModel

/-- Dots of `Nat` devices are decidable (local to this development). -/
scoped instance decEqDot : DecidableEq (Dot Nat) := fun a b =>
  match a, b with
  | ⟨i, n⟩, ⟨j, m⟩ =>
    if h : i = j ∧ n = m then isTrue (by rw [h.1, h.2])
    else isFalse (fun e => h (by injection e with h1 h2; exact ⟨h1, h2⟩))

/-- A write: its `Store.lean` event and its payload. -/
abbrev W (Rec : Type) := Event Nat Rec × Nat

/-- What a replica knows the writes of: dot ↦ write. -/
abbrev KMap (Rec : Type) := Dot Nat → Option (W Rec)

/-- Journal units (`disk::Unit`, plus the snapshot written at creation). -/
inductive U (Rec : Type) where
  | init (i : Nat)
  | loc (d : Dot Nat) (x : W Rec)
  | dlt (b : State Nat) (m : KMap Rec) (f : VC Nat)
  | ful (b : State Nat) (m : KMap Rec)
  | prn (t : Dot Nat)
  | rot (i : Nat)

/-- A replayed replica: device id, counter, the writes it knows, its store state. -/
structure Img (Rec : Type) where
  dev : Nat
  cnt : Nat
  kn : KMap Rec
  S : State Nat

section Replay
variable {Rec : Type} [Inhabited Rec]

/-- The events a replica's own knowledge gives (what the code computes with). -/
def evOf (kn : KMap Rec) (d : Dot Nat) : Event Nat Rec :=
  match kn d with
  | some x => x.1
  | none => ⟨default, true, vzero⟩

def oor {α : Type} (a b : Option α) : Option α :=
  match a with
  | some x => some x
  | none => b

def blank : Img Rec := ⟨0, 0, fun _ => none, init⟩

/-- Joining what a peer sent: keep what I know, add what I did not. -/
def kjoin (kn m : KMap Rec) : KMap Rec := fun y => oor (kn y) (m y)

/-- One unit, replayed (`disk::replay`). -/
def stepI (I : Img Rec) : U Rec → Img Rec
  | .init i => ⟨i, 0, fun _ => none, init⟩
  | .loc d x => ⟨I.dev, I.cnt + 1, Function.update I.kn d (some x),
      commit (evOf (Function.update I.kn d (some x))) I.S I.dev x.1.rid x.1.put⟩
  | .dlt b m f => ⟨I.dev, I.cnt, kjoin I.kn m, delta (evOf (kjoin I.kn m)) I.S b f⟩
  | .ful b m => ⟨I.dev, I.cnt, kjoin I.kn m, full (evOf (kjoin I.kn m)) I.S b⟩
  | .prn t => ⟨I.dev, I.cnt, I.kn, prune I.S t⟩
  | .rot i => ⟨i, 0, I.kn, I.S⟩

def replay (l : List (U Rec)) : Img Rec := l.foldl stepI blank

theorem replay_snoc (l : List (U Rec)) (u : U Rec) : replay (l ++ [u]) = stepI (replay l) u := by
  simp [replay, List.foldl_append]

/-- `u` names write `x` under dot `d`. -/
def InU : U Rec → Dot Nat → W Rec → Prop
  | .loc d' x', d, x => d' = d ∧ x' = x
  | .dlt _ m _, d, x => m d = some x
  | .ful _ m, d, x => m d = some x
  | _, _, _ => False

/-- Some unit of `l` names write `x` under dot `d`. -/
def InL (l : List (U Rec)) (d : Dot Nat) (x : W Rec) : Prop := ∃ u ∈ l, InU u d x

theorem InL.mono {l l' : List (U Rec)} (h : ∀ u ∈ l, u ∈ l') {d : Dot Nat} {x : W Rec}
    (hx : InL l d x) : InL l' d x := by
  obtain ⟨u, hu, hi⟩ := hx; exact ⟨u, h u hu, hi⟩

theorem InL.take {l : List (U Rec)} {k : Nat} {d : Dot Nat} {x : W Rec} (h : InL (l.take k) d x) :
    InL l d x := h.mono fun _ hu => List.mem_of_mem_take hu

/-- A replica only knows writes its units name. -/
theorem kn_foldl (l : List (U Rec)) : ∀ (I : Img Rec) (d : Dot Nat) (x : W Rec),
    (l.foldl stepI I).kn d = some x → I.kn d = some x ∨ InL l d x := by
  induction l with
  | nil => intro I d x h; exact Or.inl h
  | cons u l ih =>
    intro I d x h
    rcases ih (stepI I u) d x h with h1 | h1
    · cases u with
      | init i => simp [stepI] at h1
      | loc d' x' =>
        simp only [stepI] at h1
        by_cases hd : d = d'
        · subst hd; simp at h1; exact Or.inr ⟨_, List.mem_cons_self .., rfl, h1⟩
        · rw [Function.update_of_ne hd] at h1; exact Or.inl h1
      | dlt b m f =>
        simp only [stepI, kjoin, oor] at h1
        cases hk : I.kn d with
        | some y => rw [hk] at h1; exact Or.inl h1
        | none => rw [hk] at h1; exact Or.inr ⟨_, List.mem_cons_self .., h1⟩
      | ful b m =>
        simp only [stepI, kjoin, oor] at h1
        cases hk : I.kn d with
        | some y => rw [hk] at h1; exact Or.inl h1
        | none => rw [hk] at h1; exact Or.inr ⟨_, List.mem_cons_self .., h1⟩
      | prn t => exact Or.inl h1
      | rot i => exact Or.inl h1
    · exact Or.inr (h1.mono fun v hv => List.mem_cons_of_mem _ hv)

theorem kn_sub {l : List (U Rec)} {d : Dot Nat} {x : W Rec} (h : (replay l).kn d = some x) :
    InL l d x := by
  rcases kn_foldl l blank d x h with h1 | h1
  · simp [blank] at h1
  · exact h1

/-! ## Valid journals: every unit met its precondition when it was appended -/

/-- What `E` is: the exposed states, with the writes they hold. -/
abbrev Exp (Rec : Type) := State Nat → KMap Rec → Prop

/-- The precondition the code checks before journaling `u` on top of `I`. -/
def Ok (E : Exp Rec) (I : Img Rec) : U Rec → Prop
  | .init _ => False
  | .loc d x => d = ⟨I.dev, I.cnt⟩ ∧ I.S.V I.dev = I.cnt ∧ x.1.ctx = I.S.V
  | .dlt b m f => E b m ∧ vle f I.S.V ∧ vle b.H f
  | .ful b m => E b m
  | .prn t => t ∈ I.S.tombs
  | .rot _ => True

inductive Valid (E : Exp Rec) : List (U Rec) → Prop
  | nil : Valid E []
  | init (i : Nat) : Valid E [.init i]
  | snoc {l : List (U Rec)} {u : U Rec} : Valid E l → l ≠ [] → Ok E (replay l) u → Valid E (l ++ [u])

theorem Ok.mono {E E' : Exp Rec} (h : ∀ b m, E b m → E' b m) {I : Img Rec} {u : U Rec}
    (hu : Ok E I u) : Ok E' I u := by
  cases u with
  | dlt b m f => exact ⟨h _ _ hu.1, hu.2⟩
  | ful b m => exact h _ _ hu
  | _ => exact hu

theorem Valid.mono {E E' : Exp Rec} (h : ∀ b m, E b m → E' b m) {l : List (U Rec)}
    (hl : Valid E l) : Valid E' l := by
  induction hl with
  | nil => exact .nil
  | init i => exact .init i
  | snoc _ hne hok ih => exact .snoc ih hne (hok.mono h)

theorem Valid.take {E : Exp Rec} {l : List (U Rec)} (hl : Valid E l) (k : Nat) :
    Valid E (l.take k) := by
  induction hl generalizing k with
  | nil => simp; exact .nil
  | init i =>
    cases k with
    | zero => simp; exact .nil
    | succ k => simp; exact .init i
  | @snoc l u hl hne hok ih =>
    rw [List.take_append]
    by_cases hk : k ≤ l.length
    · have : k - l.length = 0 := by omega
      rw [this, List.take_zero, List.append_nil]; exact ih k
    · rw [List.take_of_length_le (by omega), List.take_of_length_le (by simp; omega)]
      exact .snoc hl hne hok

theorem Valid.snoc' {E : Exp Rec} {l : List (U Rec)} {u : U Rec} (hl : Valid E l) (hne : l ≠ [])
    (hok : Ok E (replay l) u) : Valid E (l ++ [u]) := .snoc hl hne hok

/-- Every own dot below the counter was written by a `loc` unit of the list. -/
theorem own_locs {E : Exp Rec} {l : List (U Rec)} (hl : Valid E l) :
    ∀ n < (replay l).cnt, ∃ x, U.loc ⟨(replay l).dev, n⟩ x ∈ l := by
  induction hl with
  | nil => intro n hn; simp [replay, blank] at hn
  | init i => intro n hn; simp [replay, stepI, blank] at hn
  | @snoc l u _ _ hok ih =>
    intro n hn
    rw [replay_snoc] at hn ⊢
    cases u with
    | init i => exact absurd hok id
    | loc d x =>
      obtain ⟨rfl, _, _⟩ := hok
      simp only [stepI] at hn ⊢
      by_cases h : n < (replay l).cnt
      · obtain ⟨y, hy⟩ := ih n h; exact ⟨y, List.mem_append_left _ hy⟩
      · have : n = (replay l).cnt := by omega
        subst this; exact ⟨x, by simp⟩
    | dlt b m f =>
      obtain ⟨y, hy⟩ := ih n hn; exact ⟨y, List.mem_append_left _ hy⟩
    | ful b m =>
      obtain ⟨y, hy⟩ := ih n hn; exact ⟨y, List.mem_append_left _ hy⟩
    | prn t =>
      obtain ⟨y, hy⟩ := ih n hn; exact ⟨y, List.mem_append_left _ hy⟩
    | rot i => simp [stepI] at hn

/-! ## Anchoring: no rotation beyond the fsynced prefix -/

def IsRot : U Rec → Prop
  | .init _ => True
  | .rot _ => True
  | _ => False

/-- No `init` / `rot` unit lies beyond the first `k` units. -/
def Anchored (l : List (U Rec)) (k : Nat) : Prop := ∀ u ∈ l.drop k, ¬ IsRot u

theorem dev_norot (l : List (U Rec)) : ∀ I : Img Rec, (∀ u ∈ l, ¬ IsRot u) →
    (l.foldl stepI I).dev = I.dev := by
  induction l with
  | nil => intro I _; rfl
  | cons u l ih =>
    intro I h
    rw [List.foldl_cons, ih _ fun v hv => h v (List.mem_cons_of_mem _ hv)]
    have hu := h u (List.mem_cons_self ..)
    cases u <;> first | rfl | exact absurd trivial hu

/-- A power cut that keeps the anchored prefix keeps the device id. -/
theorem Anchored.dev_take {l : List (U Rec)} {k j : Nat} (h : Anchored l k) (hkj : k ≤ j) :
    (replay (l.take j)).dev = (replay l).dev := by
  have e : replay l = (l.drop j).foldl stepI (replay (l.take j)) := by
    unfold replay; rw [← List.foldl_append, List.take_append_drop]
  rw [e, dev_norot]
  intro u hu
  apply h
  have : l.drop j = (l.drop k).drop (j - k) := by rw [List.drop_drop]; congr 1; omega
  rw [this] at hu
  exact List.mem_of_mem_drop hu

theorem Anchored.snoc {l : List (U Rec)} {k : Nat} {u : U Rec} (h : Anchored l k) (hk : k ≤ l.length)
    (hu : ¬ IsRot u) : Anchored (l ++ [u]) k := by
  intro v hv
  rw [List.drop_append_of_le_length hk] at hv
  rcases List.mem_append.1 hv with hv | hv
  · exact h v hv
  · simp at hv; subst hv; exact hu

theorem Anchored.take {l : List (U Rec)} {k j : Nat} (h : Anchored l k) : Anchored (l.take j) k := by
  intro v hv
  rw [List.drop_take] at hv
  exact h v (List.mem_of_mem_take hv)

theorem Anchored.mono {l : List (U Rec)} {k k' : Nat} (h : Anchored l k) (hk : k ≤ k') :
    Anchored l k' := by
  intro v hv
  apply h
  have : l.drop k' = (l.drop k).drop (k' - k) := by rw [List.drop_drop]; congr 1; omega
  rw [this] at hv
  exact List.mem_of_mem_drop hv

theorem anchored_len (l : List (U Rec)) : Anchored l l.length := by
  intro v hv; simp at hv

theorem take_snoc_dur {l : List (U Rec)} {u : U Rec} {k : Nat} (hk : k ≤ l.length) :
    (l ++ [u]).take k = l.take k := by
  rw [List.take_append_of_le_length hk]

/-- Ids named by a unit. -/
def IdsLt (n : Nat) : U Rec → Prop
  | .init i => i < n
  | .rot i => i < n
  | _ => True

theorem dev_lt_foldl (n : Nat) (l : List (U Rec)) : ∀ I : Img Rec, I.dev < n →
    (∀ u ∈ l, IdsLt n u) → (l.foldl stepI I).dev < n := by
  induction l with
  | nil => intro I h _; exact h
  | cons u l ih =>
    intro I hI h
    rw [List.foldl_cons]
    apply ih _ _ fun v hv => h v (List.mem_cons_of_mem _ hv)
    have hu := h u (List.mem_cons_self ..)
    cases u <;> first | exact hI | exact hu

theorem dev_lt_replay {n : Nat} {l : List (U Rec)} (hn : 0 < n) (h : ∀ u ∈ l, IdsLt n u) :
    (replay l).dev < n :=
  dev_lt_foldl n l blank hn h

theorem IdsLt.mono {n n' : Nat} (h : n ≤ n') {u : U Rec} (hu : IdsLt n u) : IdsLt n' u := by
  cases u <;> first | trivial | exact Nat.lt_of_lt_of_le hu h

end Replay

/-! ## The world -/

/-- The device marker (`disk::Marker`). `clean` is not in the code: it is
the field the corrected rule `cleanRule` adds. -/
structure Mk where
  dev : Nat
  cnt : Nat
  clean : Bool

/-- A running process: its replica, the core's durable mark, and the
writer's flush in progress (captured device, counter, marker written). -/
structure Run (Rec : Type) where
  img : Img Rec
  dmark : Nat
  fl : Option (Nat × Nat × Bool)

/-- A library folder: journal units, how many are fsynced, the process on it.
`sh` is bookkeeping, not state: the own dots (of the current id) this folder
has shown, i.e. the highest durable mark a `hello` / `send` used since the
last rotation or restore. -/
structure Folder (Rec : Type) where
  units : List (U Rec)
  dur : Nat
  run : Option (Run Rec)
  sh : Nat

structure World (Rec : Type) where
  fs : Nat → Option (Folder Rec)
  mks : Nat → Option Mk
  bk : List (U Rec) → Prop
  E : Exp Rec
  X : Dot Nat → W Rec → Prop
  fresh : Nat

def World.zero {Rec : Type} : World Rec :=
  ⟨fun _ => none, fun _ => none, fun _ => False, fun _ _ => False, fun _ _ => False, 0⟩

/-- An open-time marker rule: given the marker at this path and the replayed
device and counter, keep the device id? -/
abbrev Rule := Option Mk → Nat → Nat → Prop

/-- `Store::open` as written: keep the id iff the marker names it and the
counter is not below the marker's. -/
def codeRule : Rule := fun m a c => ∃ x, m = some x ∧ x.dev = a ∧ x.cnt ≤ c

/-- The corrected rule: in addition, the last session at this path must have
ended with a clean close (everything fsynced, nothing written after). -/
def cleanRule : Rule := fun m a c => ∃ x, m = some x ∧ x.clean = true ∧ x.dev = a ∧ x.cnt ≤ c

section Steps
variable {Rec : Type} [Inhabited Rec]

/-- Append a unit to a running folder (applied in memory and journaled together). -/
def appendU (f : Folder Rec) (r : Run Rec) (u : U Rec) : Folder Rec :=
  { f with units := f.units ++ [u], run := some { r with img := stepI r.img u } }

def setF (w : World Rec) (p : Nat) (f : Folder Rec) : World Rec :=
  { w with fs := Function.update w.fs p (some f) }

inductive Step (rule : Rule) : World Rec → World Rec → Prop
  /-- `Store::create`: a fresh id, the snapshot written durably, the marker. -/
  | create (w : World Rec) : Step rule w { w with
      fs := Function.update w.fs w.fresh (some ⟨[.init w.fresh], 1, none, 0⟩)
      mks := Function.update w.mks w.fresh (some ⟨w.fresh, 0, true⟩)
      fresh := w.fresh + 1 }
  /-- `Store::open`, marker rule satisfied: keep the id; everything read is
  fsynced and declared durable (`set_gated(true)`); marker written. -/
  | openKeep (w : World Rec) (p : Nat) (f : Folder Rec) :
      w.fs p = some f → f.run = none → f.units ≠ [] →
      rule (w.mks p) (replay f.units).dev (replay f.units).cnt →
      Step rule w { w with
        fs := Function.update w.fs p (some ⟨f.units, f.units.length,
          some ⟨replay f.units, (replay f.units).cnt, none⟩, f.sh⟩)
        mks := Function.update w.mks p (some ⟨(replay f.units).dev, (replay f.units).cnt, false⟩) }
  /-- `Store::open`, marker rule not satisfied: rotate, journal and fsync the
  rotation, then write the marker. -/
  | openRot (w : World Rec) (p : Nat) (f : Folder Rec) :
      w.fs p = some f → f.run = none → f.units ≠ [] →
      ¬ rule (w.mks p) (replay f.units).dev (replay f.units).cnt →
      Step rule w { w with
        fs := Function.update w.fs p (some ⟨f.units ++ [.rot w.fresh], f.units.length + 1,
          some ⟨replay (f.units ++ [.rot w.fresh]), 0, none⟩, 0⟩)
        mks := Function.update w.mks p (some ⟨w.fresh, 0, false⟩)
        fresh := w.fresh + 1 }
  /-- `Replica::commit` (refused with `NeedRotation` when a peer saw more of
  my id), journaled at once. The write's payload is a fresh nonce. -/
  | commit (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) (rid : Rec) (put : Bool) :
      w.fs p = some f → f.run = some r → r.img.S.V r.img.dev = r.img.cnt →
      Step rule w { w with
        fs := Function.update w.fs p
          (some (appendU f r (.loc ⟨r.img.dev, r.img.cnt⟩ (⟨rid, put, r.img.S.V⟩, w.fresh))))
        fresh := w.fresh + 1 }
  /-- `apply_delta` of an exposed state, past the `Gap` and `NeedFull` checks. -/
  | recvD (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) (b : State Nat) (m : KMap Rec)
      (g : VC Nat) : w.fs p = some f → f.run = some r → w.E b m → vle g r.img.S.V → vle b.H g →
      Step rule w (setF w p (appendU f r (.dlt b m g)))
  | recvF (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) (b : State Nat) (m : KMap Rec) :
      w.fs p = some f → f.run = some r → w.E b m →
      Step rule w (setF w p (appendU f r (.ful b m)))
  | prune (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) (t : Dot Nat) :
      w.fs p = some f → f.run = some r → t ∈ r.img.S.tombs →
      Step rule w (setF w p (appendU f r (.prn t)))
  /-- `Replica::rotate` (only with the gate open), journaled. -/
  | rotate (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) :
      w.fs p = some f → f.run = some r → r.img.cnt ≤ r.dmark →
      Step rule w { w with
        fs := Function.update w.fs p (some ⟨f.units ++ [.rot w.fresh], f.dur,
          some ⟨stepI r.img (.rot w.fresh), 0, r.fl⟩, 0⟩)
        fresh := w.fresh + 1 }
  /-- A delta, listing or fetch leaves: only with the gate open. -/
  | send (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) :
      w.fs p = some f → f.run = some r → r.img.cnt ≤ r.dmark →
      Step rule w { w with
        fs := Function.update w.fs p (some { f with sh := max f.sh r.dmark })
        E := fun b m => w.E b m ∨ (b = r.img.S ∧ m = r.img.kn)
        X := fun d x => w.X d x ∨ r.img.kn d = some x }
  /-- A hello / ack: the vector with my own entry up to the durable mark. -/
  | hello (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) :
      w.fs p = some f → f.run = some r →
      Step rule w { w with
        fs := Function.update w.fs p (some { f with sh := max f.sh r.dmark })
        X := fun d x => w.X d x ∨ (r.img.kn d = some x ∧ (d.dev ≠ r.img.dev ∨ d.n < r.dmark)) }
  /-- Flush, step 1 (`sync_journal`): capture device and counter, fsync. -/
  | fsync (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) :
      w.fs p = some f → f.run = some r → r.fl = none →
      Step rule w (setF w p ⟨f.units, f.units.length,
        some ⟨r.img, r.dmark, some (r.img.dev, r.img.cnt, false)⟩, f.sh⟩)
  /-- Flush, step 2: the marker. -/
  | marker (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) (d c : Nat) :
      w.fs p = some f → f.run = some r → r.fl = some (d, c, false) →
      Step rule w { w with
        fs := Function.update w.fs p (some { f with run := some { r with fl := some (d, c, true) } })
        mks := Function.update w.mks p (some ⟨d, c, false⟩) }
  /-- Flush, step 3: `mark_durable`, only if the device is still the captured one. -/
  | raise (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) (d c : Nat) :
      w.fs p = some f → f.run = some r → r.fl = some (d, c, true) →
      Step rule w (setF w p ⟨f.units, f.dur, some ⟨r.img,
        if r.img.dev = d then max r.dmark (min c r.img.cnt) else r.dmark, none⟩, f.sh⟩)
  /-- `Store::close`: everything flushed, the marker written, the process ends. -/
  | close (w : World Rec) (p : Nat) (f : Folder Rec) (r : Run Rec) :
      w.fs p = some f → f.run = some r → r.fl = none → f.dur = f.units.length →
      Step rule w { w with
        fs := Function.update w.fs p (some { f with run := none })
        mks := Function.update w.mks p (some ⟨r.img.dev, r.img.cnt, true⟩) }
  /-- Power cut or kill (H4): any prefix holding the fsynced units survives. -/
  | cut (w : World Rec) (p : Nat) (f : Folder Rec) (k : Nat) :
      w.fs p = some f → f.dur ≤ k → k ≤ f.units.length →
      Step rule w (setF w p { f with units := f.units.take k, run := none })
  /-- A copy of the folder as it reads now (any prefix of what was written). -/
  | copy (w : World Rec) (p : Nat) (f : Folder Rec) (k : Nat) :
      w.fs p = some f → k ≤ f.units.length →
      Step rule w { w with bk := fun l => w.bk l ∨ l = f.units.take k }
  /-- An older copy put back at a path that was in use (same marker). -/
  | restore (w : World Rec) (p : Nat) (l : List (U Rec)) :
      p < w.fresh → (∀ f, w.fs p = some f → f.run = none) → w.bk l →
      Step rule w (setF w p ⟨l, 0, none, 0⟩)
  /-- A copy put at a new path or on another computer (no marker there). -/
  | place (w : World Rec) (l : List (U Rec)) : w.bk l →
      Step rule w { w with
        fs := Function.update w.fs w.fresh (some ⟨l, 0, none, 0⟩)
        fresh := w.fresh + 1 }
  /-- The folder, or the browser's storage, deleted. -/
  | wipe (w : World Rec) (p : Nat) : Step rule w { w with fs := Function.update w.fs p none }

inductive WReach (rule : Rule) : World Rec → Prop
  | zero : WReach rule World.zero
  | step {w w' : World Rec} : WReach rule w → Step rule w w' → WReach rule w'

/-! ## What holds under any marker rule (so for the code as written) -/

structure RunOK (fresh : Nat) (us : List (U Rec)) (dur : Nat) (r : Run Rec) : Prop where
  img : r.img = replay us
  ne : us ≠ []
  dm_le : r.dmark ≤ r.img.cnt
  dm_anch : 0 < r.dmark → Anchored us dur
  dm_own : ∀ n < r.dmark, ∃ x, U.loc ⟨r.img.dev, n⟩ x ∈ us.take dur
  fl : ∀ d c b, r.fl = some (d, c, b) → d < fresh ∧ (d = r.img.dev → c ≤ r.img.cnt ∧
    Anchored us dur ∧ ∀ n < c, ∃ x, U.loc ⟨d, n⟩ x ∈ us.take dur)

structure FolderOK (E : Exp Rec) (fresh : Nat) (f : Folder Rec) : Prop where
  valid : Valid E f.units
  ids : ∀ u ∈ f.units, IdsLt fresh u
  dur_le : f.dur ≤ f.units.length
  sh_anch : 0 < f.sh → Anchored f.units f.dur
  sh_own : ∀ n < f.sh, ∃ x, U.loc ⟨(replay f.units).dev, n⟩ x ∈ f.units.take f.dur
  run : ∀ r, f.run = some r → RunOK fresh f.units f.dur r

structure Base (w : World Rec) : Prop where
  folders : ∀ p f, w.fs p = some f → p < w.fresh ∧ FolderOK w.E w.fresh f
  bk : ∀ l, w.bk l → 0 < w.fresh ∧ Valid w.E l ∧ ∀ u ∈ l, IdsLt w.fresh u

theorem upd_some {α : Type} {fs : Nat → Option α} {p q : Nat} {a g : α}
    (h : Function.update fs p (some a) q = some g) : (q = p ∧ g = a) ∨ (q ≠ p ∧ fs q = some g) := by
  by_cases hq : q = p
  · subst hq; simp at h; exact Or.inl ⟨rfl, h.symm⟩
  · rw [Function.update_of_ne hq] at h; exact Or.inr ⟨hq, h⟩

theorem RunOK.mono {fresh fresh' : Nat} (hf : fresh ≤ fresh') {us : List (U Rec)} {dur : Nat} {r : Run Rec}
    (h : RunOK fresh us dur r) : RunOK fresh' us dur r :=
  { h with fl := fun d c b hfl => ⟨Nat.lt_of_lt_of_le (h.fl d c b hfl).1 hf, (h.fl d c b hfl).2⟩ }

theorem FolderOK.mono {E E' : Exp Rec} {fresh fresh' : Nat} (hE : ∀ b m, E b m → E' b m)
    (hf : fresh ≤ fresh') {f : Folder Rec} (h : FolderOK E fresh f) : FolderOK E' fresh' f :=
  { h with
    valid := h.valid.mono hE
    ids := fun u hu => (h.ids u hu).mono hf
    run := fun r hr => (h.run r hr).mono hf }

theorem take_len_mem {l : List (U Rec)} {k : Nat} {u : U Rec} (h : u ∈ l.take k) :
    u ∈ l.take l.length := by
  rw [List.take_length]; exact List.mem_of_mem_take h

/-- Appending a unit other than a rotation keeps a folder sound. -/
theorem FolderOK.append {E : Exp Rec} {fresh : Nat} {f : Folder Rec} {r : Run Rec} {u : U Rec}
    (h : FolderOK E fresh f) (hr : f.run = some r) (hu : ¬ IsRot u) (hok : Ok E (replay f.units) u) :
    FolderOK E fresh (appendU f r u) := by
  have hR := h.run r hr
  have hdev : (stepI r.img u).dev = r.img.dev := by cases u <;> first | rfl | exact absurd trivial hu
  have hcnt : r.img.cnt ≤ (stepI r.img u).cnt := by
    cases u <;> first | exact Nat.le_refl _ | exact Nat.le_succ _ | exact absurd trivial hu
  have hrep : replay (f.units ++ [u]) = stepI r.img u := by rw [replay_snoc, hR.img]
  have htk : (f.units ++ [u]).take f.dur = f.units.take f.dur := take_snoc_dur h.dur_le
  have hids : IdsLt fresh u := by cases u <;> simp_all [IdsLt, IsRot]
  refine ⟨.snoc h.valid hR.ne hok, ?_, ?_, ?_, ?_, ?_⟩
  · intro v hv
    rcases List.mem_append.1 hv with hv | hv
    · exact h.ids v hv
    · simp at hv; subst hv; exact hids
  · simp only [appendU, List.length_append]; have := h.dur_le; simp at this ⊢; omega
  · intro hs; exact (h.sh_anch hs).snoc h.dur_le hu
  · intro n hn
    obtain ⟨x, hx⟩ := h.sh_own n hn
    refine ⟨x, ?_⟩
    simp only [appendU]
    rw [htk, hrep, hdev, hR.img]
    exact hx
  · intro r' hr'
    simp only [appendU, Option.some.injEq] at hr'
    subst hr'
    refine ⟨hrep.symm, by simp [appendU], ?_, ?_, ?_, ?_⟩
    · exact Nat.le_trans hR.dm_le hcnt
    · intro hd; exact (hR.dm_anch hd).snoc h.dur_le hu
    · intro n hn
      obtain ⟨x, hx⟩ := hR.dm_own n hn
      exact ⟨x, by simp only [appendU]; rw [htk, hdev]; exact hx⟩
    · intro d c b hfl
      obtain ⟨hd, hfl⟩ := hR.fl d c b hfl
      refine ⟨hd, fun hde => ?_⟩
      rw [hdev] at hde
      obtain ⟨h1, h2, h3⟩ := hfl hde
      refine ⟨Nat.le_trans h1 hcnt, h2.snoc h.dur_le hu, fun n hn => ?_⟩
      obtain ⟨x, hx⟩ := h3 n hn
      exact ⟨x, by simp only [appendU]; rw [htk]; exact hx⟩

/-- The rule-independent invariant holds in every reachable world. -/
theorem Base.step {rule : Rule} {w w' : World Rec} (hw : Base w) (hs : Step rule w w') : Base w' := by
  cases hs with
  | create =>
    refine ⟨fun q g hq => ?_, fun l hl => ?_⟩
    · rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
      · refine ⟨Nat.lt_succ_self _, .init _, ?_, by simp, by simp, by simp, by simp⟩
        intro u hu; simp at hu; subst hu; exact Nat.lt_succ_self _
      · obtain ⟨hp, hf⟩ := hw.folders q g hq
        exact ⟨Nat.lt_succ_of_lt hp, hf.mono (fun _ _ h => h) (Nat.le_succ _)⟩
    · obtain ⟨_, h1, h2⟩ := hw.bk l hl
      exact ⟨Nat.succ_pos _, h1, fun u hu => (h2 u hu).mono (Nat.le_succ _)⟩
  | openKeep p f hf hrun hne hrule =>
    refine ⟨fun q g hq => ?_, hw.bk⟩
    obtain ⟨hp, hF⟩ := hw.folders p f hf
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · refine ⟨hp, hF.valid, hF.ids, le_refl _, fun _ => anchored_len _, ?_, ?_⟩
      · intro n hn
        obtain ⟨x, hx⟩ := hF.sh_own n hn
        exact ⟨x, take_len_mem hx⟩
      · intro r hr
        simp only [Option.some.injEq] at hr
        subst hr
        refine ⟨rfl, hne, le_refl _, fun _ => anchored_len _, ?_, by simp⟩
        intro n hn
        obtain ⟨x, hx⟩ := own_locs hF.valid n hn
        exact ⟨x, by rw [List.take_length]; exact hx⟩
    · exact hw.folders q g hq
  | openRot p f hf hrun hne hrule =>
    refine ⟨fun q g hq => ?_, fun l hl => ?_⟩
    · obtain ⟨hp, hF⟩ := hw.folders p f hf
      rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
      · refine ⟨Nat.lt_succ_of_lt hp, .snoc hF.valid hne trivial, ?_, by simp, by simp, by simp, ?_⟩
        · intro u hu
          rcases List.mem_append.1 hu with hu | hu
          · exact (hF.ids u hu).mono (Nat.le_succ _)
          · simp at hu; subst hu; exact Nat.lt_succ_self _
        · intro r hr
          simp only [Option.some.injEq] at hr
          subst hr
          exact ⟨rfl, by simp, Nat.zero_le _, by simp, by simp, by simp⟩
      · obtain ⟨hp, hf⟩ := hw.folders q g hq
        exact ⟨Nat.lt_succ_of_lt hp, hf.mono (fun _ _ h => h) (Nat.le_succ _)⟩
    · obtain ⟨h0, h1, h2⟩ := hw.bk l hl
      exact ⟨Nat.succ_pos _, h1, fun u hu => (h2 u hu).mono (Nat.le_succ _)⟩
  | commit p f r rid put hf hr hV =>
    refine ⟨fun q g hq => ?_, fun l hl => ?_⟩
    · obtain ⟨hp, hF⟩ := hw.folders p f hf
      rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
      · refine ⟨Nat.lt_succ_of_lt hp, ?_⟩
        refine FolderOK.append (hF.mono (fun _ _ h => h) (Nat.le_succ _)) hr (fun h => h) ?_
        rw [← (hF.run r hr).img]
        exact ⟨rfl, hV, rfl⟩
      · obtain ⟨hp, hf⟩ := hw.folders q g hq
        exact ⟨Nat.lt_succ_of_lt hp, hf.mono (fun _ _ h => h) (Nat.le_succ _)⟩
    · obtain ⟨_, h1, h2⟩ := hw.bk l hl
      exact ⟨Nat.succ_pos _, h1, fun u hu => (h2 u hu).mono (Nat.le_succ _)⟩
  | recvD p f r b m g hf hr hE h1 h2 =>
    refine ⟨fun q g' hq => ?_, hw.bk⟩
    obtain ⟨hp, hF⟩ := hw.folders p f hf
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · refine ⟨hp, hF.append hr (fun h => h) ?_⟩
      rw [← (hF.run r hr).img]; exact ⟨hE, h1, h2⟩
    · exact hw.folders q g' hq
  | recvF p f r b m hf hr hE =>
    refine ⟨fun q g' hq => ?_, hw.bk⟩
    obtain ⟨hp, hF⟩ := hw.folders p f hf
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · refine ⟨hp, hF.append hr (fun h => h) ?_⟩
      rw [← (hF.run r hr).img]; exact hE
    · exact hw.folders q g' hq
  | prune p f r t hf hr ht =>
    refine ⟨fun q g' hq => ?_, hw.bk⟩
    obtain ⟨hp, hF⟩ := hw.folders p f hf
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · refine ⟨hp, hF.append hr (fun h => h) ?_⟩
      rw [← (hF.run r hr).img]; exact ht
    · exact hw.folders q g' hq
  | rotate p f r hf hr hgate =>
    refine ⟨fun q g hq => ?_, fun l hl => ?_⟩
    · obtain ⟨hp, hF⟩ := hw.folders p f hf
      have hR := hF.run r hr
      rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
      · refine ⟨Nat.lt_succ_of_lt hp, .snoc hF.valid hR.ne trivial, ?_, ?_, by simp, by simp, ?_⟩
        · intro u hu
          rcases List.mem_append.1 hu with hu | hu
          · exact (hF.ids u hu).mono (Nat.le_succ _)
          · simp at hu; subst hu; exact Nat.lt_succ_self _
        · have := hF.dur_le; simp; omega
        · intro r' hr'
          simp only [Option.some.injEq] at hr'
          subst hr'
          refine ⟨by rw [replay_snoc, hR.img], by simp, Nat.zero_le _, by simp, by simp, ?_⟩
          intro d c b hfl
          obtain ⟨hd, _⟩ := hR.fl d c b hfl
          refine ⟨Nat.lt_succ_of_lt hd, fun hde => ?_⟩
          simp only [stepI] at hde
          omega
      · obtain ⟨hp, hf⟩ := hw.folders q g hq
        exact ⟨Nat.lt_succ_of_lt hp, hf.mono (fun _ _ h => h) (Nat.le_succ _)⟩
    · obtain ⟨_, h1, h2⟩ := hw.bk l hl
      exact ⟨Nat.succ_pos _, h1, fun u hu => (h2 u hu).mono (Nat.le_succ _)⟩
  | send p f r hf hr hgate =>
    have hE : ∀ b m, w.E b m → w.E b m ∨ (b = r.img.S ∧ m = r.img.kn) := fun _ _ h => Or.inl h
    refine ⟨fun q g hq => ?_, fun l hl => ?_⟩
    · obtain ⟨hp, hF⟩ := hw.folders p f hf
      have hR := hF.run r hr
      rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
      · refine ⟨hp, hF.valid.mono hE, hF.ids, hF.dur_le, ?_, ?_, fun r' hr' => hF.run r' hr'⟩
        · intro hs
          rcases lt_max_iff.1 hs with hs | hs
          · exact hF.sh_anch hs
          · exact hR.dm_anch hs
        · intro n hn
          rcases lt_max_iff.1 hn with hn | hn
          · exact hF.sh_own n hn
          · rw [← hR.img]; exact hR.dm_own n hn
      · obtain ⟨hp, hf⟩ := hw.folders q g hq
        exact ⟨hp, hf.mono hE (le_refl _)⟩
    · obtain ⟨h0, h1, h2⟩ := hw.bk l hl
      exact ⟨h0, h1.mono hE, h2⟩
  | hello p f r hf hr =>
    refine ⟨fun q g hq => ?_, hw.bk⟩
    obtain ⟨hp, hF⟩ := hw.folders p f hf
    have hR := hF.run r hr
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · refine ⟨hp, hF.valid, hF.ids, hF.dur_le, ?_, ?_, fun r' hr' => hF.run r' hr'⟩
      · intro hs
        rcases lt_max_iff.1 hs with hs | hs
        · exact hF.sh_anch hs
        · exact hR.dm_anch hs
      · intro n hn
        rcases lt_max_iff.1 hn with hn | hn
        · exact hF.sh_own n hn
        · rw [← hR.img]; exact hR.dm_own n hn
    · exact hw.folders q g hq
  | fsync p f r hf hr hfl =>
    refine ⟨fun q g hq => ?_, hw.bk⟩
    obtain ⟨hp, hF⟩ := hw.folders p f hf
    have hR := hF.run r hr
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · refine ⟨hp, hF.valid, hF.ids, le_refl _, fun _ => anchored_len _, ?_, ?_⟩
      · intro n hn
        obtain ⟨x, hx⟩ := hF.sh_own n hn
        exact ⟨x, take_len_mem hx⟩
      · intro r' hr'
        simp only [Option.some.injEq] at hr'
        subst hr'
        refine ⟨hR.img, hR.ne, hR.dm_le, fun _ => anchored_len _, ?_, ?_⟩
        · intro n hn
          obtain ⟨x, hx⟩ := hR.dm_own n hn
          exact ⟨x, take_len_mem hx⟩
        · intro d c b hfl'
          simp only [Option.some.injEq, Prod.mk.injEq] at hfl'
          obtain ⟨rfl, rfl, rfl⟩ := hfl'
          refine ⟨?_, fun _ => ⟨le_refl _, anchored_len _, fun n hn => ?_⟩⟩
          · rw [hR.img]
            exact dev_lt_replay (Nat.lt_of_le_of_lt (Nat.zero_le _) hp) hF.ids
          · rw [hR.img] at hn ⊢
            obtain ⟨x, hx⟩ := own_locs hF.valid n hn
            exact ⟨x, by rw [List.take_length]; exact hx⟩
    · exact hw.folders q g hq
  | marker p f r d c hf hr hfl =>
    refine ⟨fun q g hq => ?_, hw.bk⟩
    obtain ⟨hp, hF⟩ := hw.folders p f hf
    have hR := hF.run r hr
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · refine ⟨hp, hF.valid, hF.ids, hF.dur_le, hF.sh_anch, hF.sh_own, fun r' hr' => ?_⟩
      simp only [Option.some.injEq] at hr'
      subst hr'
      refine ⟨hR.img, hR.ne, hR.dm_le, hR.dm_anch, hR.dm_own, fun d' c' b' hfl' => ?_⟩
      cases hfl'
      exact hR.fl d c false hfl
    · exact hw.folders q g hq
  | raise p f r d c hf hr hfl =>
    refine ⟨fun q g hq => ?_, hw.bk⟩
    obtain ⟨hp, hF⟩ := hw.folders p f hf
    have hR := hF.run r hr
    obtain ⟨_, hflo⟩ := hR.fl d c true hfl
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · refine ⟨hp, hF.valid, hF.ids, hF.dur_le, hF.sh_anch, hF.sh_own, fun r' hr' => ?_⟩
      simp only [Option.some.injEq] at hr'
      subst hr'
      by_cases hde : r.img.dev = d
      · obtain ⟨_, h2, h3⟩ := hflo hde.symm
        refine ⟨hR.img, hR.ne, ?_, fun _ => h2, ?_, ?_⟩
        · dsimp only; simp only [hde, ↓reduceIte]; exact Nat.max_le.2 ⟨hR.dm_le, Nat.min_le_right _ _⟩
        · dsimp only; simp only [hde, ↓reduceIte]
          intro n hn
          rcases lt_max_iff.1 hn with hn | hn
          · rw [← hde]; exact hR.dm_own n hn
          · obtain ⟨x, hx⟩ := h3 n (Nat.lt_of_lt_of_le hn (Nat.min_le_left _ _))
            exact ⟨x, hx⟩
        · intro d' c' b' h; simp at h
      · refine ⟨hR.img, hR.ne, ?_, ?_, ?_, ?_⟩
        · dsimp only; simp only [hde, ↓reduceIte]; exact hR.dm_le
        · dsimp only; simp only [hde, ↓reduceIte]; exact hR.dm_anch
        · dsimp only; simp only [hde, ↓reduceIte]; exact hR.dm_own
        · intro d' c' b' h; simp at h
    · exact hw.folders q g hq
  | close p f r hf hr hfl hdur =>
    refine ⟨fun q g hq => ?_, hw.bk⟩
    obtain ⟨hp, hF⟩ := hw.folders p f hf
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · exact ⟨hp, hF.valid, hF.ids, hF.dur_le, hF.sh_anch, hF.sh_own, fun r' hr' => by simp at hr'⟩
    · exact hw.folders q g hq
  | cut p f k hf hk1 hk2 =>
    refine ⟨fun q g hq => ?_, hw.bk⟩
    obtain ⟨hp, hF⟩ := hw.folders p f hf
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · refine ⟨hp, hF.valid.take k, fun u hu => hF.ids u (List.mem_of_mem_take hu), ?_,
        fun hs => (hF.sh_anch hs).take, ?_, fun r' hr' => by simp at hr'⟩
      · simp; omega
      · intro n hn
        obtain ⟨x, hx⟩ := hF.sh_own n hn
        refine ⟨x, ?_⟩
        simp only
        rw [(hF.sh_anch (Nat.lt_of_le_of_lt (Nat.zero_le _) hn)).dev_take hk1, List.take_take,
          Nat.min_eq_left hk1]
        exact hx
    · exact hw.folders q g hq
  | copy p f k hf hk =>
    refine ⟨hw.folders, fun l hl => ?_⟩
    rcases hl with hl | rfl
    · exact hw.bk l hl
    · obtain ⟨hp, hF⟩ := hw.folders p f hf
      exact ⟨Nat.lt_of_le_of_lt (Nat.zero_le _) hp, hF.valid.take k,
        fun u hu => hF.ids u (List.mem_of_mem_take hu)⟩
  | restore p l hp hrun hl =>
    refine ⟨fun q g hq => ?_, hw.bk⟩
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · obtain ⟨_, h1, h2⟩ := hw.bk l hl
      exact ⟨hp, h1, h2, by simp, by simp, by simp, by simp⟩
    · exact hw.folders q g hq
  | place l hl =>
    refine ⟨fun q g hq => ?_, fun l' hl' => ?_⟩
    · rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
      · obtain ⟨_, h1, h2⟩ := hw.bk l hl
        exact ⟨Nat.lt_succ_self _, h1, fun u hu => (h2 u hu).mono (Nat.le_succ _), by simp, by simp,
          by simp, by simp⟩
      · obtain ⟨hp, hf⟩ := hw.folders q g hq
        exact ⟨Nat.lt_succ_of_lt hp, hf.mono (fun _ _ h => h) (Nat.le_succ _)⟩
    · obtain ⟨_, h1, h2⟩ := hw.bk l' hl'
      exact ⟨Nat.succ_pos _, h1, fun u hu => (h2 u hu).mono (Nat.le_succ _)⟩
  | wipe p =>
    refine ⟨fun q g hq => ?_, hw.bk⟩
    by_cases hqp : q = p
    · subst hqp; simp at hq
    · change Function.update w.fs p none q = some g at hq
      rw [Function.update_of_ne hqp] at hq; exact hw.folders q g hq

theorem WReach.base {rule : Rule} {w : World Rec} (h : WReach rule w) : Base w := by
  induction h with
  | zero => exact ⟨fun _ _ h => by simp [World.zero] at h, fun _ h => by simp [World.zero] at h⟩
  | step _ hs ih => exact ih.step hs

/-- **U2.** Under any marker rule (so for the code as written): an own dot a
folder has shown (hello or delta) is in its fsynced prefix. Whatever power
cut comes later (any `cut` keeps a prefix of at least `dur` units), the
folder comes back with the same device id and the write of that dot. -/
theorem u2_survives {rule : Rule} {w : World Rec} (h : WReach rule w) {p : Nat} {f : Folder Rec}
    (hf : w.fs p = some f) {n : Nat} (hn : n < f.sh) {k : Nat} (hk : f.dur ≤ k) :
    (replay (f.units.take k)).dev = (replay f.units).dev ∧
      ∃ x, U.loc ⟨(replay f.units).dev, n⟩ x ∈ f.units.take k := by
  obtain ⟨_, hF⟩ := h.base.folders p f hf
  have ha := hF.sh_anch (Nat.lt_of_le_of_lt (Nat.zero_le _) hn)
  obtain ⟨x, hx⟩ := hF.sh_own n hn
  refine ⟨ha.dev_take hk, x, ?_⟩
  have : f.units.take f.dur = (f.units.take k).take f.dur := by
    rw [List.take_take, Nat.min_eq_left hk]
  rw [this] at hx
  exact List.mem_of_mem_take hx

/-- **U6.** Once the durable mark of the current id is above zero (a dot of
it may be shown), its rotation is fsynced: no power cut brings back an
older id. (`rotate` needs the gate open, and `raise` only marks dots of the
id the flush captured, so a flush racing a rotation marks nothing.) -/
theorem u6_new_id_durable {rule : Rule} {w : World Rec} (h : WReach rule w) {p : Nat}
    {f : Folder Rec} {r : Run Rec} (hf : w.fs p = some f) (hr : f.run = some r) (hd : 0 < r.dmark)
    {k : Nat} (hk : f.dur ≤ k) : (replay (f.units.take k)).dev = r.img.dev := by
  obtain ⟨_, hF⟩ := h.base.folders p f hf
  have hR := hF.run r hr
  rw [(hR.dm_anch hd).dev_take hk, hR.img]

/-- The own dots a running folder may show are fsynced (the durability gate). -/
theorem gate_durable {rule : Rule} {w : World Rec} (h : WReach rule w) {p : Nat}
    {f : Folder Rec} {r : Run Rec} (hf : w.fs p = some f) (hr : f.run = some r) {n : Nat}
    (hn : n < r.dmark) : ∃ x, U.loc ⟨r.img.dev, n⟩ x ∈ f.units.take f.dur := by
  obtain ⟨_, hF⟩ := h.base.folders p f hf
  exact (hF.run r hr).dm_own n hn

end Steps

/-! ## The store layer: a replayed replica is `Reach` for any history that
agrees with what it knows -/

section StoreLayer
variable {Rec : Type} [Inhabited Rec]

/-- `ev` agrees with the writes `kn` knows. -/
def Agrees (ev : Dot Nat → Event Nat Rec) (kn : KMap Rec) : Prop :=
  ∀ d x, kn d = some x → ev d = x.1

/-- `kn` knows exactly the dots `V` covers. -/
def Dom (kn : KMap Rec) (V : VC Nat) : Prop := ∀ d, (∃ x, kn d = some x) ↔ cov V d

/-- Every exposed state knows exactly what it covers and is `Reach` for any
history agreeing with it. -/
def ExpOK (E : Exp Rec) : Prop :=
  ∀ b m, E b m → Dom m b.V ∧ ∀ ev, Agrees ev m → Reach ev b

theorem commit_congr {ev1 ev2 : Dot Nat → Event Nat Rec} {s : State Nat} {i : Nat} {r : Rec}
    {p : Bool} (h : ∀ x, x ∈ s.vers ∨ x ∈ s.tombs → ev1 x = ev2 x) :
    commit ev1 s i r p = commit ev2 s i r p := by
  unfold commit
  congr 1
  · ext x
    show ((x ∈ s.vers ∧ (ev1 x).rid ≠ r) ∨ _) ↔ ((x ∈ s.vers ∧ (ev2 x).rid ≠ r) ∨ _)
    exact or_congr (and_congr_right fun hx => by rw [h x (Or.inl hx)]) Iff.rfl
  · ext x
    show ((x ∈ s.tombs ∧ (ev1 x).rid ≠ r) ∨ _) ↔ ((x ∈ s.tombs ∧ (ev2 x).rid ≠ r) ∨ _)
    exact or_congr (and_congr_right fun hx => by rw [h x (Or.inr hx)]) Iff.rfl

theorem merge_congr {ev1 ev2 : Dot Nat → Event Nat Rec} {a : State Nat} {bV : VC Nat}
    {bv bt : Set (Dot Nat)} {ids : Rec → Prop} {H : VC Nat}
    (h : ∀ x, x ∈ a.vers ∨ x ∈ bv ∨ x ∈ bt → ev1 x = ev2 x) :
    merge ev1 a bV bv bt ids H = merge ev2 a bV bv bt ids H := by
  unfold merge
  congr 1
  · ext x
    by_cases hx : x ∈ a.vers ∨ x ∈ bv
    · have e := h x (by tauto)
      simp only [Set.mem_ofPred_eq, e]
    · simp only [Set.mem_ofPred_eq]; tauto
  · ext x
    by_cases hx : x ∈ bt
    · have e := h x (Or.inr (Or.inr hx))
      simp only [Set.mem_ofPred_eq, e]
    · simp only [Set.mem_ofPred_eq]; tauto

theorem delta_congr {ev1 ev2 : Dot Nat → Event Nat Rec} {a b : State Nat} {f : VC Nat}
    (h : ∀ x, x ∈ a.vers ∨ x ∈ b.vers ∨ x ∈ b.tombs → ev1 x = ev2 x) :
    delta ev1 a b f = delta ev2 a b f := by
  unfold delta
  have hids : deltaIds ev1 b f = deltaIds ev2 b f := by
    funext r
    apply propext
    unfold deltaIds
    refine exists_congr fun x => ⟨fun ⟨hm, hr, hc⟩ => ⟨hm, ?_, hc⟩, fun ⟨hm, hr, hc⟩ => ⟨hm, ?_, hc⟩⟩
    · rw [← h x (Or.inr hm)]; exact hr
    · rw [h x (Or.inr hm)]; exact hr
  rw [hids]
  exact merge_congr h

theorem full_congr {ev1 ev2 : Dot Nat → Event Nat Rec} {a b : State Nat}
    (h : ∀ x, x ∈ a.vers ∨ x ∈ b.vers ∨ x ∈ b.tombs → ev1 x = ev2 x) :
    full ev1 a b = full ev2 a b := by
  unfold full
  refine merge_congr fun x hx => h x ?_
  rcases hx with hx | hx | hx
  · exact Or.inl hx
  · exact Or.inr (Or.inl hx.1)
  · exact Or.inr (Or.inr hx)

theorem evOf_agree {kn : KMap Rec} {ev : Dot Nat → Event Nat Rec} (h : Agrees ev kn) {x : Dot Nat}
    {y : W Rec} (hx : kn x = some y) : evOf kn x = ev x := by
  simp only [evOf, hx]; exact (h x y hx).symm

theorem kjoin_some {kn m : KMap Rec} {d : Dot Nat} {x : W Rec} (h : kjoin kn m d = some x) :
    kn d = some x ∨ (kn d = none ∧ m d = some x) := by
  simp only [kjoin, oor] at h
  cases hk : kn d with
  | some y => rw [hk] at h; exact Or.inl h
  | none => rw [hk] at h; exact Or.inr ⟨rfl, h⟩

theorem kjoin_of_left {kn m : KMap Rec} {d : Dot Nat} {x : W Rec} (h : kn d = some x) :
    kjoin kn m d = some x := by simp [kjoin, oor, h]

theorem kjoin_of_right {kn m : KMap Rec} {d : Dot Nat} {x : W Rec} (h : m d = some x) :
    ∃ y, kjoin kn m d = some y := by
  cases hk : kn d with
  | some y => exact ⟨y, kjoin_of_left hk⟩
  | none => exact ⟨x, by simp [kjoin, oor, hk, h]⟩

/-- A valid journal whose writes are consistent replays to a replica that
knows exactly what it covers and is `Reach ev` for every `ev` agreeing with
it (so `Store.lean` applies to it). -/
theorem reach_replay {E : Exp Rec} (hE : ExpOK E) {l : List (U Rec)} (hl : Valid E l)
    (hc : ∀ d x y, InL l d x → InL l d y → x = y) :
    Dom (replay l).kn (replay l).S.V ∧ ∀ ev, Agrees ev (replay l).kn → Reach ev (replay l).S := by
  induction hl with
  | nil =>
    refine ⟨fun d => ?_, fun ev _ => Reach.init⟩
    simp only [replay, List.foldl_nil, blank]
    exact ⟨fun ⟨_, h⟩ => by simp at h, fun h => absurd h (not_cov_zero d)⟩
  | init i =>
    refine ⟨fun d => ?_, fun ev _ => Reach.init⟩
    simp only [replay, List.foldl_cons, List.foldl_nil, stepI]
    exact ⟨fun ⟨_, h⟩ => by simp at h, fun h => absurd h (not_cov_zero d)⟩
  | @snoc l u hl _ hok ih =>
    have hc' : ∀ d x y, InL l d x → InL l d y → x = y := fun d x y h1 h2 =>
      hc d x y (h1.mono fun v hv => List.mem_append_left _ hv)
        (h2.mono fun v hv => List.mem_append_left _ hv)
    obtain ⟨hdom, hreach⟩ := ih hc'
    rw [replay_snoc]
    have hknown : ∀ d y, (replay l).kn d = some y → InL (l ++ [u]) d y := fun d y h =>
      (kn_sub h).mono fun v hv => List.mem_append_left _ hv
    cases u with
    | init i => exact absurd hok id
    | loc d x =>
      obtain ⟨hd, hV, hctx⟩ := hok
      have hnot : (replay l).kn d = none := by
        cases h : (replay l).kn d with
        | none => rfl
        | some y =>
          have := (hdom d).1 ⟨y, h⟩
          rw [hd] at this; unfold cov at this; simp only at this; omega
      have hdd : d = ⟨(replay l).dev, (replay l).S.V (replay l).dev⟩ := by rw [hd, hV]
      refine ⟨fun e => ?_, fun ev hag => ?_⟩
      · simp only [stepI, commit]
        rw [cov_update]
        by_cases he : e = d
        · subst he; simp [hdd]
        · rw [Function.update_of_ne he, hdom e]; simp [← hdd, he]
      · have hag' : ∀ e y, Function.update (replay l).kn d (some x) e = some y → ev e = y.1 :=
          fun e y h => hag e y (by simp only [stepI]; exact h)
        have hag0 : Agrees ev (replay l).kn := fun e y h => by
          have he : e ≠ d := fun he => by rw [he, hnot] at h; exact absurd h (by simp)
          exact hag' e y (by rw [Function.update_of_ne he]; exact h)
        have hS := hreach ev hag0
        simp only [stepI]
        rw [commit_congr (ev2 := ev)]
        · apply Reach.commit hS
          have := hag' d x (by simp)
          rw [← hdd, this, ← hctx]
        · intro e he
          have hcov : cov (replay l).S.V e := by
            rcases he with he | he
            · exact hS.inv.vers_cov he
            · exact (hS.inv.tombs_ok e he).1
          obtain ⟨y, hy⟩ := (hdom e).2 hcov
          have hne : e ≠ d := fun h => by rw [h, hnot] at hy; exact absurd hy (by simp)
          have hy' : Function.update (replay l).kn d (some x) e = some y := by
            rw [Function.update_of_ne hne]; exact hy
          exact evOf_agree hag' hy'
    | dlt b m f =>
      obtain ⟨hEb, hf, hH⟩ := hok
      obtain ⟨hdm, hrb⟩ := hE b m hEb
      refine ⟨fun e => ?_, fun ev hag => ?_⟩
      · simp only [stepI, delta, merge]
        rw [cov_join, ← hdom e, ← hdm e]
        constructor
        · rintro ⟨y, hy⟩
          rcases kjoin_some hy with hy | ⟨_, hy⟩
          · exact Or.inl ⟨y, hy⟩
          · exact Or.inr ⟨y, hy⟩
        · rintro (⟨y, hy⟩ | ⟨y, hy⟩)
          · exact ⟨y, kjoin_of_left hy⟩
          · exact kjoin_of_right hy
      · have hag' : Agrees ev (kjoin (replay l).kn m) := fun e y h => hag e y (by simp only [stepI]; exact h)
        have hagI : Agrees ev (replay l).kn := fun e y h => hag' e y (kjoin_of_left h)
        have hagm : Agrees ev m := by
          intro e y h
          cases hk : (replay l).kn e with
          | none => exact hag' e y (by simp [kjoin, oor, hk, h])
          | some z =>
            have := hc e z y (hknown e z hk)
              ⟨_, List.mem_append_right _ (List.mem_singleton_self _), h⟩
            subst this; exact hagI e z hk
        have hS := hreach ev hagI
        have hb := hrb ev hagm
        simp only [stepI]
        rw [delta_congr (ev2 := ev)]
        · exact Reach.delta hS hb hf hH
        · intro e he
          have hcov : cov (replay l).S.V e ∨ cov b.V e := by
            rcases he with he | he | he
            · exact Or.inl (hS.inv.vers_cov he)
            · exact Or.inr (hb.inv.vers_cov he)
            · exact Or.inr (hb.inv.tombs_ok e he).1
          obtain ⟨y, hy⟩ : ∃ y, kjoin (replay l).kn m e = some y := by
            rcases hcov with hcov | hcov
            · obtain ⟨y, hy⟩ := (hdom e).2 hcov; exact ⟨y, kjoin_of_left hy⟩
            · obtain ⟨y, hy⟩ := (hdm e).2 hcov; exact kjoin_of_right hy
          exact evOf_agree hag' hy
    | ful b m =>
      have hEb : E b m := hok
      obtain ⟨hdm, hrb⟩ := hE b m hEb
      refine ⟨fun e => ?_, fun ev hag => ?_⟩
      · simp only [stepI, full, merge]
        rw [cov_join, ← hdom e, ← hdm e]
        constructor
        · rintro ⟨y, hy⟩
          rcases kjoin_some hy with hy | ⟨_, hy⟩
          · exact Or.inl ⟨y, hy⟩
          · exact Or.inr ⟨y, hy⟩
        · rintro (⟨y, hy⟩ | ⟨y, hy⟩)
          · exact ⟨y, kjoin_of_left hy⟩
          · exact kjoin_of_right hy
      · have hag' : Agrees ev (kjoin (replay l).kn m) := fun e y h => hag e y (by simp only [stepI]; exact h)
        have hagI : Agrees ev (replay l).kn := fun e y h => hag' e y (kjoin_of_left h)
        have hagm : Agrees ev m := by
          intro e y h
          cases hk : (replay l).kn e with
          | none => exact hag' e y (by simp [kjoin, oor, hk, h])
          | some z =>
            have := hc e z y (hknown e z hk)
              ⟨_, List.mem_append_right _ (List.mem_singleton_self _), h⟩
            subst this; exact hagI e z hk
        have hS := hreach ev hagI
        have hb := hrb ev hagm
        simp only [stepI]
        rw [full_congr (ev2 := ev)]
        · exact Reach.full hS hb
        · intro e he
          have hcov : cov (replay l).S.V e ∨ cov b.V e := by
            rcases he with he | he | he
            · exact Or.inl (hS.inv.vers_cov he)
            · exact Or.inr (hb.inv.vers_cov he)
            · exact Or.inr (hb.inv.tombs_ok e he).1
          obtain ⟨y, hy⟩ : ∃ y, kjoin (replay l).kn m e = some y := by
            rcases hcov with hcov | hcov
            · obtain ⟨y, hy⟩ := (hdom e).2 hcov; exact ⟨y, kjoin_of_left hy⟩
            · obtain ⟨y, hy⟩ := (hdm e).2 hcov; exact kjoin_of_right hy
          exact evOf_agree hag' hy
    | prn t =>
      have ht : t ∈ (replay l).S.tombs := hok
      exact ⟨fun e => by simp only [stepI, prune]; exact hdom e,
        fun ev hag => by simp only [stepI]; exact Reach.prune (hreach ev hag) ht⟩
    | rot i =>
      exact ⟨fun e => by simp only [stepI]; exact hdom e,
        fun ev hag => by simp only [stepI]; exact hreach ev hag⟩

end StoreLayer

/-! ## The corrected rule: no dot ever names two writes -/

section CleanRule
variable {Rec : Type} [Inhabited Rec]

/-- Some unit of some folder or saved copy, or something shown, names write
`x` under dot `d`. Everything any replica anywhere knows is in here. -/
def InPool (w : World Rec) (d : Dot Nat) (x : W Rec) : Prop :=
  (∃ p f, w.fs p = some f ∧ InL f.units d x) ∨ (∃ l, w.bk l ∧ InL l d x) ∨ w.X d x

/-- A process runs at path `p` as device `a` with counter `c`. -/
def Runs (w : World Rec) (p a c : Nat) : Prop :=
  ∃ f r, w.fs p = some f ∧ f.run = some r ∧ r.img.dev = a ∧ r.img.cnt = c

/-- The invariant of `cleanRule`. `front`: a running device's next dot
exists nowhere. `cl_front`, `cl_run`, `cl_one`: a clean marker for `a` means
nobody runs as `a`, no dot of `a` at or above the marker's counter exists,
and it is the only clean marker for `a`. -/
structure Clean (w : World Rec) : Prop where
  uniq : ∀ d x y, InPool w d x → InPool w d y → x = y
  ids : ∀ d x, InPool w d x → d.dev < w.fresh
  front : ∀ p a c, Runs w p a c → ∀ d x, InPool w d x → d.dev = a → d.n < c
  single : ∀ p q a c c', Runs w p a c → Runs w q a c' → p = q
  run_lt : ∀ p a c, Runs w p a c → a < w.fresh
  mk_lt : ∀ p m, w.mks p = some m → m.dev < w.fresh
  cl_front : ∀ p m, w.mks p = some m → m.clean = true →
    ∀ d x, InPool w d x → d.dev = m.dev → d.n < m.cnt
  cl_run : ∀ p m, w.mks p = some m → m.clean = true → ∀ q c, ¬ Runs w q m.dev c
  cl_one : ∀ p q m m', w.mks p = some m → m.clean = true → w.mks q = some m' →
    m'.clean = true → m.dev = m'.dev → p = q
  ex : ∀ b m, w.E b m → (∀ d x, m d = some x → w.X d x) ∧ Dom m b.V ∧
    ∀ ev, Agrees ev m → Reach ev b

theorem pool_upd_sub {w w' : World Rec} {p : Nat} {g : Folder Rec}
    (hfs : w'.fs = Function.update w.fs p (some g)) (hbk : w'.bk = w.bk) (hX : w'.X = w.X)
    (hg : ∀ d x, InL g.units d x → InPool w d x) : ∀ d x, InPool w' d x → InPool w d x := by
  rintro d x (⟨q, f, hq, hi⟩ | ⟨l, hl, hi⟩ | hx)
  · rw [hfs] at hq
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
    · exact hg d x hi
    · exact Or.inl ⟨q, f, hq, hi⟩
  · rw [hbk] at hl; exact Or.inr (Or.inl ⟨l, hl, hi⟩)
  · rw [hX] at hx; exact Or.inr (Or.inr hx)

theorem runs_upd_sub {w w' : World Rec} {p : Nat} {g : Folder Rec}
    (hfs : w'.fs = Function.update w.fs p (some g))
    (hg : ∀ s, g.run = some s → Runs w p s.img.dev s.img.cnt) :
    ∀ q a c, Runs w' q a c → Runs w q a c := by
  rintro q a c ⟨f, r, hq, hr, rfl, rfl⟩
  rw [hfs] at hq
  rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
  · exact hg r hr
  · exact ⟨f, r, hq, hr, rfl, rfl⟩

theorem InL.of_snoc {l : List (U Rec)} {u : U Rec} {d : Dot Nat} {x : W Rec} (h : InL (l ++ [u]) d x) :
    InL l d x ∨ InU u d x := by
  obtain ⟨v, hv, hi⟩ := h
  rcases List.mem_append.1 hv with hv | hv
  · exact Or.inl ⟨v, hv, hi⟩
  · simp at hv; subst hv; exact Or.inr hi

theorem InL.init {i : Nat} {d : Dot Nat} {x : W Rec} : ¬ InL [U.init i] d x := by
  rintro ⟨v, hv, hi⟩; simp at hv; subst hv; exact hi

theorem Clean.zero : Clean (World.zero : World Rec) where
  uniq := by rintro d x y (⟨_, _, h, _⟩ | ⟨_, h, _⟩ | h) <;> simp [World.zero] at h
  ids := by rintro d x (⟨_, _, h, _⟩ | ⟨_, h, _⟩ | h) <;> simp [World.zero] at h
  front := by rintro p a c ⟨_, _, h, _⟩; simp [World.zero] at h
  single := by rintro p q a c c' ⟨_, _, h, _⟩; simp [World.zero] at h
  run_lt := by rintro p a c ⟨_, _, h, _⟩; simp [World.zero] at h
  mk_lt := by intro p m h; simp [World.zero] at h
  cl_front := by intro p m h; simp [World.zero] at h
  cl_run := by intro p m h; simp [World.zero] at h
  cl_one := by intro p q m m' h; simp [World.zero] at h
  ex := by intro b m h; simp [World.zero] at h

/-- Anything that only shrinks the pool and the set of runs keeps `Clean`. -/
theorem Clean.transfer {w w' : World Rec} (hc : Clean w)
    (hP : ∀ d x, InPool w' d x → InPool w d x) (hR : ∀ p a c, Runs w' p a c → Runs w p a c)
    (hM : w'.mks = w.mks) (hE : ∀ b m, w'.E b m → w.E b m) (hX : ∀ d x, w.X d x → w'.X d x)
    (hF : w.fresh ≤ w'.fresh) : Clean w' where
  uniq d x y h1 h2 := hc.uniq d x y (hP d x h1) (hP d y h2)
  ids d x h := Nat.lt_of_lt_of_le (hc.ids d x (hP d x h)) hF
  front p a c hr d x h hd := hc.front p a c (hR p a c hr) d x (hP d x h) hd
  single p q a c c' h1 h2 := hc.single p q a c c' (hR _ _ _ h1) (hR _ _ _ h2)
  run_lt p a c h := Nat.lt_of_lt_of_le (hc.run_lt p a c (hR _ _ _ h)) hF
  mk_lt p m h := Nat.lt_of_lt_of_le (hc.mk_lt p m (by rw [← hM]; exact h)) hF
  cl_front p m h hcl d x hx hd := hc.cl_front p m (by rw [← hM]; exact h) hcl d x (hP d x hx) hd
  cl_run p m h hcl q c hr := hc.cl_run p m (by rw [← hM]; exact h) hcl q c (hR _ _ _ hr)
  cl_one p q m m' h1 hc1 h2 hc2 hd :=
    hc.cl_one p q m m' (by rw [← hM]; exact h1) hc1 (by rw [← hM]; exact h2) hc2 hd
  ex b m h := by
    obtain ⟨h1, h2, h3⟩ := hc.ex b m (hE b m h)
    exact ⟨fun d x hx => hX d x (h1 d x hx), h2, h3⟩

/-- Writing a marker: a non-clean one is always fine; a clean one only for an
id nobody runs as, whose dots are all below its counter, with no other clean
marker. -/
theorem Clean.set_marker {w w' : World Rec} (hc : Clean w) {p : Nat} {m : Mk}
    (hM : w'.mks = Function.update w.mks p (some m)) (hfs : w'.fs = w.fs) (hbk : w'.bk = w.bk)
    (hX : w'.X = w.X) (hE : w'.E = w.E) (hF : w'.fresh = w.fresh) (hlt : m.dev < w.fresh)
    (hcl : m.clean = true → (∀ d x, InPool w d x → d.dev = m.dev → d.n < m.cnt) ∧
      (∀ q c, ¬ Runs w q m.dev c) ∧
      (∀ q m', q ≠ p → w.mks q = some m' → m'.clean = true → m'.dev ≠ m.dev)) : Clean w' := by
  have hP : ∀ d x, InPool w' d x ↔ InPool w d x := by intro d x; unfold InPool; rw [hfs, hbk, hX]
  have hR : ∀ q a c, Runs w' q a c ↔ Runs w q a c := by intro q a c; unfold Runs; rw [hfs]
  refine ⟨fun d x y h1 h2 => hc.uniq d x y ((hP d x).1 h1) ((hP d y).1 h2),
    fun d x h => by rw [hF]; exact hc.ids d x ((hP d x).1 h),
    fun q a c hr d x h hd => hc.front q a c ((hR q a c).1 hr) d x ((hP d x).1 h) hd,
    fun q q' a c c' h1 h2 => hc.single q q' a c c' ((hR _ _ _).1 h1) ((hR _ _ _).1 h2),
    fun q a c h => by rw [hF]; exact hc.run_lt q a c ((hR _ _ _).1 h), ?_, ?_, ?_, ?_, ?_⟩
  · intro q m' h
    rw [hM] at h
    rw [hF]
    rcases upd_some h with ⟨rfl, rfl⟩ | ⟨_, h⟩
    · exact hlt
    · exact hc.mk_lt q m' h
  · intro q m' h hcl' d x hx hd
    rw [hM] at h
    rcases upd_some h with ⟨rfl, rfl⟩ | ⟨_, h⟩
    · exact (hcl hcl').1 d x ((hP d x).1 hx) hd
    · exact hc.cl_front q m' h hcl' d x ((hP d x).1 hx) hd
  · intro q m' h hcl' q' c hr
    rw [hM] at h
    rcases upd_some h with ⟨rfl, rfl⟩ | ⟨_, h⟩
    · exact (hcl hcl').2.1 q' c ((hR _ _ _).1 hr)
    · exact hc.cl_run q m' h hcl' q' c ((hR _ _ _).1 hr)
  · intro q1 q2 m1 m2 h1 hc1 h2 hc2 hd
    rw [hM] at h1 h2
    rcases upd_some h1 with ⟨rfl, rfl⟩ | ⟨hn1, h1'⟩ <;> rcases upd_some h2 with ⟨rfl, rfl⟩ | ⟨hn2, h2'⟩
    · rfl
    · exact absurd hd.symm ((hcl hc1).2.2 q2 m2 hn2 h2' hc2)
    · exact absurd hd ((hcl hc2).2.2 q1 m1 hn1 h1' hc1)
    · exact hc.cl_one q1 q2 m1 m2 h1' hc1 h2' hc2 hd
  · intro b m' h
    rw [hE] at h
    obtain ⟨h1, h2, h3⟩ := hc.ex b m' h
    exact ⟨fun d x hx => by rw [hX]; exact h1 d x hx, h2, h3⟩

/-- A process starts (or continues under a new id) at path `p` as `s`. -/
theorem Clean.add_run {w w' : World Rec} (hc : Clean w) {p : Nat} {g : Folder Rec} {s : Run Rec}
    (hfs : w'.fs = Function.update w.fs p (some g)) (hbk : w'.bk = w.bk) (hX : w'.X = w.X)
    (hE : w'.E = w.E) (hM : w'.mks = w.mks) (hF : w'.fresh = w.fresh)
    (hg : ∀ d x, InL g.units d x → InPool w d x) (hgr : g.run = some s)
    (hfront : ∀ d x, InPool w d x → d.dev = s.img.dev → d.n < s.img.cnt)
    (hsingle : ∀ q c, Runs w q s.img.dev c → q = p)
    (hcl : ∀ q m, w.mks q = some m → m.clean = true → m.dev ≠ s.img.dev)
    (hlt : s.img.dev < w.fresh) : Clean w' := by
  have hP := pool_upd_sub hfs hbk hX hg
  have hR : ∀ q a c, Runs w' q a c → (q = p ∧ a = s.img.dev ∧ c = s.img.cnt) ∨ (q ≠ p ∧ Runs w q a c) := by
    rintro q a c ⟨f, r, hq, hr, rfl, rfl⟩
    rw [hfs] at hq
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨hne, hq⟩
    · rw [hgr] at hr; cases hr; exact Or.inl ⟨rfl, rfl, rfl⟩
    · exact Or.inr ⟨hne, f, r, hq, hr, rfl, rfl⟩
  refine ⟨fun d x y h1 h2 => hc.uniq d x y (hP d x h1) (hP d y h2),
    fun d x h => by rw [hF]; exact hc.ids d x (hP d x h), ?_, ?_, ?_,
    fun q m h => by rw [hF]; exact hc.mk_lt q m (by rw [← hM]; exact h),
    fun q m h hcl' d x hx hd => hc.cl_front q m (by rw [← hM]; exact h) hcl' d x (hP d x hx) hd,
    ?_, fun q1 q2 m1 m2 h1 hc1 h2 hc2 hd =>
      hc.cl_one q1 q2 m1 m2 (by rw [← hM]; exact h1) hc1 (by rw [← hM]; exact h2) hc2 hd, ?_⟩
  · intro q a c hr d x h hd
    rcases hR q a c hr with ⟨_, rfl, rfl⟩ | ⟨_, hr⟩
    · exact hfront d x (hP d x h) hd
    · exact hc.front q a c hr d x (hP d x h) hd
  · intro q1 q2 a c c' h1 h2
    rcases hR _ _ _ h1 with ⟨rfl, rfl, rfl⟩ | ⟨hn1, h1⟩ <;>
      rcases hR _ _ _ h2 with ⟨rfl, ha, rfl⟩ | ⟨hn2, h2⟩
    · rfl
    · exact (hsingle q2 c' h2).symm
    · exact hsingle q1 c (ha ▸ h1)
    · exact hc.single q1 q2 a c c' h1 h2
  · intro q a c hr
    rw [hF]
    rcases hR q a c hr with ⟨_, rfl, rfl⟩ | ⟨_, hr⟩
    · exact hlt
    · exact hc.run_lt q a c hr
  · intro q m h hcl' q' c hr
    rw [hM] at h
    rcases hR q' m.dev c hr with ⟨_, ha, _⟩ | ⟨_, hr⟩
    · exact hcl q m h hcl' ha
    · exact hc.cl_run q m h hcl' q' c hr
  · intro b m h
    rw [hE] at h
    obtain ⟨h1, h2, h3⟩ := hc.ex b m h
    exact ⟨fun d x hx => by rw [hX]; exact h1 d x hx, h2, h3⟩

/-- Showing things: what is shown is already known somewhere. -/
theorem Clean.expose {w w' : World Rec} (hc : Clean w) (hfs : w'.fs = w.fs) (hbk : w'.bk = w.bk)
    (hM : w'.mks = w.mks) (hF : w'.fresh = w.fresh)
    (hX : ∀ d x, w'.X d x → InPool w d x) (hX' : ∀ d x, w.X d x → w'.X d x)
    (hE : ∀ b m, w'.E b m → w.E b m ∨ ((∀ d x, m d = some x → w'.X d x) ∧ Dom m b.V ∧
      ∀ ev, Agrees ev m → Reach ev b)) : Clean w' := by
  have hP : ∀ d x, InPool w' d x → InPool w d x := by
    rintro d x (⟨q, f, hq, hi⟩ | ⟨l, hl, hi⟩ | hx)
    · rw [hfs] at hq; exact Or.inl ⟨q, f, hq, hi⟩
    · rw [hbk] at hl; exact Or.inr (Or.inl ⟨l, hl, hi⟩)
    · exact hX d x hx
  have hR : ∀ q a c, Runs w' q a c → Runs w q a c := by
    intro q a c h; unfold Runs at h ⊢; rw [hfs] at h; exact h
  exact {
    uniq := fun d x y h1 h2 => hc.uniq d x y (hP d x h1) (hP d y h2)
    ids := fun d x h => by rw [hF]; exact hc.ids d x (hP d x h)
    front := fun q a c hr d x h hd => hc.front q a c (hR q a c hr) d x (hP d x h) hd
    single := fun q q' a c c' h1 h2 => hc.single q q' a c c' (hR _ _ _ h1) (hR _ _ _ h2)
    run_lt := fun q a c h => by rw [hF]; exact hc.run_lt q a c (hR _ _ _ h)
    mk_lt := fun q m h => by rw [hF]; exact hc.mk_lt q m (by rw [← hM]; exact h)
    cl_front := fun q m h hcl d x hx hd =>
      hc.cl_front q m (by rw [← hM]; exact h) hcl d x (hP d x hx) hd
    cl_run := fun q m h hcl q' c hr => hc.cl_run q m (by rw [← hM]; exact h) hcl q' c (hR _ _ _ hr)
    cl_one := fun q1 q2 m1 m2 h1 hc1 h2 hc2 hd =>
      hc.cl_one q1 q2 m1 m2 (by rw [← hM]; exact h1) hc1 (by rw [← hM]; exact h2) hc2 hd
    ex := fun b m h => by
      rcases hE b m h with h | h
      · obtain ⟨h1, h2, h3⟩ := hc.ex b m h
        exact ⟨fun d x hx => hX' d x (h1 d x hx), h2, h3⟩
      · exact h }

end CleanRule

section CleanStep
variable {Rec : Type} [Inhabited Rec]

theorem InPool.of_folder {w : World Rec} {p : Nat} {f : Folder Rec} (hf : w.fs p = some f)
    {d : Dot Nat} {x : W Rec} (h : InL f.units d x) : InPool w d x := Or.inl ⟨p, f, hf, h⟩

theorem pool_of_kn {w : World Rec} (hb : Base w) {p : Nat} {f : Folder Rec} {r : Run Rec}
    (hf : w.fs p = some f) (hr : f.run = some r) {d : Dot Nat} {x : W Rec}
    (h : r.img.kn d = some x) : InL f.units d x := by
  rw [((hb.folders p f hf).2.run r hr).img] at h
  exact kn_sub h

/-- A local commit: the new dot is the device's next one, which exists nowhere. -/
theorem Clean.commit_step {w w' : World Rec} (hc : Clean w) {p : Nat} {f : Folder Rec}
    {r : Run Rec} {x0 : W Rec} (hf : w.fs p = some f) (hr : f.run = some r)
    (hfs : w'.fs = Function.update w.fs p (some (appendU f r (.loc ⟨r.img.dev, r.img.cnt⟩ x0))))
    (hbk : w'.bk = w.bk) (hX : w'.X = w.X) (hE : w'.E = w.E) (hM : w'.mks = w.mks)
    (hF : w'.fresh = w.fresh + 1) : Clean w' := by
  have hRun : Runs w p r.img.dev r.img.cnt := ⟨f, r, hf, hr, rfl, rfl⟩
  have hP : ∀ d x, InPool w' d x → (d = ⟨r.img.dev, r.img.cnt⟩ ∧ x = x0) ∨ InPool w d x := by
    rintro d x (⟨q, g, hq, hi⟩ | ⟨l, hl, hi⟩ | hx)
    · rw [hfs] at hq
      rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
      · rcases InL.of_snoc hi with hi | ⟨h1, h2⟩
        · exact Or.inr (InPool.of_folder hf hi)
        · exact Or.inl ⟨h1.symm, h2.symm⟩
      · exact Or.inr (InPool.of_folder hq hi)
    · rw [hbk] at hl; exact Or.inr (Or.inr (Or.inl ⟨l, hl, hi⟩))
    · rw [hX] at hx; exact Or.inr (Or.inr (Or.inr hx))
  have hR : ∀ q a c, Runs w' q a c →
      (q = p ∧ a = r.img.dev ∧ c = r.img.cnt + 1) ∨ (q ≠ p ∧ Runs w q a c) := by
    rintro q a c ⟨g, s, hq, hs, rfl, rfl⟩
    rw [hfs] at hq
    rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨hne, hq⟩
    · simp only [appendU, Option.some.injEq] at hs
      subst hs
      exact Or.inl ⟨rfl, rfl, rfl⟩
    · exact Or.inr ⟨hne, g, s, hq, hs, rfl, rfl⟩
  have hR' : ∀ q a c, Runs w' q a c → ∃ c', Runs w q a c' := by
    intro q a c h
    rcases hR q a c h with ⟨rfl, rfl, _⟩ | ⟨_, h⟩
    · exact ⟨_, hRun⟩
    · exact ⟨c, h⟩
  have hfr := hc.front p _ _ hRun
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro d x y h1 h2
    rcases hP d x h1 with ⟨hd1, hx1⟩ | h1' <;> rcases hP d y h2 with ⟨hd2, hy2⟩ | h2'
    · rw [hx1, hy2]
    · subst hd1; exact absurd (hfr _ y h2' rfl) (Nat.lt_irrefl _)
    · subst hd2; exact absurd (hfr _ x h1' rfl) (Nat.lt_irrefl _)
    · exact hc.uniq d x y h1' h2'
  · intro d x h
    rw [hF]
    rcases hP d x h with ⟨rfl, _⟩ | h
    · exact Nat.lt_succ_of_lt (hc.run_lt p _ _ hRun)
    · exact Nat.lt_succ_of_lt (hc.ids d x h)
  · intro q a c hr d x h hd
    rcases hR q a c hr with ⟨rfl, rfl, rfl⟩ | ⟨hne, hr⟩
    · rcases hP d x h with ⟨rfl, _⟩ | h
      · exact Nat.lt_succ_self _
      · exact Nat.lt_succ_of_lt (hfr d x h hd)
    · rcases hP d x h with ⟨rfl, _⟩ | h
      · exact absurd (hc.single p q a _ c (by rw [← (show r.img.dev = a from hd)]; exact hRun) hr) (Ne.symm hne)
      · exact hc.front q a c hr d x h hd
  · intro q1 q2 a c c' h1 h2
    obtain ⟨_, h1⟩ := hR' _ _ _ h1
    obtain ⟨_, h2⟩ := hR' _ _ _ h2
    exact hc.single q1 q2 a _ _ h1 h2
  · intro q a c h
    rw [hF]
    obtain ⟨_, h⟩ := hR' _ _ _ h
    exact Nat.lt_succ_of_lt (hc.run_lt q a _ h)
  · intro q m h
    rw [hF]
    exact Nat.lt_succ_of_lt (hc.mk_lt q m (by rw [← hM]; exact h))
  · intro q m h hcl d x hx hd
    rw [hM] at h
    rcases hP d x hx with ⟨rfl, _⟩ | hx
    · exact absurd (by rw [← (show r.img.dev = m.dev from hd)]; exact hRun) (hc.cl_run q m h hcl p _)
    · exact hc.cl_front q m h hcl d x hx hd
  · intro q m h hcl q' c hr
    rw [hM] at h
    obtain ⟨_, hr⟩ := hR' _ _ _ hr
    exact hc.cl_run q m h hcl q' _ hr
  · intro q1 q2 m1 m2 h1 hc1 h2 hc2 hd
    rw [hM] at h1 h2
    exact hc.cl_one q1 q2 m1 m2 h1 hc1 h2 hc2 hd
  · intro b m h
    rw [hE] at h
    obtain ⟨h1, h2, h3⟩ := hc.ex b m h
    exact ⟨fun d x hx => by rw [hX]; exact h1 d x hx, h2, h3⟩

theorem Clean.bump {w : World Rec} (hc : Clean w) : Clean { w with fresh := w.fresh + 1 } :=
  hc.transfer (fun _ _ h => h) (fun _ _ _ h => h) rfl (fun _ _ h => h) (fun _ _ h => h) (Nat.le_succ _)

/-- Appending a unit that names no new write keeps `Clean`. -/
theorem Clean.append {w : World Rec} (hc : Clean w) {p : Nat} {f : Folder Rec} {r : Run Rec}
    {u : U Rec} (hf : w.fs p = some f) (hr : f.run = some r)
    (hu : ∀ d x, InU u d x → InPool w d x) (hdev : (stepI r.img u).dev = r.img.dev)
    (hcnt : (stepI r.img u).cnt = r.img.cnt) : Clean (setF w p (appendU f r u)) :=
  hc.transfer
    (pool_upd_sub rfl rfl rfl fun d x h => by
      rcases InL.of_snoc h with h | h
      · exact InPool.of_folder hf h
      · exact hu d x h)
    (runs_upd_sub rfl fun s hs => by
      simp only [appendU, Option.some.injEq] at hs
      subst hs
      exact ⟨f, r, hf, hr, hdev.symm, hcnt.symm⟩)
    rfl (fun _ _ h => h) (fun _ _ h => h) (le_refl _)

/-- `cleanRule` keeps `Clean`, in every step. -/
theorem Clean.step {w w' : World Rec} (hb : Base w) (hc : Clean w) (hs : Step cleanRule w w') :
    Clean w' := by
  cases hs with
  | create =>
    have hP := pool_upd_sub (w' := { w with
        fs := Function.update w.fs w.fresh (some ⟨[.init w.fresh], 1, none, 0⟩),
        fresh := w.fresh + 1 }) rfl rfl rfl fun d x h => absurd h InL.init
    have hR := runs_upd_sub (w' := { w with
        fs := Function.update w.fs w.fresh (some ⟨[.init w.fresh], 1, none, 0⟩),
        fresh := w.fresh + 1 }) rfl fun s hs => by simp at hs
    have c1 := hc.transfer hP hR rfl (fun _ _ h => h) (fun _ _ h => h) (Nat.le_succ _)
    refine c1.set_marker (m := ⟨w.fresh, 0, true⟩) rfl rfl rfl rfl rfl rfl (Nat.lt_succ_self _)
      fun _ => ⟨fun d x hx hd => ?_, fun q c h => ?_, fun q m' _ h _ => ?_⟩
    · have := hc.ids d x (hP d x hx); simp only at hd; omega
    · exact absurd (hc.run_lt q _ c (hR q _ c h)) (Nat.lt_irrefl _)
    · exact Nat.ne_of_lt (hc.mk_lt q m' h)
  | openKeep p f hf hrun hne hrule =>
    obtain ⟨m, hm, hmc, hmd, hmc'⟩ := hrule
    have hlt : (replay f.units).dev < w.fresh := by
      obtain ⟨hp, hF⟩ := hb.folders p f hf
      exact dev_lt_replay (Nat.lt_of_le_of_lt (Nat.zero_le _) hp) hF.ids
    have c1 : Clean { w with
        mks := Function.update w.mks p (some ⟨(replay f.units).dev, (replay f.units).cnt, false⟩) } :=
      hc.set_marker rfl rfl rfl rfl rfl rfl hlt (fun h => by simp at h)
    refine c1.add_run (p := p)
      (g := ⟨f.units, f.units.length, some ⟨replay f.units, (replay f.units).cnt, none⟩, f.sh⟩)
      (s := ⟨replay f.units, (replay f.units).cnt, none⟩)
      rfl rfl rfl rfl rfl rfl (fun d x h => InPool.of_folder hf h) rfl ?_ ?_ ?_ hlt
    · intro d x hx hd
      exact Nat.lt_of_lt_of_le (hc.cl_front p m hm hmc d x hx (hd.trans hmd.symm)) hmc'
    · intro q c hr
      exact (hc.cl_run p m hm hmc q c (by rw [hmd]; exact hr)).elim
    · intro q m' h hc' hd
      rcases upd_some h with ⟨rfl, rfl⟩ | ⟨hne', h⟩
      · simp at hc'
      · exact hne' (hc.cl_one p q m m' hm hmc h hc' (hmd.trans hd.symm)).symm
  | openRot p f hf hrun hne hrule =>
    have c2 : Clean { w with
        mks := Function.update w.mks p (some ⟨w.fresh, 0, false⟩)
        fresh := w.fresh + 1 } :=
      hc.bump.set_marker rfl rfl rfl rfl rfl rfl (Nat.lt_succ_self _) (fun h => by simp at h)
    have hdev : (replay (f.units ++ [.rot w.fresh])).dev = w.fresh := by rw [replay_snoc]; rfl
    refine c2.add_run (p := p)
      (g := ⟨f.units ++ [.rot w.fresh], f.units.length + 1,
        some ⟨replay (f.units ++ [.rot w.fresh]), 0, none⟩, 0⟩)
      (s := ⟨replay (f.units ++ [.rot w.fresh]), 0, none⟩)
      rfl rfl rfl rfl rfl rfl ?_ rfl ?_ ?_ ?_ ?_
    · intro d x h
      rcases InL.of_snoc h with h | h
      · exact InPool.of_folder hf h
      · simp [InU] at h
    · intro d x hx hd
      have h1 := hc.ids d x hx; have h2 := hd.trans hdev; omega
    · intro q c hr
      have h1 := hc.run_lt q _ c hr
      have : (replay (f.units ++ [.rot w.fresh])).dev < w.fresh := h1
      omega
    · intro q m h hcl hd
      rcases upd_some h with ⟨rfl, rfl⟩ | ⟨_, h⟩
      · simp at hcl
      · have h1 := hc.mk_lt q m h; have h2 := hd.trans hdev; omega
    · show (replay (f.units ++ [.rot w.fresh])).dev < w.fresh + 1
      rw [hdev]; exact Nat.lt_succ_self _
  | commit p f r rid put hf hr hV =>
    exact hc.commit_step hf hr rfl rfl rfl rfl rfl rfl
  | recvD p f r b m g hf hr hE h1 h2 =>
    exact hc.append hf hr (fun d x h => Or.inr (Or.inr ((hc.ex b m hE).1 d x h))) rfl rfl
  | recvF p f r b m hf hr hE =>
    exact hc.append hf hr (fun d x h => Or.inr (Or.inr ((hc.ex b m hE).1 d x h))) rfl rfl
  | prune p f r t hf hr ht =>
    exact hc.append hf hr (fun d x h => absurd h id) rfl rfl
  | rotate p f r hf hr hgate =>
    have hdev : (stepI r.img (.rot w.fresh)).dev = w.fresh := rfl
    refine hc.bump.add_run (p := p)
      (g := ⟨f.units ++ [.rot w.fresh], f.dur, some ⟨stepI r.img (.rot w.fresh), 0, r.fl⟩, 0⟩)
      (s := ⟨stepI r.img (.rot w.fresh), 0, r.fl⟩)
      rfl rfl rfl rfl rfl rfl ?_ rfl ?_ ?_ ?_ ?_
    · intro d x h
      rcases InL.of_snoc h with h | h
      · exact InPool.of_folder hf h
      · simp [InU] at h
    · intro d x hx hd
      have h1 := hc.ids d x hx; have h2 := hd.trans hdev; omega
    · intro q c hr
      have h1 := hc.run_lt q _ c hr
      have : (stepI r.img (.rot w.fresh)).dev < w.fresh := h1
      omega
    · intro q m h hcl hd
      have h1 := hc.mk_lt q m h; have h2 := hd.trans hdev; omega
    · show (stepI r.img (.rot w.fresh)).dev < w.fresh + 1
      rw [hdev]; exact Nat.lt_succ_self _
  | send p f r hf hr hgate =>
    have c1 : Clean (setF w p { f with sh := max f.sh r.dmark }) :=
      hc.transfer (pool_upd_sub rfl rfl rfl fun d x h => InPool.of_folder hf h)
        (runs_upd_sub rfl fun s hs => ⟨f, s, hf, hs, rfl, rfl⟩) rfl (fun _ _ h => h)
        (fun _ _ h => h) (le_refl _)
    have hF := (hb.folders p f hf).2
    have hR := hF.run r hr
    have hrep := reach_replay (fun b m h => (hc.ex b m h).2) hF.valid
      (fun d x y h1 h2 => hc.uniq d x y (InPool.of_folder hf h1) (InPool.of_folder hf h2))
    rw [← hR.img] at hrep
    have hin : ∀ d x, r.img.kn d = some x →
        InPool (setF w p { f with sh := max f.sh r.dmark }) d x := fun d x h =>
      InPool.of_folder (p := p) (f := { f with sh := max f.sh r.dmark })
        (by simp [setF]) (pool_of_kn hb hf hr h)
    refine c1.expose rfl rfl rfl rfl ?_ (fun _ _ h => Or.inl h) ?_
    · rintro d x (h | h)
      · exact Or.inr (Or.inr h)
      · exact hin d x h
    · rintro b m (h | ⟨rfl, rfl⟩)
      · exact Or.inl h
      · exact Or.inr ⟨fun d x h => Or.inr h, hrep⟩
  | hello p f r hf hr =>
    have c1 : Clean (setF w p { f with sh := max f.sh r.dmark }) :=
      hc.transfer (pool_upd_sub rfl rfl rfl fun d x h => InPool.of_folder hf h)
        (runs_upd_sub rfl fun s hs => ⟨f, s, hf, hs, rfl, rfl⟩) rfl (fun _ _ h => h)
        (fun _ _ h => h) (le_refl _)
    refine c1.expose rfl rfl rfl rfl ?_ (fun _ _ h => Or.inl h) (fun b m h => Or.inl h)
    rintro d x (h | ⟨h, _⟩)
    · exact Or.inr (Or.inr h)
    · exact InPool.of_folder (p := p) (f := { f with sh := max f.sh r.dmark })
        (by simp [setF]) (pool_of_kn hb hf hr h)
  | fsync p f r hf hr hfl =>
    exact hc.transfer (pool_upd_sub rfl rfl rfl fun d x h => InPool.of_folder hf h)
      (runs_upd_sub rfl fun s hs => by
        simp only [Option.some.injEq] at hs; subst hs; exact ⟨f, r, hf, hr, rfl, rfl⟩)
      rfl (fun _ _ h => h) (fun _ _ h => h) (le_refl _)
  | marker p f r d c hf hr hfl =>
    have c1 : Clean (setF w p { f with run := some { r with fl := some (d, c, true) } }) :=
      hc.transfer (pool_upd_sub rfl rfl rfl fun d x h => InPool.of_folder hf h)
        (runs_upd_sub rfl fun s hs => by
          simp only [Option.some.injEq] at hs; subst hs; exact ⟨f, r, hf, hr, rfl, rfl⟩)
        rfl (fun _ _ h => h) (fun _ _ h => h) (le_refl _)
    exact c1.set_marker rfl rfl rfl rfl rfl rfl
      (((hb.folders p f hf).2.run r hr).fl d c false hfl).1 (fun h => by simp at h)
  | raise p f r d c hf hr hfl =>
    exact hc.transfer (pool_upd_sub rfl rfl rfl fun d x h => InPool.of_folder hf h)
      (runs_upd_sub rfl fun s hs => by
        simp only [Option.some.injEq] at hs; subst hs; exact ⟨f, r, hf, hr, rfl, rfl⟩)
      rfl (fun _ _ h => h) (fun _ _ h => h) (le_refl _)
  | close p f r hf hr hfl hdur =>
    have hRun : Runs w p r.img.dev r.img.cnt := ⟨f, r, hf, hr, rfl, rfl⟩
    have hP1 := pool_upd_sub (w' := setF w p { f with run := none }) rfl rfl rfl
      fun d x h => InPool.of_folder hf h
    have hR1 : ∀ q a c, Runs (setF w p { f with run := none }) q a c → q ≠ p ∧ Runs w q a c := by
      rintro q a c ⟨g, s, hq, hs, rfl, rfl⟩
      rcases upd_some hq with ⟨rfl, rfl⟩ | ⟨hne, hq⟩
      · simp at hs
      · exact ⟨hne, g, s, hq, hs, rfl, rfl⟩
    have c1 := hc.transfer hP1 (fun q a c h => (hR1 q a c h).2) rfl (fun _ _ h => h)
      (fun _ _ h => h) (le_refl _)
    refine c1.set_marker (m := ⟨r.img.dev, r.img.cnt, true⟩) rfl rfl rfl rfl rfl rfl
      (hc.run_lt _ _ _ hRun) fun _ => ⟨fun d x hx hd => hc.front p _ _ hRun d x (hP1 d x hx) hd,
        fun q c h => ?_, fun q m' _ h hcl hd => ?_⟩
    · obtain ⟨hne, h⟩ := hR1 q _ c h
      exact hne (hc.single q p _ c _ h hRun)
    · exact hc.cl_run q m' h hcl p r.img.cnt (by rw [hd]; exact hRun)
  | cut p f k hf hk1 hk2 =>
    exact hc.transfer (pool_upd_sub rfl rfl rfl fun d x h => InPool.of_folder hf h.take)
      (runs_upd_sub rfl fun s hs => by simp at hs) rfl (fun _ _ h => h) (fun _ _ h => h) (le_refl _)
  | copy p f k hf hk =>
    refine hc.transfer ?_ (fun _ _ _ h => h) rfl (fun _ _ h => h) (fun _ _ h => h) (le_refl _)
    rintro d x (h | ⟨l, (hl | rfl), hi⟩ | h)
    · exact Or.inl h
    · exact Or.inr (Or.inl ⟨l, hl, hi⟩)
    · exact InPool.of_folder hf hi.take
    · exact Or.inr (Or.inr h)
  | restore p l hp hrun hl =>
    exact hc.transfer (pool_upd_sub rfl rfl rfl fun d x h => Or.inr (Or.inl ⟨l, hl, h⟩))
      (runs_upd_sub rfl fun s hs => by simp at hs) rfl (fun _ _ h => h) (fun _ _ h => h) (le_refl _)
  | place l hl =>
    exact hc.transfer (pool_upd_sub rfl rfl rfl fun d x h => Or.inr (Or.inl ⟨l, hl, h⟩))
      (runs_upd_sub rfl fun s hs => by simp at hs) rfl (fun _ _ h => h) (fun _ _ h => h)
      (Nat.le_succ _)
  | wipe p =>
    have hfs : ∀ q g, Function.update w.fs p none q = some g → w.fs q = some g := by
      intro q g h
      by_cases hq : q = p
      · subst hq; simp at h
      · rwa [Function.update_of_ne hq] at h
    refine hc.transfer ?_ ?_ rfl (fun _ _ h => h) (fun _ _ h => h) (le_refl _)
    · rintro d x (⟨q, g, hq, hi⟩ | h | h)
      · exact Or.inl ⟨q, g, hfs q g hq, hi⟩
      · exact Or.inr (Or.inl h)
      · exact Or.inr (Or.inr h)
    · rintro q a c ⟨g, s, hq, hs⟩
      exact ⟨g, s, hfs q g hq, hs⟩

theorem WReach.clean {w : World Rec} (h : WReach cleanRule w) : Clean w := by
  induction h with
  | zero => exact Clean.zero
  | step h hs ih => exact ih.step h.base hs

/-! ## Results for the corrected rule -/

/-- With `cleanRule`, a dot never names two different writes anywhere: in
folders, saved copies, or what was shown. -/
theorem no_dot_two_writes {w : World Rec} (h : WReach cleanRule w) {d : Dot Nat} {x y : W Rec}
    (hx : InPool w d x) (hy : InPool w d y) : x = y :=
  h.clean.uniq d x y hx hy

/-- **U1** (corrected form: with `cleanRule`). However power cuts, kills,
copies to other paths or computers, restores of older copies, storage wipes
and syncs interleave, no two different writes are ever shown under one dot. -/
theorem u1_clean {w : World Rec} (h : WReach cleanRule w) {d : Dot Nat} {x y : W Rec}
    (hx : w.X d x) (hy : w.X d y) : x = y :=
  no_dot_two_writes h (Or.inr (Or.inr hx)) (Or.inr (Or.inr hy))

/-- **U3** (corrected form): the open-time rule `cleanRule` never lets a
process continue an id whose next dot exists somewhere (in another folder,
a copy, or at a peer). -/
theorem u3_clean {w : World Rec} (h : WReach cleanRule w) {p a c : Nat} (hr : Runs w p a c)
    {d : Dot Nat} {x : W Rec} (hx : InPool w d x) (hd : d.dev = a) : d.n < c :=
  h.clean.front p a c hr d x hx hd

open Classical in
/-- The history the world defines: each dot's write, wherever it is known. -/
noncomputable def poolEv (w : World Rec) (d : Dot Nat) : Event Nat Rec :=
  if h : ∃ x, InPool w d x then (Classical.choose h).1 else ⟨default, true, vzero⟩

theorem poolEv_eq {w : World Rec} (hc : Clean w) {d : Dot Nat} {x : W Rec} (h : InPool w d x) :
    poolEv w d = x.1 := by
  unfold poolEv
  split
  · rename_i h'
    rw [hc.uniq d _ x (Classical.choose_spec h') h]
  · rename_i h'
    exact absurd ⟨x, h⟩ h'

/-- **The payoff.** With `cleanRule`, in every execution of the whole system
one history `ev` (a function, as `Store.lean` assumes) explains everything:
every write ever shown is `ev` of its dot, and every exposed state and
every running replica is `Reach ev`. So `Reach.vers_eq`, `converge`,
`delta_vers_eq_full`, `no_resurrection`, `concurrent_survives`,
`sync_both_ways` and `rejoin` hold of them. -/
theorem store_assumption_holds {w : World Rec} (h : WReach cleanRule w) :
    ∃ ev : Dot Nat → Event Nat Rec, (∀ d x, w.X d x → ev d = x.1) ∧
      (∀ b m, w.E b m → Reach ev b) ∧
      (∀ p f r, w.fs p = some f → f.run = some r → Reach ev r.img.S) := by
  have hc := h.clean
  have hb := h.base
  refine ⟨poolEv w, fun d x hx => poolEv_eq hc (Or.inr (Or.inr hx)), fun b m hm => ?_,
    fun p f r hf hr => ?_⟩
  · obtain ⟨hX, _, hR⟩ := hc.ex b m hm
    exact hR _ fun d x hx => poolEv_eq hc (Or.inr (Or.inr (hX d x hx)))
  · have hF := (hb.folders p f hf).2
    have hrep := reach_replay (fun b m h => (hc.ex b m h).2) hF.valid
      (fun d x y h1 h2 => hc.uniq d x y (InPool.of_folder hf h1) (InPool.of_folder hf h2))
    rw [((hF.run r hr).img)]
    exact hrep.2 _ fun d x hx => poolEv_eq hc (InPool.of_folder hf (kn_sub hx))

/-- Two states any devices have shown with the same vector hold the same
versions (`converge`, now unconditional). -/
theorem exposed_converge {w : World Rec} (h : WReach cleanRule w) {b1 b2 : State Nat}
    {m1 m2 : KMap Rec} (h1 : w.E b1 m1) (h2 : w.E b2 m2) (hV : b1.V = b2.V) : b1.vers = b2.vers := by
  obtain ⟨ev, _, hE, _⟩ := store_assumption_holds h
  exact converge (hE b1 m1 h1) (hE b2 m2 h2) hV

end CleanStep

/-! ## U5: stamps

A replica never holds two live versions of one record written under one
device id: the later write of a device has seen its earlier ones (its
writer's vector counts them), so it replaced them. Siblings therefore come
from different device ids, and their stamps (`ms`, counter, device id;
`core/src/hlc.rs`) differ in the device part, whatever the clocks did. -/

section Stamps
variable {Rec : Type} [Inhabited Rec]

/-- A write's vector counts exactly the earlier writes of its own device. -/
theorem reach_own_ctx {ev : Dot Nat → Event Nat Rec} {s : State Nat} (h : Reach ev s) :
    ∀ d, cov s.V d → (ev d).ctx d.dev = d.n := by
  induction h with
  | init => intro d hd; exact absurd hd (not_cov_zero d)
  | @commit s i r p _ hev ih =>
    intro d hd
    rcases (cov_update (V := s.V) (i := i) (d := d)).1 hd with hd | rfl
    · exact ih d hd
    · rw [hev]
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

/-- **U5** (what follows without clock assumptions): no replica holds two
live versions of one record from one device id. -/
theorem one_live_per_device {ev : Dot Nat → Event Nat Rec} {s : State Nat} (h : Reach ev s)
    {x y : Dot Nat} (hx : x ∈ s.vers) (hy : y ∈ s.vers) (hr : (ev x).rid = (ev y).rid)
    (hd : x.dev = y.dev) : x = y := by
  have hctx := reach_own_ctx h
  have hlive := h.vers_eq
  rw [hlive] at hx hy
  rcases x with ⟨i, n⟩
  rcases y with ⟨j, k⟩
  simp only at hd
  subst hd
  rcases Nat.lt_trichotomy n k with hnk | rfl | hnk
  · exfalso
    apply hx.2.2 ⟨i, k⟩ hy.1
    refine ⟨hr.symm, ?_⟩
    show n < (ev ⟨i, k⟩).ctx i
    rw [hctx ⟨i, k⟩ hy.1]; exact hnk
  · rfl
  · exfalso
    apply hy.2.2 ⟨i, n⟩ hx.1
    refine ⟨hr, ?_⟩
    show k < (ev ⟨i, n⟩).ctx i
    rw [hctx ⟨i, n⟩ hx.1]; exact hnk

end Stamps

end SyncModel.Identity
