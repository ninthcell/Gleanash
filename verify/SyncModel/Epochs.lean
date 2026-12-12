import Mathlib.Data.Set.Basic
import Mathlib.Data.Set.Image
import Mathlib.Order.Disjoint
import Mathlib.Tactic

/-!
# Key epochs, rekeys, following, rooms and the epoch guard (R2)

A model of device disconnect (`core/src/member/`,
`Replica::set_epoch` / `admissible` / `admissible_tomb` / `screen` in
`core/src/store.rs`) at the level of *which writes a replica holds*.

**Writes.** `W` is the space of possible writes (versions and tombs). A write
has fixed attributes (`World`): its claimed dot `dot`, its claimed epoch
label `lab` (a version's `e`, a tomb's writer-id tag, `id_epoch`), whether it
is a tomb, and two ghosts the guard cannot see: its true author `wauth` and
the time it is made `wtime` (one write per tick of the global clock, so a
write is made at most once). Its content is a set of field pairs `pairs w`
(stamp and value of a field or element); a pair also has a true author and
time (`pauth`, `ptime`). A forged dot is just a write whose `dot` names
another device; a forged label or forged stamp is a write or pair whose
claimed attributes lie; the ghosts do not.

**Epochs.** `E` are epoch ids with fixed numbers (`World.num`, genesis `g`
numbered 0). A rekey `Doc` opens an epoch from `frm`: issuer, listed
members, removed members, `cut` (the issuer's vector, as the set of dots it
covers) and the ghost `base` (the issuer's replica when it issued).

**Devices.** Each device has a current epoch `ep`, a replica (`rep`, `vec`),
the replicas it left behind on following (`old`), and an own-edit log `log`
(pairs it authored). `Mem s f m`: `m` holds epoch `f`'s key (a genesis
member, listed by `f`'s rekey, or admitted to `f`). A *room* `f` joins devices
that are members of `f` and (if honest) currently in `f`: replicas are
exchanged only there; lingering rooms carry documents only, which this
layer does not need. Devices in `World.bad` are the adversary: they write
anything (any dot, any label, stamps under any name), in any room whose key
they hold, never follow the protocol's guard, and keep every old key.

Steps: honest `commit` (label = its epoch number, content = pairs it holds,
its log, new ones of its own, or pairs it carries from a replica it left
behind: `carryP`); adversary `bmake`; `sync` in a room
(the honest receiver runs the guard, `Adm`, and refuses the whole sending
if one write fails it; a write is added only if its dot is new to the
receiver); `issue` (fresh epoch, the issuer's replica becomes the base; the
issuer must hold the base of its own epoch, "settled"); `follow` (fresh
empty replica in an epoch that lists or admitted the device, the old
replica kept aside); `admit` (a member of an epoch admits a member of the
previous epoch the rekey did not remove); `pair` (a new device joins the
introducer's epoch); and `forward` (a member sends a replica it left behind
to a device, which takes it into the epoch it is in), allowed by a rule `fwd`.
The sender may be in any epoch: besides a bug or an old backup (the case the
guard exists for), this is a device that kept the replica of an epoch it left
and hands it to who is there now, or takes it back itself on returning.

Results:
- `r2_exclusion` (**R2**, no forwarding): every write of a removed device
  that any member's replica in the removal's epoch or a later epoch of that
  branch holds is in the rekey's base, so it was made before the rekey and
  its dot is under the cut; every field pair a removed device authored there
  is a pair of the base or was made before the rekey (a carried pair).
- `r2_guard` (**R2** with forwarding): the same "made before the cut, dot
  under the cut", and every removed device's pair there predates the cut,
  under three explicit hypotheses — (HB) forwarded replicas come from an
  epoch on the receiver's path; (HL) if epoch-0 replicas take every tomb
  (the code: `lax0`), removed devices' labels are not above the removal's
  epoch; (HC) no write made after the rekey carries a dot its cut covers.
- `Cex.forged_tag`, `Cex.sibling`, `Cex.dot_under_cut`: each hypothesis is
  needed (reachable runs in which a member of the new epoch holds a write
  or pair the removed device made after the cut).
- `Cex.delivered_lost`, `Cex.delivered_carried`: a write a
  remaining member received and the issuer did not is in no replica of the
  new branch after following, and a carry commit brings its pair back.
  The code carries what a vector checkpoint 10 minutes before the rekey's
  `at` covers; the model's clock is global, so "held 10 minutes before" is
  "held at the issue" (`Doc.held`), and clock skew below 10 minutes stays an
  assumption outside the model.
- `never_screened` (for R4): honest members in one epoch never
  refuse each other's data — provided epoch-0 replicas screen tomb tags like
  every other epoch (`¬ lax0`). `Cex.screened_base`: with the code's rule
  a tomb with a forged tag ≥ 2 planted in an epoch-0 replica before the first
  rekey sits in the base, and every follower's guard refuses the issuer.
-/

set_option linter.unusedSectionVars false
set_option linter.unusedVariables false

namespace SyncModel.Epochs

/-- A rekey document (`member::Rekey`) with its ghost `base`, the ghost `held`
(every device's replica at the moment of issue: what a follower may carry)
and issue time. -/
structure Doc (M W E D : Type) where
  frm : E
  issuer : M
  listed : Set M
  removed : Set M
  cut : Set D
  base : Set W
  held : M → Set W
  time : Nat

/-- The whole system: the documents issued so far and every device. -/
structure Sys (M W E D P : Type) where
  doc : E → Option (Doc M W E D)
  ep : M → E
  rep : M → Set W
  vec : M → Set D
  old : M → Set (E × W)
  adm : E → Set M
  log : M → Set P
  clock : Nat

/-- The fixed part: epoch numbers, initial members, the adversary, and the
attributes of every possible write and field pair. -/
structure World (M W E D P : Type) where
  g : E
  num : E → Nat
  num_g : num g = 0
  m0 : Set M
  bad : Set M
  dot : W → D
  lab : W → Nat
  tomb : W → Prop
  wauth : W → M
  wtime : W → Nat
  pairs : W → Set P
  pauth : P → M
  ptime : P → Nat
  tomb_pairs : ∀ w, tomb w → pairs w = ∅
  pairs_time : ∀ w, ∀ p ∈ pairs w, ptime p ≤ wtime w
  /-- The code's rule: replicas in epoch 0 take every tomb (`admissible_tomb`). -/
  lax0 : Prop

section Defs
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E] (Ω : World M W E D P)

/-- `m` holds the key of epoch `f`. -/
def Mem (s : Sys M W E D P) (f : E) (m : M) : Prop :=
  (f = Ω.g ∧ m ∈ Ω.m0) ∨ (∃ d, s.doc f = some d ∧ m ∈ d.listed) ∨ m ∈ s.adm f

/-- `a` is `f` or an earlier epoch on `f`'s path. -/
inductive Under {M W E D : Type} (doc : E → Option (Doc M W E D)) (a : E) : E → Prop
  | refl : Under doc a a
  | step {f : E} {d : Doc M W E D} : doc f = some d → Under doc a d.frm → Under doc a f

/-- The epoch guard of a replica in epoch `f` (`admissible`, `admissible_tomb`):
the current label, or an earlier label whose dot the cut closing that epoch
on `f`'s path covers; with `lax0`, epoch-0 replicas also take every tomb. -/
def Adm (s : Sys M W E D P) (f : E) (w : W) : Prop :=
  (Ω.lax0 ∧ Ω.tomb w ∧ Ω.num f = 0) ∨ Ω.lab w = Ω.num f ∨
  (Ω.lab w < Ω.num f ∧ ∃ c d, Under s.doc c f ∧ s.doc c = some d ∧ Ω.num d.frm = Ω.lab w ∧
    Ω.dot w ∈ d.cut)

def heldP (s : Sys M W E D P) (m : M) : Set P := {p | ∃ w ∈ s.rep m, p ∈ Ω.pairs w}

/-- Pairs `m` creates in a write made now. -/
def newP (s : Sys M W E D P) (m : M) : Set P := {p | Ω.pauth p = m ∧ Ω.ptime p = s.clock}

/-- Pairs `m` may carry into its epoch (`carry::adopt`): pairs of a
write `w` of a replica `m` left behind in epoch `o` that `m` already held when
the first rekey `d` of its current path that is not on `o`'s path was issued
(`d.frm` is on `o`'s path, `d`'s epoch is not). The code reads "held then" off
a vector checkpoint taken before that rekey's `at` minus 10 minutes; with the
global clock of the model that is the ghost `d.held m`. -/
def carryP (s : Sys M W E D P) (m : M) : Set P :=
  {p | ∃ o w c d, (o, w) ∈ s.old m ∧ p ∈ Ω.pairs w ∧ Under s.doc c (s.ep m) ∧ s.doc c = some d ∧
    ¬ Under s.doc c o ∧ Under s.doc d.frm o ∧ w ∈ d.held m}

/-- `a` can be in room `f`: it holds `f`'s key, and an honest device is in `f`. -/
def Room (s : Sys M W E D P) (f : E) (a : M) : Prop := (f = s.ep a ∨ a ∈ Ω.bad) ∧ Mem Ω s f a

def init : Sys M W E D P :=
  ⟨fun _ => none, fun _ => Ω.g, fun _ => ∅, fun _ => ∅, fun _ => ∅, fun _ => ∅, fun _ => ∅, 0⟩

/-- `m` makes write `w` (a commit, or the adversary's anything). -/
def mk (s : Sys M W E D P) (m : M) (w : W) : Sys M W E D P :=
  { s with
    rep := Function.update s.rep m (insert w (s.rep m))
    vec := Function.update s.vec m (insert (Ω.dot w) (s.vec m))
    log := Function.update s.log m (s.log m ∪ {p | p ∈ Ω.pairs w ∧ p ∈ newP Ω s m})
    clock := s.clock + 1 }

/-- `a` takes in `S` with sender vector `Vs` (`join`: only dots it has not seen). -/
def recv (s : Sys M W E D P) (a : M) (S : Set W) (Vs : Set D) : Sys M W E D P :=
  { s with
    rep := Function.update s.rep a (s.rep a ∪ {w | w ∈ S ∧ Ω.dot w ∉ s.vec a})
    vec := Function.update s.vec a (s.vec a ∪ Vs ∪ Ω.dot '' S) }

end Defs

def issueS {M W E D P : Type} [DecidableEq M] [DecidableEq E] (s : Sys M W E D P) (i : M) (e : E)
    (L R : Set M) : Sys M W E D P :=
  { s with
    doc := Function.update s.doc e (some ⟨s.ep i, i, L, R, s.vec i, s.rep i, s.rep, s.clock⟩)
    ep := Function.update s.ep i e
    clock := s.clock + 1 }

def followS {M W E D P : Type} [DecidableEq M] [DecidableEq E] (s : Sys M W E D P) (m : M) (f : E) :
    Sys M W E D P :=
  { s with
    ep := Function.update s.ep m f
    rep := Function.update s.rep m ∅
    vec := Function.update s.vec m ∅
    old := Function.update s.old m (s.old m ∪ {x | x.1 = s.ep m ∧ x.2 ∈ s.rep m}) }

def admitS {M W E D P : Type} [DecidableEq M] [DecidableEq E] (s : Sys M W E D P) (f : E) (p : M) :
    Sys M W E D P :=
  { s with adm := Function.update s.adm f (insert p (s.adm f)) }

def pairS {M W E D P : Type} [DecidableEq M] [DecidableEq E] (s : Sys M W E D P) (i p : M) :
    Sys M W E D P :=
  { s with
    ep := Function.update s.ep p (s.ep i)
    rep := Function.update s.rep p ∅
    vec := Function.update s.vec p ∅
    adm := Function.update s.adm (s.ep i) (insert p (s.adm (s.ep i))) }

section Steps
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E] (Ω : World M W E D P)

/-- One step. `fwd s y o`: device `y` may be sent a replica left behind in
epoch `o` (by whoever left it, in whatever epoch that device is now). -/
inductive Step (fwd : Sys M W E D P → M → E → Prop) : Sys M W E D P → Sys M W E D P → Prop
  | commit {s : Sys M W E D P} {m : M} {w : W} :
      m ∉ Ω.bad → Mem Ω s (s.ep m) m → Ω.wauth w = m → Ω.wtime w = s.clock →
      Ω.lab w = Ω.num (s.ep m) → Ω.dot w ∉ s.vec m →
      Ω.pairs w ⊆ heldP Ω s m ∪ s.log m ∪ newP Ω s m ∪ carryP Ω s m → Step fwd s (mk Ω s m w)
  | bmake {s : Sys M W E D P} {m : M} {w : W} :
      m ∈ Ω.bad → Mem Ω s (s.ep m) m → Ω.wauth w = m → Ω.wtime w = s.clock →
      Ω.pairs w ⊆ heldP Ω s m ∪ newP Ω s m → Step fwd s (mk Ω s m w)
  | sync {s : Sys M W E D P} {a b : M} {f : E} {S : Set W} {Vs : Set D} :
      Room Ω s f a → Room Ω s f b → S ⊆ s.rep b →
      (a ∉ Ω.bad → ∀ w ∈ S, Adm Ω s f w) → Step fwd s (recv Ω s a S Vs)
  | issue {s : Sys M W E D P} {i : M} {e : E} {L R : Set M} :
      i ∉ Ω.bad → s.doc e = none → e ≠ Ω.g → Ω.num e = Ω.num (s.ep i) + 1 →
      i ∈ L → (∀ x ∈ L, Mem Ω s (s.ep i) x) → (∀ x ∈ R, Mem Ω s (s.ep i) x) → Disjoint L R →
      (∀ d, s.doc (s.ep i) = some d → d.cut ⊆ s.vec i) → Step fwd s (issueS s i e L R)
  | follow {s : Sys M W E D P} {m : M} {f : E} {d : Doc M W E D} :
      s.doc f = some d → Mem Ω s f m → Step fwd s (followS s m f)
  | admit {s : Sys M W E D P} {i p : M} {d : Doc M W E D} :
      i ∉ Ω.bad → Mem Ω s (s.ep i) i → s.doc (s.ep i) = some d → Mem Ω s d.frm p →
      p ∉ d.removed → Step fwd s (admitS s (s.ep i) p)
  | pair {s : Sys M W E D P} {i p : M} :
      i ∉ Ω.bad → p ∉ Ω.bad → Mem Ω s (s.ep i) i → (∀ f, ¬ Mem Ω s f p) →
      Step fwd s (pairS s i p)
  | forward {s : Sys M W E D P} {x y : M} {o : E} {S : Set W} {Vs : Set D} :
      x ∉ Ω.bad → y ∉ Ω.bad → S ⊆ {w | (o, w) ∈ s.old x} → fwd s y o →
      (∀ w ∈ S, Adm Ω s (s.ep y) w) → Step fwd s (recv Ω s y S Vs)

inductive Reach (fwd : Sys M W E D P → M → E → Prop) : Sys M W E D P → Prop
  | init : Reach fwd (init Ω)
  | step {s s' : Sys M W E D P} : Reach fwd s → Step Ω fwd s s' → Reach fwd s'

end Steps

/-! ## Paths of epochs -/

section Paths
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E]

theorem Under.trans {s : Sys M W E D P} {a b c : E} (h1 : Under s.doc a b) (h2 : Under s.doc b c) :
    Under s.doc a c := by
  induction h2 with
  | refl => exact h1
  | step hd _ ih => exact Under.step hd ih

theorem Under.back {s : Sys M W E D P} {c f : E} {d : Doc M W E D} (h : Under s.doc c f) (hne : c ≠ f)
    (hd : s.doc f = some d) : Under s.doc c d.frm := by
  cases h with
  | refl => exact absurd rfl hne
  | step hd' h' => rw [hd] at hd'; cases hd'; exact h'

theorem Under.of_none {s : Sys M W E D P} {a f : E} (h : Under s.doc a f) (hn : s.doc f = none) :
    a = f := by
  cases h with
  | refl => rfl
  | step hd _ => rw [hn] at hd; cases hd

/-- Two epochs on one path are comparable. -/
theorem Under.total {s : Sys M W E D P} {a b f : E} (ha : Under s.doc a f) (hb : Under s.doc b f) :
    Under s.doc a b ∨ Under s.doc b a := by
  induction ha generalizing b with
  | refl => exact Or.inr hb
  | @step f d hd ha' ih =>
    cases hb with
    | refl => exact Or.inl (Under.step hd ha')
    | step hd' hb' => rw [hd] at hd'; cases hd'; exact ih hb'

theorem Under.mono {s s' : Sys M W E D P} (hdoc : ∀ f d, s.doc f = some d → s'.doc f = some d)
    {a f : E} (h : Under s.doc a f) : Under s'.doc a f := by
  induction h with
  | refl => exact Under.refl
  | step hd _ ih => exact Under.step (hdoc _ _ hd) ih

variable (Ω : World M W E D P)

theorem Under.num_le {s : Sys M W E D P}
    (hn : ∀ f d, s.doc f = some d → Ω.num f = Ω.num d.frm + 1) {a f : E} (h : Under s.doc a f) :
    Ω.num a ≤ Ω.num f := by
  induction h with
  | refl => exact le_refl _
  | step hd _ ih => rw [hn _ _ hd]; omega

theorem Under.eq_of_num {s : Sys M W E D P}
    (hn : ∀ f d, s.doc f = some d → Ω.num f = Ω.num d.frm + 1) {a f : E} (h : Under s.doc a f)
    (hle : Ω.num f ≤ Ω.num a) : a = f := by
  cases h with
  | refl => rfl
  | step hd h' =>
    have := Under.num_le Ω hn h'
    rw [hn _ _ hd] at hle; omega

end Paths

/-! ## Facts of every reachable state -/

section Amb
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E] (Ω : World M W E D P)

structure Amb (s : Sys M W E D P) : Prop where
  g_none : s.doc Ω.g = none
  ep_ok : ∀ m, s.ep m = Ω.g ∨ s.doc (s.ep m) ≠ none
  old_ok : ∀ m o w, (o, w) ∈ s.old m → o = Ω.g ∨ s.doc o ≠ none
  frm_ok : ∀ f d, s.doc f = some d → (d.frm = Ω.g ∨ s.doc d.frm ≠ none) ∧ f ≠ Ω.g
  num_ok : ∀ f d, s.doc f = some d → Ω.num f = Ω.num d.frm + 1
  at_mem : ∀ m, Mem Ω s (s.ep m) m ∨ s.ep m = Ω.g
  adm_new : ∀ f, s.doc f = none → f ≠ Ω.g → s.adm f = ∅
  rep_time : ∀ m, ∀ w ∈ s.rep m, Ω.wtime w < s.clock
  rep_vec : ∀ m, ∀ w ∈ s.rep m, Ω.dot w ∈ s.vec m
  log_ok : ∀ m, ∀ p ∈ s.log m, Ω.pauth p = m ∧ Ω.ptime p < s.clock
  doc_time : ∀ f d, s.doc f = some d → d.time < s.clock
  doc_base : ∀ f d, s.doc f = some d → ∀ w ∈ d.base, Ω.wtime w < d.time ∧ Ω.dot w ∈ d.cut
  doc_mem : ∀ f d, s.doc f = some d →
    (∀ x ∈ d.listed, Mem Ω s d.frm x) ∧ (∀ x ∈ d.removed, Mem Ω s d.frm x) ∧ Disjoint d.listed d.removed
  cut_mono : ∀ f d, s.doc f = some d → ∀ c dc, Under s.doc c d.frm → s.doc c = some dc →
    dc.cut ⊆ d.cut
  lab_ok : ∀ m, m ∉ Ω.bad → ∀ w ∈ s.rep m, Ω.lab w ≤ Ω.num (s.ep m) ∨ (Ω.lax0 ∧ Ω.tomb w)
  lab_old : ∀ m, m ∉ Ω.bad → ∀ o w, (o, w) ∈ s.old m → Ω.lab w ≤ Ω.num o ∨ (Ω.lax0 ∧ Ω.tomb w)
  old_time : ∀ m o w, (o, w) ∈ s.old m → Ω.wtime w < s.clock
  doc_held : ∀ f d, s.doc f = some d → ∀ x, ∀ w ∈ d.held x, Ω.wtime w < d.time
  frm_time : ∀ f d, s.doc f = some d → ∀ dc, s.doc d.frm = some dc → dc.time < d.time

variable {Ω}

/-- Rekeys along a path were issued in order. -/
theorem Under.time_le {s : Sys M W E D P} (ha : Amb Ω s) {c f : E} {dc df : Doc M W E D}
    (h : Under s.doc c f) (hc : s.doc c = some dc) (hf : s.doc f = some df) : dc.time ≤ df.time := by
  induction h generalizing df with
  | refl => rw [hc] at hf; cases hf; exact le_refl _
  | @step f d hd h' ih =>
    rw [hd] at hf; cases hf
    cases h2 : s.doc d.frm with
    | none => rw [Under.of_none h' h2, h2] at hc; cases hc
    | some d1 => exact le_of_lt (lt_of_le_of_lt (ih h2) (ha.frm_time _ _ hd _ h2))

theorem Mem.mono {s s' : Sys M W E D P} (hdoc : ∀ f d, s.doc f = some d → s'.doc f = some d)
    (hadm : ∀ f, s.adm f ⊆ s'.adm f) {f : E} {m : M} (h : Mem Ω s f m) : Mem Ω s' f m := by
  rcases h with h | ⟨d, hd, hm⟩ | h
  · exact Or.inl h
  · exact Or.inr (Or.inl ⟨d, hdoc _ _ hd, hm⟩)
  · exact Or.inr (Or.inr (hadm f h))

theorem Adm.mono {s s' : Sys M W E D P} (hdoc : ∀ f d, s.doc f = some d → s'.doc f = some d)
    {f : E} {w : W} (h : Adm Ω s f w) : Adm Ω s' f w := by
  rcases h with h | h | ⟨hl, c, d, hc, hd, hn, hw⟩
  · exact Or.inl h
  · exact Or.inr (Or.inl h)
  · exact Or.inr (Or.inr ⟨hl, c, d, Under.mono hdoc hc, hdoc _ _ hd, hn, hw⟩)

theorem Adm.lab {s : Sys M W E D P} {f : E} {w : W} (h : Adm Ω s f w) :
    Ω.lab w ≤ Ω.num f ∨ (Ω.lax0 ∧ Ω.tomb w) := by
  rcases h with ⟨h1, h2, _⟩ | h | ⟨h, _⟩
  · exact Or.inr ⟨h1, h2⟩
  · exact Or.inl (le_of_eq h)
  · exact Or.inl (le_of_lt h)

/-- After an issue, the new epoch hangs below the issuer's epoch and nothing else changes. -/
theorem under_issue {s : Sys M W E D P} (ha : Amb Ω s) {i : M} {e : E} {L R : Set M}
    (hn : s.doc e = none) (heg : e ≠ Ω.g) {c f : E} :
    Under (issueS s i e L R).doc c f ↔ Under s.doc c f ∨ (f = e ∧ (c = e ∨ Under s.doc c (s.ep i))) := by
  have hfrm : ∀ f d, s.doc f = some d → d.frm ≠ e := by
    intro f d hd heq
    rcases (ha.frm_ok f d hd).1 with h | h
    · exact heg (heq ▸ h)
    · exact h (heq ▸ hn)
  have hep : s.ep i ≠ e := by
    intro heq; rcases ha.ep_ok i with h | h
    · exact heg (heq ▸ h)
    · exact h (heq ▸ hn)
  have hdoc : ∀ f d, s.doc f = some d → (issueS s i e L R).doc f = some d := by
    intro f d hd
    have : f ≠ e := fun h => by rw [h, hn] at hd; cases hd
    simp [issueS, Function.update_of_ne this, hd]
  constructor
  · intro h
    induction h with
    | refl => exact Or.inl Under.refl
    | @step f d hd _ ih =>
      by_cases hfe : f = e
      · subst hfe
        simp only [issueS, Function.update_self, Option.some.injEq] at hd
        subst hd
        rcases ih with h | ⟨h, _⟩
        · exact Or.inr ⟨rfl, Or.inr h⟩
        · exact absurd h hep
      · have hd' : s.doc f = some d := by simpa [issueS, Function.update_of_ne hfe] using hd
        rcases ih with h | ⟨h, _⟩
        · exact Or.inl (Under.step hd' h)
        · exact absurd h (hfrm _ _ hd')
  · rintro (h | ⟨rfl, rfl | h⟩)
    · exact Under.mono hdoc h
    · exact Under.refl
    · exact Under.step (d := ⟨s.ep i, i, L, R, s.vec i, s.rep i, s.rep, s.clock⟩) (by simp [issueS]) (Under.mono hdoc h)

theorem Under.not_from_new {s : Sys M W E D P} {e f : E} (hn : s.doc e = none)
    (hfrm : ∀ f d, s.doc f = some d → d.frm ≠ e) (h : Under s.doc e f) : f = e := by
  induction h with
  | refl => rfl
  | step hd _ ih => exact absurd ih (hfrm _ _ hd)

theorem amb_init : Amb Ω (init Ω) where
  g_none := rfl
  ep_ok := fun (_ : M) => Or.inl rfl
  old_ok := fun _ _ _ h => absurd h (Set.notMem_empty _)
  frm_ok := fun _ _ h => by cases h
  num_ok := fun _ _ h => by cases h
  at_mem := fun _ => Or.inr rfl
  adm_new := fun _ _ _ => rfl
  rep_time := fun _ _ h => absurd h (Set.notMem_empty _)
  rep_vec := fun _ _ h => absurd h (Set.notMem_empty _)
  log_ok := fun _ _ h => absurd h (Set.notMem_empty _)
  doc_time := fun _ _ h => by cases h
  doc_base := fun _ _ h => by cases h
  doc_mem := fun _ _ h => by cases h
  cut_mono := fun _ _ h => by cases h
  lab_ok := fun _ _ _ h => absurd h (Set.notMem_empty _)
  lab_old := fun _ _ _ _ h => absurd h (Set.notMem_empty _)
  old_time := fun _ _ _ h => absurd h (Set.notMem_empty _)
  doc_held := fun _ _ h => by cases h
  frm_time := fun _ _ h => by cases h

/-- Documents never change once issued, admissions only grow. -/
theorem Step.doc_mono {fwd : Sys M W E D P → M → E → Prop} {s s' : Sys M W E D P}
    (ha : Amb Ω s) (h : Step Ω fwd s s') : ∀ f d, s.doc f = some d → s'.doc f = some d := by
  intro f d hd
  cases h with
  | @issue i e L R _ hn =>
    have : f ≠ e := fun h => by rw [h, hn] at hd; cases hd
    simp [issueS, Function.update_of_ne this, hd]
  | _ => first | exact hd | (simp [mk, recv, followS, admitS, pairS]; exact hd)

theorem Step.adm_mono {fwd : Sys M W E D P → M → E → Prop} {s s' : Sys M W E D P}
    (h : Step Ω fwd s s') : ∀ f, s.adm f ⊆ s'.adm f := by
  intro f x hx
  cases h with
  | @admit i p =>
    by_cases hf : f = s.ep i
    · subst hf; simp [admitS, Function.update_self]; exact Or.inr hx
    · simpa [admitS, Function.update_of_ne hf] using hx
  | @pair i p =>
    by_cases hf : f = s.ep i
    · subst hf; simp [pairS, Function.update_self]; exact Or.inr hx
    · simpa [pairS, Function.update_of_ne hf] using hx
  | _ => first | exact hx | (simp [mk, recv, followS, issueS]; exact hx)

theorem Step.mem_mono {fwd : Sys M W E D P → M → E → Prop} {s s' : Sys M W E D P}
    (ha : Amb Ω s) (h : Step Ω fwd s s') {f : E} {m : M} (hm : Mem Ω s f m) : Mem Ω s' f m :=
  Mem.mono (h.doc_mono ha) h.adm_mono hm

theorem Step.clock_mono {fwd : Sys M W E D P → M → E → Prop} {s s' : Sys M W E D P}
    (h : Step Ω fwd s s') : s.clock ≤ s'.clock := by
  cases h <;> simp [mk, recv, issueS, followS, admitS, pairS]

theorem Step.amb {fwd : Sys M W E D P → M → E → Prop} {s s' : Sys M W E D P} (ha : Amb Ω s)
    (h : Step Ω fwd s s') : Amb Ω s' := by
  have hdoc := h.doc_mono ha
  have hmem : ∀ {f m}, Mem Ω s f m → Mem Ω s' f m := fun hm => h.mem_mono ha hm
  have hclk := h.clock_mono
  cases h with
  | @commit m w hb hm hwa hwt hlab hdot hpairs =>
    refine ⟨ha.g_none, ha.ep_ok, ha.old_ok, ha.frm_ok, ha.num_ok, ?_, ha.adm_new, ?_, ?_, ?_,
      fun f d hd => Nat.lt_succ_of_lt (ha.doc_time f d hd), ha.doc_base,
      fun f d hd => ?_, ha.cut_mono, ?_, ha.lab_old,
      fun x o w' h => lt_of_lt_of_le (ha.old_time x o w' h) hclk, ha.doc_held, ha.frm_time⟩
    · intro x; rcases ha.at_mem x with h | h
      · exact Or.inl (hmem h)
      · exact Or.inr h
    · intro x w' hw'
      by_cases hx : x = m
      · subst hx; simp only [mk, Function.update_self, Set.mem_insert_iff] at hw'
        rcases hw' with rfl | hw'
        · simp [mk, hwt]
        · simp only [mk]; have := ha.rep_time x w' hw'; omega
      · simp only [mk, Function.update_of_ne hx] at hw'; simp only [mk]
        have := ha.rep_time x w' hw'; omega
    · intro x w' hw'
      by_cases hx : x = m
      · subst hx; simp only [mk, Function.update_self, Set.mem_insert_iff] at hw' ⊢
        rcases hw' with rfl | hw'
        · exact Or.inl rfl
        · exact Or.inr (ha.rep_vec x w' hw')
      · simp only [mk, Function.update_of_ne hx] at hw' ⊢; exact ha.rep_vec x w' hw'
    · intro x p hp
      by_cases hx : x = m
      · subst hx; simp only [mk, Function.update_self, Set.mem_union, Set.mem_ofPred_eq, newP] at hp
        rcases hp with hp | ⟨_, h1, h2⟩
        · have := ha.log_ok x p hp; exact ⟨this.1, by simp only [mk]; omega⟩
        · exact ⟨h1, by simp only [mk]; omega⟩
      · simp only [mk, Function.update_of_ne hx] at hp
        have := ha.log_ok x p hp; exact ⟨this.1, by simp only [mk]; omega⟩
    · obtain ⟨h1, h2, h3⟩ := ha.doc_mem f d hd
      exact ⟨fun x hx => hmem (h1 x hx), fun x hx => hmem (h2 x hx), h3⟩
    · intro x hxb w' hw'
      by_cases hx : x = m
      · subst hx; simp only [mk, Function.update_self, Set.mem_insert_iff] at hw' ⊢
        rcases hw' with rfl | hw'
        · exact Or.inl (le_of_eq hlab)
        · exact ha.lab_ok x hxb w' hw'
      · simp only [mk, Function.update_of_ne hx] at hw' ⊢; exact ha.lab_ok x hxb w' hw'
  | @bmake m w hb hm hwa hwt hpairs =>
    refine ⟨ha.g_none, ha.ep_ok, ha.old_ok, ha.frm_ok, ha.num_ok, ?_, ha.adm_new, ?_, ?_, ?_,
      fun f d hd => Nat.lt_succ_of_lt (ha.doc_time f d hd), ha.doc_base,
      fun f d hd => ?_, ha.cut_mono, ?_, ha.lab_old,
      fun x o w' h => lt_of_lt_of_le (ha.old_time x o w' h) hclk, ha.doc_held, ha.frm_time⟩
    · intro x; rcases ha.at_mem x with h | h
      · exact Or.inl (hmem h)
      · exact Or.inr h
    · intro x w' hw'
      by_cases hx : x = m
      · subst hx; simp only [mk, Function.update_self, Set.mem_insert_iff] at hw'
        rcases hw' with rfl | hw'
        · simp [mk, hwt]
        · simp only [mk]; have := ha.rep_time x w' hw'; omega
      · simp only [mk, Function.update_of_ne hx] at hw'; simp only [mk]
        have := ha.rep_time x w' hw'; omega
    · intro x w' hw'
      by_cases hx : x = m
      · subst hx; simp only [mk, Function.update_self, Set.mem_insert_iff] at hw' ⊢
        rcases hw' with rfl | hw'
        · exact Or.inl rfl
        · exact Or.inr (ha.rep_vec x w' hw')
      · simp only [mk, Function.update_of_ne hx] at hw' ⊢; exact ha.rep_vec x w' hw'
    · intro x p hp
      by_cases hx : x = m
      · subst hx; simp only [mk, Function.update_self, Set.mem_union, Set.mem_ofPred_eq, newP] at hp
        rcases hp with hp | ⟨_, h1, h2⟩
        · have := ha.log_ok x p hp; exact ⟨this.1, by simp only [mk]; omega⟩
        · exact ⟨h1, by simp only [mk]; omega⟩
      · simp only [mk, Function.update_of_ne hx] at hp
        have := ha.log_ok x p hp; exact ⟨this.1, by simp only [mk]; omega⟩
    · obtain ⟨h1, h2, h3⟩ := ha.doc_mem f d hd
      exact ⟨fun x hx => hmem (h1 x hx), fun x hx => hmem (h2 x hx), h3⟩
    · intro x hxb w' hw'
      by_cases hx : x = m
      · subst hx; exact absurd hb hxb
      · simp only [mk, Function.update_of_ne hx] at hw' ⊢; exact ha.lab_ok x hxb w' hw'
  | @sync a b f S Vs hra hrb hS hguard =>
    refine ⟨ha.g_none, ha.ep_ok, ha.old_ok, ha.frm_ok, ha.num_ok, ha.at_mem, ha.adm_new, ?_, ?_,
      ha.log_ok, ha.doc_time, ha.doc_base, ha.doc_mem, ha.cut_mono, ?_, ha.lab_old,
      fun x o w' h => lt_of_lt_of_le (ha.old_time x o w' h) hclk, ha.doc_held, ha.frm_time⟩
    · intro x w' hw'
      by_cases hx : x = a
      · subst hx; simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw'
        rcases hw' with hw' | ⟨hw', _⟩
        · exact ha.rep_time x w' hw'
        · exact ha.rep_time b w' (hS hw')
      · simp only [recv, Function.update_of_ne hx] at hw'; exact ha.rep_time x w' hw'
    · intro x w' hw'
      by_cases hx : x = a
      · subst hx; simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw' ⊢
        rcases hw' with hw' | ⟨hw', _⟩
        · exact Or.inl (Or.inl (ha.rep_vec x w' hw'))
        · exact Or.inr ⟨w', hw', rfl⟩
      · simp only [recv, Function.update_of_ne hx] at hw' ⊢; exact ha.rep_vec x w' hw'
    · intro x hxb w' hw'
      by_cases hx : x = a
      · subst hx; simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw' ⊢
        rcases hw' with hw' | ⟨hw', _⟩
        · exact ha.lab_ok x hxb w' hw'
        · have hf : f = s.ep x := hra.1.resolve_right hxb
          exact hf ▸ (hguard hxb w' hw').lab
      · simp only [recv, Function.update_of_ne hx] at hw' ⊢; exact ha.lab_ok x hxb w' hw'
  | @forward x y o S Vs hx hy hS hf hguard =>
    refine ⟨ha.g_none, ha.ep_ok, ha.old_ok, ha.frm_ok, ha.num_ok, ha.at_mem, ha.adm_new, ?_, ?_,
      ha.log_ok, ha.doc_time, ha.doc_base, ha.doc_mem, ha.cut_mono, ?_, ha.lab_old,
      fun x o w' h => lt_of_lt_of_le (ha.old_time x o w' h) hclk, ha.doc_held, ha.frm_time⟩
    · intro z w' hw'
      by_cases hz : z = y
      · subst hz; simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw'
        rcases hw' with hw' | ⟨hw', _⟩
        · exact ha.rep_time z w' hw'
        · exact ha.old_time x o w' (hS hw')
      · simp only [recv, Function.update_of_ne hz] at hw'; exact ha.rep_time z w' hw'
    · intro z w' hw'
      by_cases hz : z = y
      · subst hz; simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw' ⊢
        rcases hw' with hw' | ⟨hw', _⟩
        · exact Or.inl (Or.inl (ha.rep_vec z w' hw'))
        · exact Or.inr ⟨w', hw', rfl⟩
      · simp only [recv, Function.update_of_ne hz] at hw' ⊢; exact ha.rep_vec z w' hw'
    · intro z hzb w' hw'
      by_cases hz : z = y
      · subst hz; simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw' ⊢
        rcases hw' with hw' | ⟨hw', _⟩
        · exact ha.lab_ok z hzb w' hw'
        · exact (hguard w' hw').lab
      · simp only [recv, Function.update_of_ne hz] at hw' ⊢; exact ha.lab_ok z hzb w' hw'
  | @issue i e L R hb hn heg hnum hiL hL hR hdisj hset =>
    have hfrm : ∀ f d, s.doc f = some d → d.frm ≠ e := by
      intro f d hd heq
      rcases (ha.frm_ok f d hd).1 with h | h
      · exact heg (heq ▸ h)
      · exact h (heq ▸ hn)
    have hep : s.ep i ≠ e := by
      intro heq; rcases ha.ep_ok i with h | h
      · exact heg (heq ▸ h)
      · exact h (heq ▸ hn)
    have hne : ∀ f, s.doc f ≠ none → (issueS s i e L R).doc f ≠ none := by
      intro f hf
      obtain ⟨d, hd⟩ := Option.ne_none_iff_exists'.1 hf
      rw [hdoc f d hd]; simp
    have hnew : (issueS s i e L R).doc e = some ⟨s.ep i, i, L, R, s.vec i, s.rep i, s.rep, s.clock⟩ := by
      simp [issueS]
    have hold : ∀ f d, (issueS s i e L R).doc f = some d → f ≠ e → s.doc f = some d := by
      intro f d hd hfe; simpa [issueS, Function.update_of_ne hfe] using hd
    exact {
      g_none := by simp [issueS, Function.update_of_ne (Ne.symm heg), ha.g_none]
      ep_ok := by
        intro x
        by_cases hx : x = i
        · subst hx; right; simp [issueS]
        · simp only [issueS, Function.update_of_ne hx]
          rcases ha.ep_ok x with h | h
          · exact Or.inl h
          · exact Or.inr (hne _ h)
      old_ok := by
        intro x o w' h
        rcases ha.old_ok x o w' h with h | h
        · exact Or.inl h
        · exact Or.inr (hne _ h)
      frm_ok := by
        intro f d hd
        by_cases hfe : f = e
        · subst hfe; rw [hnew] at hd; cases hd
          refine ⟨?_, heg⟩
          rcases ha.ep_ok i with h | h
          · exact Or.inl h
          · exact Or.inr (hne _ h)
        · have := ha.frm_ok f d (hold f d hd hfe)
          refine ⟨?_, this.2⟩
          rcases this.1 with h | h
          · exact Or.inl h
          · exact Or.inr (hne _ h)
      num_ok := by
        intro f d hd
        by_cases hfe : f = e
        · subst hfe; rw [hnew] at hd; cases hd; exact hnum
        · exact ha.num_ok f d (hold f d hd hfe)
      at_mem := by
        intro x
        by_cases hx : x = i
        · subst hx; left; simp only [issueS, Function.update_self]
          exact Or.inr (Or.inl ⟨_, hnew, hiL⟩)
        · simp only [issueS, Function.update_of_ne hx]
          rcases ha.at_mem x with h | h
          · exact Or.inl (hmem h)
          · exact Or.inr h
      adm_new := by
        intro f hf hfg
        have hfe : f ≠ e := fun h => by rw [h, hnew] at hf; cases hf
        exact ha.adm_new f (by simpa [issueS, Function.update_of_ne hfe] using hf) hfg
      rep_time := fun x w' hw' => Nat.lt_succ_of_lt (ha.rep_time x w' hw')
      rep_vec := ha.rep_vec
      log_ok := fun x p hp => ⟨(ha.log_ok x p hp).1, Nat.lt_succ_of_lt (ha.log_ok x p hp).2⟩
      doc_time := by
        intro f d hd
        by_cases hfe : f = e
        · subst hfe; rw [hnew] at hd; cases hd; simp [issueS]
        · exact Nat.lt_succ_of_lt (ha.doc_time f d (hold f d hd hfe))
      doc_base := by
        intro f d hd
        by_cases hfe : f = e
        · subst hfe; rw [hnew] at hd; cases hd
          exact fun w' hw' => ⟨ha.rep_time i w' hw', ha.rep_vec i w' hw'⟩
        · exact ha.doc_base f d (hold f d hd hfe)
      doc_mem := by
        intro f d hd
        by_cases hfe : f = e
        · subst hfe; rw [hnew] at hd; cases hd
          exact ⟨fun x hx => hmem (hL x hx), fun x hx => hmem (hR x hx), hdisj⟩
        · obtain ⟨h1, h2, h3⟩ := ha.doc_mem f d (hold f d hd hfe)
          exact ⟨fun x hx => hmem (h1 x hx), fun x hx => hmem (h2 x hx), h3⟩
      cut_mono := by
        intro f d hd c dc hc hdc
        have hc' := (under_issue ha hn heg (i := i) (L := L) (R := R)).1 hc
        have hce : c ≠ e := by
          intro hce; subst hce
          by_cases hfe : f = c
          · subst hfe; rw [hnew] at hd; cases hd
            rcases hc' with h | ⟨h, _⟩
            · exact hep (Under.not_from_new hn hfrm h)
            · exact hep h
          · have hd' := hold f d hd hfe
            rcases hc' with h | ⟨h, _⟩
            · exact hfrm _ _ hd' (Under.not_from_new hn hfrm h)
            · exact hfrm _ _ hd' h
        have hdc' : s.doc c = some dc := hold c dc hdc hce
        by_cases hfe : f = e
        · subst hfe; rw [hnew] at hd; cases hd
          have hc2 : Under s.doc c (s.ep i) := by
            rcases hc' with h | ⟨h, _⟩
            · exact h
            · exact absurd h hep
          show dc.cut ⊆ s.vec i
          by_cases hci : c = s.ep i
          · subst hci; exact hset dc hdc'
          · rcases ha.ep_ok i with hg | hg
            · rw [hg] at hc2; exact absurd ((Under.of_none hc2 ha.g_none).trans hg.symm) hci
            · obtain ⟨d1, hd1⟩ := Option.ne_none_iff_exists'.1 hg
              exact (ha.cut_mono _ d1 hd1 c dc (Under.back hc2 hci hd1) hdc').trans (hset d1 hd1)
        · have hd' := hold f d hd hfe
          have hc2 : Under s.doc c d.frm := by
            rcases hc' with h | ⟨h, _⟩
            · exact h
            · exact absurd h (hfrm _ _ hd')
          exact ha.cut_mono f d hd' c dc hc2 hdc'
      lab_ok := by
        intro x hxb w' hw'
        by_cases hx : x = i
        · subst hx; simp only [issueS, Function.update_self]
          rcases ha.lab_ok x hxb w' hw' with h | h
          · left; rw [hnum]; omega
          · exact Or.inr h
        · simp only [issueS, Function.update_of_ne hx]; exact ha.lab_ok x hxb w' hw'
      lab_old := ha.lab_old
      old_time := fun x o w' h => Nat.lt_succ_of_lt (ha.old_time x o w' h)
      doc_held := by
        intro f d hd
        by_cases hfe : f = e
        · subst hfe; rw [hnew] at hd; cases hd
          exact fun x w' hw' => ha.rep_time x w' hw'
        · exact ha.doc_held f d (hold f d hd hfe)
      frm_time := by
        intro f d hd dc hdc
        by_cases hfe : f = e
        · subst hfe; rw [hnew] at hd; cases hd
          have hdc' : s.doc (s.ep i) = some dc := hold _ _ hdc hep
          exact ha.doc_time _ _ hdc'
        · have hd' := hold f d hd hfe
          exact ha.frm_time f d hd' dc (hold _ _ hdc (hfrm _ _ hd')) }
  | @follow m f d hd hmf =>
    exact {
      g_none := ha.g_none
      ep_ok := by
        intro x
        by_cases hx : x = m
        · subst hx; right; simp [followS, hd]
        · simp only [followS, Function.update_of_ne hx]; exact ha.ep_ok x
      old_ok := by
        intro x o w' h
        by_cases hx : x = m
        · subst hx; simp only [followS, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at h
          rcases h with h | ⟨h1, _⟩
          · exact ha.old_ok x o w' h
          · subst h1; exact ha.ep_ok x
        · simp only [followS, Function.update_of_ne hx] at h; exact ha.old_ok x o w' h
      frm_ok := ha.frm_ok
      num_ok := ha.num_ok
      at_mem := by
        intro x
        by_cases hx : x = m
        · subst hx; left; simp only [followS, Function.update_self]; exact hmf
        · simp only [followS, Function.update_of_ne hx]; exact ha.at_mem x
      adm_new := ha.adm_new
      rep_time := by
        intro x w' hw'
        by_cases hx : x = m
        · subst hx; simp [followS] at hw'
        · simp only [followS, Function.update_of_ne hx] at hw'; exact ha.rep_time x w' hw'
      rep_vec := by
        intro x w' hw'
        by_cases hx : x = m
        · subst hx; simp [followS] at hw'
        · simp only [followS, Function.update_of_ne hx] at hw' ⊢; exact ha.rep_vec x w' hw'
      log_ok := ha.log_ok
      doc_time := ha.doc_time
      doc_base := ha.doc_base
      doc_mem := ha.doc_mem
      cut_mono := ha.cut_mono
      lab_ok := by
        intro x hxb w' hw'
        by_cases hx : x = m
        · subst hx; simp [followS] at hw'
        · simp only [followS, Function.update_of_ne hx] at hw' ⊢; exact ha.lab_ok x hxb w' hw'
      lab_old := by
        intro x hxb o w' h
        by_cases hx : x = m
        · subst hx; simp only [followS, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at h
          rcases h with h | ⟨h1, h2⟩
          · exact ha.lab_old x hxb o w' h
          · subst h1; exact ha.lab_ok x hxb w' h2
        · simp only [followS, Function.update_of_ne hx] at h; exact ha.lab_old x hxb o w' h
      old_time := by
        intro x o w' h
        by_cases hx : x = m
        · subst hx; simp only [followS, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at h
          rcases h with h | ⟨_, h2⟩
          · exact ha.old_time x o w' h
          · exact ha.rep_time x w' h2
        · simp only [followS, Function.update_of_ne hx] at h; exact ha.old_time x o w' h
      doc_held := ha.doc_held
      frm_time := ha.frm_time }
  | @admit i p d hb hi hd hp hpr =>
    exact {
      g_none := ha.g_none
      ep_ok := ha.ep_ok
      old_ok := ha.old_ok
      frm_ok := ha.frm_ok
      num_ok := ha.num_ok
      at_mem := fun x => (ha.at_mem x).imp hmem id
      adm_new := by
        intro f hf hfg
        have : f ≠ s.ep i := fun h => by subst h; simp [admitS, hd] at hf
        simp only [admitS, Function.update_of_ne this]; exact ha.adm_new f hf hfg
      rep_time := ha.rep_time
      rep_vec := ha.rep_vec
      log_ok := ha.log_ok
      doc_time := ha.doc_time
      doc_base := ha.doc_base
      doc_mem := fun f d hd => by
        obtain ⟨h1, h2, h3⟩ := ha.doc_mem f d hd
        exact ⟨fun x hx => hmem (h1 x hx), fun x hx => hmem (h2 x hx), h3⟩
      cut_mono := ha.cut_mono
      lab_ok := ha.lab_ok
      lab_old := ha.lab_old
      old_time := ha.old_time
      doc_held := ha.doc_held
      frm_time := ha.frm_time }
  | @pair i p hb hpb hi hnot =>
    have hpi : p ≠ i := fun h => hnot (s.ep i) (h ▸ hi)
    exact {
      g_none := ha.g_none
      ep_ok := by
        intro x
        by_cases hx : x = p
        · subst hx; simp only [pairS, Function.update_self]; exact ha.ep_ok i
        · simp only [pairS, Function.update_of_ne hx]; exact ha.ep_ok x
      old_ok := ha.old_ok
      frm_ok := ha.frm_ok
      num_ok := ha.num_ok
      at_mem := by
        intro x
        by_cases hx : x = p
        · subst hx; left; simp only [pairS, Function.update_self]
          exact Or.inr (Or.inr (by simp))
        · simp only [pairS, Function.update_of_ne hx]
          exact (ha.at_mem x).imp hmem id
      adm_new := by
        intro f hf hfg
        have : f ≠ s.ep i := by
          intro h; subst h
          rcases ha.ep_ok i with h | h
          · exact hfg h
          · exact h hf
        simp only [pairS, Function.update_of_ne this]; exact ha.adm_new f hf hfg
      rep_time := by
        intro x w' hw'
        by_cases hx : x = p
        · subst hx; simp [pairS] at hw'
        · simp only [pairS, Function.update_of_ne hx] at hw'; exact ha.rep_time x w' hw'
      rep_vec := by
        intro x w' hw'
        by_cases hx : x = p
        · subst hx; simp [pairS] at hw'
        · simp only [pairS, Function.update_of_ne hx] at hw' ⊢; exact ha.rep_vec x w' hw'
      log_ok := ha.log_ok
      doc_time := ha.doc_time
      doc_base := ha.doc_base
      doc_mem := fun f d hd => by
        obtain ⟨h1, h2, h3⟩ := ha.doc_mem f d hd
        exact ⟨fun x hx => hmem (h1 x hx), fun x hx => hmem (h2 x hx), h3⟩
      cut_mono := ha.cut_mono
      lab_ok := by
        intro x hxb w' hw'
        by_cases hx : x = p
        · subst hx; simp [pairS] at hw'
        · simp only [pairS, Function.update_of_ne hx] at hw' ⊢; exact ha.lab_ok x hxb w' hw'
      lab_old := ha.lab_old
      old_time := ha.old_time
      doc_held := ha.doc_held
      frm_time := ha.frm_time }

theorem Reach.amb {fwd : Sys M W E D P → M → E → Prop} {s : Sys M W E D P}
    (h : Reach Ω fwd s) : Amb Ω s := by
  induction h with
  | init => exact amb_init
  | step _ hs ih => exact hs.amb ih

end Amb

/-! ## R2: what a removed device wrote after the cut stays out -/

section R2
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E]

/-- Write `w` of a device `d0` removes was made after `d0`'s cut: later than the
rekey, or with a dot the issuer had not covered (what the issuer had not seen). -/
def Post (Ω : World M W E D P) (d0 : Doc M W E D) (w : W) : Prop :=
  Ω.wauth w ∈ d0.removed ∧ (d0.time ≤ Ω.wtime w ∨ Ω.dot w ∉ d0.cut)

/-- A field pair of the base of `d0`. -/
def BaseP (Ω : World M W E D P) (d0 : Doc M W E D) (p : P) : Prop := ∃ b ∈ d0.base, p ∈ Ω.pairs b

/-- Every pair of `w` that a removed device authored satisfies `Pre`. -/
def POK (Ω : World M W E D P) (d0 : Doc M W E D) (Pre : P → Prop) (w : W) : Prop :=
  ∀ p ∈ Ω.pairs w, Ω.pauth p ∈ d0.removed → Pre p

/-- What a replica of the new branch may hold: the base; an honest write whose
removed-device pairs satisfy `Pre`; with forwarding (`F`), a write made before
the rekey with its dot under the cut. -/
def Good (Ω : World M W E D P) (d0 : Doc M W E D) (F : Prop) (Pre : P → Prop) (w : W) : Prop :=
  w ∈ d0.base ∨ (Ω.wauth w ∉ d0.removed ∧ POK Ω d0 Pre w) ∨
  (F ∧ Ω.dot w ∈ d0.cut ∧ Ω.wtime w < d0.time ∧ POK Ω d0 Pre w)

structure Inv2 (Ω : World M W E D P) (e' : E) (d0 : Doc M W E D) (F : Prop) (Pre : P → Prop)
    (s : Sys M W E D P) : Prop where
  good : ∀ m, Under s.doc e' (s.ep m) → ∀ w ∈ s.rep m, Good Ω d0 F Pre w
  good_old : ∀ m o w, (o, w) ∈ s.old m → Under s.doc e' o → Good Ω d0 F Pre w
  out_mem : ∀ f, Under s.doc e' f → ∀ x ∈ d0.removed, ¬ Mem Ω s f x

/-- The hypotheses. Forwarding allowed by `fwd` implies `F`, comes from the
receiver's path (HB), and then: (HL) with `lax0`, removed devices' labels are
not above the removal's epoch; (HC) no write made after the rekey has a dot
under its cut; `Pre` holds of every pair made before the rekey. -/
structure Hyp (Ω : World M W E D P) (fwd : Sys M W E D P → M → E → Prop) (d0 : Doc M W E D)
    (F : Prop) (Pre : P → Prop) : Prop where
  bad : Ω.bad ⊆ d0.removed
  base : ∀ w ∈ d0.base, ∀ p ∈ Ω.pairs w, Pre p
  fwd : ∀ s y o, fwd s y o → F ∧ Under s.doc o (s.ep y)
  pre : ∀ p, Ω.ptime p < d0.time → Pre p
  lab : F → Ω.lax0 → ∀ w, Ω.wauth w ∈ d0.removed → Ω.lab w ≤ Ω.num d0.frm
  coll : F → ∀ w, d0.time ≤ Ω.wtime w → Ω.dot w ∉ d0.cut

variable {Ω : World M W E D P} {fwd : Sys M W E D P → M → E → Prop} {e' : E}
  {d0 : Doc M W E D} {F : Prop} {Pre : P → Prop}

theorem Good.pok (H : Hyp Ω fwd d0 F Pre) {w : W} (h : Good Ω d0 F Pre w) : POK Ω d0 Pre w := by
  rcases h with h | ⟨_, h⟩ | ⟨_, _, _, h⟩
  · exact fun p hp _ => H.base w h p hp
  · exact h
  · exact h

theorem out_at {s : Sys M W E D P} (ha : Amb Ω s) (hi : Inv2 Ω e' d0 F Pre s)
    (hd0 : s.doc e' = some d0) {x : M} (hx : x ∈ d0.removed) : ¬ Under s.doc e' (s.ep x) := by
  intro h
  rcases ha.at_mem x with hm | hg
  · exact hi.out_mem _ h x hx hm
  · rw [hg] at h
    have := Under.of_none h ha.g_none
    rw [this, ha.g_none] at hd0; cases hd0

theorem Step.inv2 (H : Hyp Ω fwd d0 F Pre) {s s' : Sys M W E D P} (ha : Amb Ω s)
    (hst : Step Ω fwd s s') (hd0 : s.doc e' = some d0) (hi : Inv2 Ω e' d0 F Pre s) :
    Inv2 Ω e' d0 F Pre s' := by
  have hgood : ∀ m, Under s.doc e' (s.ep m) → ∀ w ∈ s.rep m, POK Ω d0 Pre w :=
    fun m hm w hw => (hi.good m hm w hw).pok H
  cases hst with
  | @commit m w hb hm hwa hwt hlab hdot hpairs =>
    refine ⟨?_, hi.good_old, hi.out_mem⟩
    intro x hx w' hw'
    by_cases hxm : x = m
    · subst hxm
      simp only [mk, Function.update_self, Set.mem_insert_iff] at hw'
      rcases hw' with rfl | hw'
      · right; left
        refine ⟨fun h => out_at ha hi hd0 (hwa ▸ h) hx, ?_⟩
        intro p hp hpx
        rcases hpairs hp with ((⟨w'', hw'', hp''⟩ | hp) | ⟨hp, _⟩) |
          ⟨o, w'', c, dc, hold, hp'', hc, hdc, hco, hfo, hheld⟩
        · exact hgood x hx w'' hw'' p hp'' hpx
        · exact absurd ((ha.log_ok x p hp).1 ▸ hpx) (fun h => out_at ha hi hd0 h hx)
        · exact absurd (hp ▸ hpx) (fun h => out_at ha hi hd0 h hx)
        · -- A carried pair: from a replica of the branch, or held before `d0` was issued.
          by_cases heo : Under s.doc e' o
          · exact (hi.good_old x o w'' hold heo).pok H p hp'' hpx
          · have hce : Under s.doc c e' := by
              rcases Under.total hc hx with h | h
              · exact h
              · by_cases hec : e' = c
                · rw [hec]; exact Under.refl
                · exact absurd (Under.trans (Under.back h hec hdc) hfo) heo
            have h1 := Under.time_le ha hce hdc hd0
            have h2 := ha.doc_held c dc hdc x w'' hheld
            have h3 := Ω.pairs_time w'' p hp''
            exact H.pre p (by omega)
      · exact hi.good x hx w' hw'
    · simp only [mk, Function.update_of_ne hxm] at hw'; exact hi.good x hx w' hw'
  | @bmake m w hb hm hwa hwt hpairs =>
    refine ⟨?_, hi.good_old, hi.out_mem⟩
    intro x hx w' hw'
    by_cases hxm : x = m
    · subst hxm; exact absurd hx (out_at ha hi hd0 (H.bad hb))
    · simp only [mk, Function.update_of_ne hxm] at hw'; exact hi.good x hx w' hw'
  | @sync a b f S Vs hra hrb hS hguard =>
    refine ⟨?_, hi.good_old, hi.out_mem⟩
    intro x hx w' hw'
    by_cases hxa : x = a
    · subst hxa
      simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw'
      rcases hw' with hw' | ⟨hw', _⟩
      · exact hi.good x hx w' hw'
      · have hxb : x ∉ Ω.bad := fun h => out_at ha hi hd0 (H.bad h) hx
        have hf : f = s.ep x := hra.1.resolve_right hxb
        rcases hrb.1 with hfb | hbb
        · exact hi.good b (hfb ▸ hf ▸ hx) w' (hS hw')
        · exact absurd hrb.2 (hi.out_mem f (hf ▸ hx) b (H.bad hbb))
    · simp only [recv, Function.update_of_ne hxa] at hw'; exact hi.good x hx w' hw'
  | @issue i e L R hb hn heg hnum hiL hL hR hdisj hset =>
    have hee : e' ≠ e := fun h => by rw [h, hn] at hd0; cases hd0
    have hep : ∀ x, s.ep x ≠ e := by
      intro x heq; rcases ha.ep_ok x with h | h
      · exact heg (heq ▸ h)
      · exact h (heq ▸ hn)
    have hU : ∀ f, Under (issueS s i e L R).doc e' f → Under s.doc e' f ∨ (f = e ∧ Under s.doc e' (s.ep i)) := by
      intro f h
      rcases (under_issue ha hn heg).1 h with h | ⟨h1, h2 | h2⟩
      · exact Or.inl h
      · exact absurd h2 hee
      · exact Or.inr ⟨h1, h2⟩
    refine ⟨?_, ?_, ?_⟩
    · intro x hx w' hw'
      rcases hU _ hx with h | ⟨h1, h2⟩
      · by_cases hxi : x = i
        · subst hxi
          simp only [issueS, Function.update_self] at h
          exact absurd (Under.of_none h hn) hee
        · simp only [issueS, Function.update_of_ne hxi] at h
          exact hi.good x h w' hw'
      · by_cases hxi : x = i
        · subst hxi; exact hi.good x h2 w' hw'
        · simp only [issueS, Function.update_of_ne hxi] at h1; exact absurd h1 (hep x)
    · intro x o w' h ho
      rcases hU _ ho with ho | ⟨h1, _⟩
      · exact hi.good_old x o w' h ho
      · subst h1
        rcases ha.old_ok x o w' h with h | h
        · exact absurd h heg
        · exact absurd hn h
    · intro f hf x hx hm
      rcases hU _ hf with hf2 | ⟨rfl, h2⟩
      · have hfe : f ≠ e := fun h => hee (Under.of_none (h ▸ hf2) hn)
        apply hi.out_mem f hf2 x hx
        rcases hm with h | ⟨d, hd, hm⟩ | h
        · exact Or.inl h
        · exact Or.inr (Or.inl ⟨d, by simpa [issueS, Function.update_of_ne hfe] using hd, hm⟩)
        · exact Or.inr (Or.inr h)
      · rcases hm with ⟨h, _⟩ | ⟨d, hd, hm⟩ | h
        · exact heg h
        · simp only [issueS, Function.update_self, Option.some.injEq] at hd
          subst hd
          exact hi.out_mem _ h2 x hx (hL x hm)
        · have h' : x ∈ s.adm _ := h
          rw [ha.adm_new _ hn heg] at h'; exact h'

  | @follow m f d hd hmf =>
    refine ⟨?_, ?_, hi.out_mem⟩
    · intro x hx w' hw'
      by_cases hxm : x = m
      · subst hxm; simp [followS] at hw'
      · simp only [followS, Function.update_of_ne hxm] at hx hw'; exact hi.good x hx w' hw'
    · intro x o w' h ho
      by_cases hxm : x = m
      · subst hxm
        simp only [followS, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at h
        rcases h with h | ⟨h1, h2⟩
        · exact hi.good_old x o w' h ho
        · subst h1; exact hi.good x ho w' h2
      · simp only [followS, Function.update_of_ne hxm] at h; exact hi.good_old x o w' h ho
  | @admit i p d hb hii hd hp hpr =>
    refine ⟨hi.good, hi.good_old, ?_⟩
    intro f hf x hx hm
    by_cases hfi : f = s.ep i
    · subst hfi
      rcases hm with h | h | h
      · exact hi.out_mem _ hf x hx (Or.inl h)
      · exact hi.out_mem _ hf x hx (Or.inr (Or.inl h))
      · simp only [admitS, Function.update_self, Set.mem_insert_iff] at h
        rcases h with rfl | h
        · by_cases hfe : e' = s.ep i
          · rw [← hfe, hd0] at hd; cases hd; exact hpr hx
          · exact hi.out_mem _ (Under.back hf hfe hd) x hx hp
        · exact hi.out_mem _ hf x hx (Or.inr (Or.inr h))
    · apply hi.out_mem f hf x hx
      rcases hm with h | h | h
      · exact Or.inl h
      · exact Or.inr (Or.inl h)
      · simp only [admitS, Function.update_of_ne hfi] at h; exact Or.inr (Or.inr h)
  | @pair i p hb hpb hii hnot =>
    refine ⟨?_, hi.good_old, ?_⟩
    · intro x hx w' hw'
      by_cases hxp : x = p
      · subst hxp; simp [pairS] at hw'
      · simp only [pairS, Function.update_of_ne hxp] at hx hw'; exact hi.good x hx w' hw'
    · intro f hf x hx hm
      by_cases hfi : f = s.ep i
      · subst hfi
        rcases hm with h | h | h
        · exact hi.out_mem _ hf x hx (Or.inl h)
        · exact hi.out_mem _ hf x hx (Or.inr (Or.inl h))
        · simp only [pairS, Function.update_self, Set.mem_insert_iff] at h
          rcases h with rfl | h
          · exact hnot _ ((ha.doc_mem e' d0 hd0).2.1 x hx)
          · exact hi.out_mem _ hf x hx (Or.inr (Or.inr h))
      · apply hi.out_mem f hf x hx
        rcases hm with h | h | h
        · exact Or.inl h
        · exact Or.inr (Or.inl h)
        · simp only [pairS, Function.update_of_ne hfi] at h; exact Or.inr (Or.inr h)
  | @forward x y o S Vs hx hy hS hf hguard =>
    refine ⟨?_, hi.good_old, hi.out_mem⟩
    intro z hz w' hw'
    by_cases hzy : z = y
    · subst hzy
      simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw'
      rcases hw' with hw' | ⟨hw', _⟩
      · exact hi.good z hz w' hw'
      · obtain ⟨hF, ho⟩ := H.fwd s z o hf
        have hold : (o, w') ∈ s.old x := hS hw'
        by_cases hdo : Under s.doc e' o
        · exact hi.good_old x o w' hold hdo
        · -- `o` is strictly before `e'` on the receiver's path.
          have hoe : Under s.doc o e' := (Under.total ho hz).resolve_right hdo
          have hne : o ≠ e' := fun h => hdo (h ▸ Under.refl)
          have hof : Under s.doc o d0.frm := Under.back hoe hne hd0
          have hnum := ha.num_ok e' d0 hd0
          have hno : Ω.num o ≤ Ω.num d0.frm := Under.num_le Ω ha.num_ok hof
          have hny : Ω.num e' ≤ Ω.num (s.ep z) := Under.num_le Ω ha.num_ok hz
          -- An honest tomb has no pairs: good as it is.
          by_cases htomb : Ω.tomb w' ∧ Ω.wauth w' ∉ d0.removed
          · right; left
            refine ⟨htomb.2, fun p hp _ => ?_⟩
            rw [Ω.tomb_pairs w' htomb.1] at hp; exact absurd hp (Set.notMem_empty _)
          have hlab : Ω.lab w' ≤ Ω.num d0.frm := by
            rcases ha.lab_old x hx o w' hold with h | ⟨h0, ht⟩
            · omega
            · by_cases hrem : Ω.wauth w' ∈ d0.removed
              · exact H.lab hF h0 w' hrem
              · exact absurd ⟨ht, hrem⟩ htomb
          have hcut : Ω.dot w' ∈ d0.cut := by
            rcases hguard w' hw' with ⟨_, _, h0⟩ | h | ⟨_, c, dc, hc, hdc, hcn, hcd⟩
            · omega
            · omega
            · have hcnum := ha.num_ok c dc hdc
              rcases Under.total hc hz with hce | hec
              · by_cases hce' : c = e'
                · subst hce'; rw [hd0] at hdc; cases hdc; exact hcd
                · exact ha.cut_mono e' d0 hd0 c dc (Under.back hce hce' hd0) hdc hcd
              · have : e' = c := Under.eq_of_num Ω ha.num_ok hec (by omega)
                subst this; rw [hd0] at hdc; cases hdc; exact hcd
          have htime : Ω.wtime w' < d0.time := by
            by_contra hle; exact H.coll hF w' (not_lt.1 hle) hcut
          right; right
          refine ⟨hF, hcut, htime, fun p hp _ => H.pre p ?_⟩
          exact lt_of_le_of_lt (Ω.pairs_time w' p hp) htime
    · simp only [recv, Function.update_of_ne hzy] at hw'; exact hi.good z hz w' hw'

/-- The rekey that opens `e'` starts the invariant: the only replica in `e'`
is its issuer's, which is the base. -/
theorem Step.inv2_new {s s' : Sys M W E D P} (ha : Amb Ω s)
    (hst : Step Ω fwd s s') (hn0 : s.doc e' = none) (hd0 : s'.doc e' = some d0) :
    Inv2 Ω e' d0 F Pre s' := by
  cases hst with
  | @issue i e L R hb hn heg hnum hiL hL hR hdisj hset =>
    by_cases hee : e' = e
    · subst hee
      simp only [issueS, Function.update_self, Option.some.injEq] at hd0
      subst hd0
      have hfrm : ∀ f d, s.doc f = some d → d.frm ≠ e' := by
        intro f d hd heq
        rcases (ha.frm_ok f d hd).1 with h | h
        · exact heg (heq ▸ h)
        · exact h (heq ▸ hn)
      have hU : ∀ f, Under (issueS s i e' L R).doc e' f → f = e' := by
        intro f h
        rcases (under_issue ha hn heg).1 h with h | ⟨h1, _⟩
        · exact Under.not_from_new hn hfrm h
        · exact h1
      refine ⟨?_, ?_, ?_⟩
      · intro x hx w' hw'
        have hx' := hU _ hx
        by_cases hxi : x = i
        · subst hxi; exact Or.inl hw'
        · simp only [issueS, Function.update_of_ne hxi] at hx'
          rcases ha.ep_ok x with h | h
          · exact absurd (hx' ▸ h) heg
          · exact absurd (hx' ▸ hn) h
      · intro x o w' h ho
        have := hU _ ho; subst this
        rcases ha.old_ok x o w' h with h | h
        · exact absurd h heg
        · exact absurd hn h
      · intro f hf x hx hm
        have := hU _ hf; subst this
        rcases hm with ⟨h, _⟩ | ⟨d, hd, hm⟩ | h
        · exact heg h
        · simp only [issueS, Function.update_self, Option.some.injEq] at hd
          subst hd
          exact Set.disjoint_left.1 hdisj hm hx
        · rw [show (issueS s i f L R).adm f = s.adm f from rfl, ha.adm_new f hn heg] at h
          exact h
    · simp [issueS, Function.update_of_ne hee, hn0] at hd0
  | _ => first
    | (rw [hn0] at hd0; cases hd0)
    | (simp [mk, recv, followS, admitS, pairS, hn0] at hd0)

theorem Reach.inv2 (H : Hyp Ω fwd d0 F Pre) {s : Sys M W E D P} (hr : Reach Ω fwd s)
    (hd0 : s.doc e' = some d0) : Inv2 Ω e' d0 F Pre s := by
  induction hr with
  | init => cases hd0
  | @step s s' hr hst ih =>
    have ha := hr.amb
    cases h : s.doc e' with
    | none => exact hst.inv2_new ha h hd0
    | some d1 =>
      have : d1 = d0 := by
        have := hst.doc_mono ha e' d1 h; rw [hd0] at this; cases this; rfl
      subst this
      exact hst.inv2 H ha h (ih h)

/-- **R2 (exclusion), no forwarding.** Let rekey `d0` open `e'` and remove a set of
devices containing every hostile one (H8). In any reachable state, a replica
of any member in `e'` or a later epoch of that branch holds a removed
device's write only if it is a write of the base (the issuer's replica when it
issued): so none made after the cut (`Post`); and every field pair a removed
device authored there is a pair of the base or older than the rekey (a
follower carries pairs it held when the rekey was issued; without the carry
step, "a pair of the base" only, which loses what a remaining device had
received and the issuer had not, `Cex.delivered_lost`). This holds whatever the removed
device does: keep writing, forge dots and stamps under members' names, write
anything in old rooms, and meet members there before they follow. -/
theorem r2_exclusion {s : Sys M W E D P} (hr : Reach Ω (fun _ _ _ => False) s)
    (hd0 : s.doc e' = some d0) (hbad : Ω.bad ⊆ d0.removed) {m : M}
    (hm : Under s.doc e' (s.ep m)) {w : W} (hw : w ∈ s.rep m) :
    (Ω.wauth w ∈ d0.removed → w ∈ d0.base) ∧ ¬ Post Ω d0 w ∧
      ∀ p ∈ Ω.pairs w, Ω.pauth p ∈ d0.removed → BaseP Ω d0 p ∨ Ω.ptime p < d0.time := by
  have H : Hyp Ω (fun _ _ _ => False) d0 False (fun p => BaseP Ω d0 p ∨ Ω.ptime p < d0.time) :=
    ⟨hbad, fun w hw p hp => Or.inl ⟨w, hw, hp⟩, fun _ _ _ h => h.elim, fun p hp => Or.inr hp,
      fun h => h.elim, fun h => h.elim⟩
  have hg := (hr.inv2 H hd0).good m hm w hw
  have hb := (hr.amb.doc_base e' d0 hd0)
  refine ⟨?_, ?_, hg.pok H⟩
  · intro hx
    rcases hg with h | ⟨h, _⟩ | ⟨h, _⟩
    · exact h
    · exact absurd hx h
    · exact h.elim
  · rintro ⟨hx, hpost⟩
    rcases hg with h | ⟨h, _⟩ | ⟨h, _⟩
    · rcases hpost with h' | h'
      · exact absurd (hb w h).1 (not_lt.2 h')
      · exact h' (hb w h).2
    · exact h hx
    · exact h.elim

/-- **R2 with forwarding** (a member, in any epoch, sends a replica it left
behind to another: a bug, an old backup, or a kept replica handed back; the
epoch guard decides what of it gets in). Under
(HB) the forwarded replica's epoch is on the receiver's path, (HL) with the
code's epoch-0 rule removed devices' labels are not above the removal's
epoch, (HC) no write made after the rekey carries a dot its cut covers: no
write made after the cut is in any replica of the branch, and every pair a
removed device authored there is a base pair or older than the rekey. -/
theorem r2_guard {s : Sys M W E D P} (hr : Reach Ω (fun s y o => Under s.doc o (s.ep y)) s)
    (hd0 : s.doc e' = some d0) (hbad : Ω.bad ⊆ d0.removed)
    (hL : Ω.lax0 → ∀ w, Ω.wauth w ∈ d0.removed → Ω.lab w ≤ Ω.num d0.frm)
    (hC : ∀ w, d0.time ≤ Ω.wtime w → Ω.dot w ∉ d0.cut) {m : M}
    (hm : Under s.doc e' (s.ep m)) {w : W} (hw : w ∈ s.rep m) :
    ¬ Post Ω d0 w ∧
      ∀ p ∈ Ω.pairs w, Ω.pauth p ∈ d0.removed → BaseP Ω d0 p ∨ Ω.ptime p < d0.time := by
  have H : Hyp Ω (fun s y o => Under s.doc o (s.ep y)) d0 True
      (fun p => BaseP Ω d0 p ∨ Ω.ptime p < d0.time) :=
    ⟨hbad, fun w hw p hp => Or.inl ⟨w, hw, hp⟩, fun _ _ _ h => ⟨trivial, h⟩,
      fun p hp => Or.inr hp, fun _ => hL, fun _ => hC⟩
  have hg := (hr.inv2 H hd0).good m hm w hw
  have hb := (hr.amb.doc_base e' d0 hd0)
  refine ⟨?_, hg.pok H⟩
  rintro ⟨hx, hpost⟩
  rcases hg with h | ⟨h, _⟩ | ⟨_, hc, ht, _⟩
  · rcases hpost with h' | h'
    · exact absurd (hb w h).1 (not_lt.2 h')
    · exact h' (hb w h).2
  · exact h hx
  · rcases hpost with h' | h'
    · exact absurd ht (not_lt.2 h')
    · exact h' hc

end R2

/-! ## Honest members of one epoch never screen each other -/

section Screen
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E] {Ω : World M W E D P}
  {fwd : Sys M W E D P → M → E → Prop}

/-- Every write an honest replica holds passes the guard of its own epoch. -/
def HAdm (Ω : World M W E D P) (s : Sys M W E D P) : Prop :=
  ∀ m, m ∉ Ω.bad → ∀ w ∈ s.rep m, Adm Ω s (s.ep m) w

theorem Step.hadm (h0 : ¬ Ω.lax0) {s s' : Sys M W E D P} (ha : Amb Ω s) (hst : Step Ω fwd s s')
    (hi : HAdm Ω s) : HAdm Ω s' := by
  have hdoc := hst.doc_mono ha
  cases hst with
  | @commit m w hb hm hwa hwt hlab hdot hpairs =>
    intro x hx w' hw'
    by_cases hxm : x = m
    · subst hxm
      simp only [mk, Function.update_self, Set.mem_insert_iff] at hw'
      rcases hw' with rfl | hw'
      · exact Or.inr (Or.inl hlab)
      · exact Adm.mono hdoc (hi x hx w' hw')
    · simp only [mk, Function.update_of_ne hxm] at hw'; exact Adm.mono hdoc (hi x hx w' hw')
  | @bmake m w hb =>
    intro x hx w' hw'
    by_cases hxm : x = m
    · subst hxm; exact absurd hb hx
    · simp only [mk, Function.update_of_ne hxm] at hw'; exact Adm.mono hdoc (hi x hx w' hw')
  | @sync a b f S Vs hra hrb hS hguard =>
    intro x hx w' hw'
    by_cases hxa : x = a
    · subst hxa
      simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw'
      rcases hw' with hw' | ⟨hw', _⟩
      · exact hi x hx w' hw'
      · have hf : f = s.ep x := hra.1.resolve_right hx
        exact hf ▸ hguard hx w' hw'
    · simp only [recv, Function.update_of_ne hxa] at hw'; exact hi x hx w' hw'
  | @forward x y o S Vs hx hy hS hf hguard =>
    intro z hz w' hw'
    by_cases hzy : z = y
    · subst hzy
      simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw'
      rcases hw' with hw' | ⟨hw', _⟩
      · exact hi z hz w' hw'
      · exact hguard w' hw'
    · simp only [recv, Function.update_of_ne hzy] at hw'; exact hi z hz w' hw'
  | @issue i e L R hb hn heg hnum hiL hL hR hdisj hset =>
    intro x hx w' hw'
    by_cases hxi : x = i
    · subst hxi
      simp only [issueS, Function.update_self]
      have hnew : (issueS s x e L R).doc e = some ⟨s.ep x, x, L, R, s.vec x, s.rep x, s.rep, s.clock⟩ := by
        simp [issueS]
      rcases hi x hx w' hw' with ⟨h, _⟩ | h | ⟨hl, c, dc, hc, hdc, hcn, hcd⟩
      · exact absurd h h0
      · right; right
        refine ⟨by omega, e, _, Under.refl, hnew, h.symm, ha.rep_vec x w' hw'⟩
      · right; right
        refine ⟨by omega, c, dc, Under.step hnew (Under.mono hdoc hc), hdoc _ _ hdc, hcn, hcd⟩
    · simp only [issueS, Function.update_of_ne hxi]
      exact Adm.mono hdoc (hi x hx w' hw')
  | @follow m f d hd hmf =>
    intro x hx w' hw'
    by_cases hxm : x = m
    · subst hxm; simp [followS] at hw'
    · simp only [followS, Function.update_of_ne hxm] at hw' ⊢; exact hi x hx w' hw'
  | @admit i p d =>
    exact hi
  | @pair i p hb hpb hii hnot =>
    intro x hx w' hw'
    by_cases hxp : x = p
    · subst hxp; simp [pairS] at hw'
    · simp only [pairS, Function.update_of_ne hxp] at hw' ⊢; exact hi x hx w' hw'

/-- **No screening within an epoch.** If epoch-0 replicas screen tomb tags like
every other epoch (`¬ lax0`), two honest devices in the same epoch never
refuse each other's data: everything one holds passes the other's guard. So
`Screened` between them never happens, and within an epoch the store's
progress results (`sync_both_ways`, `Chain.converge`) apply unchanged. -/
theorem never_screened (h0 : ¬ Ω.lax0) {s : Sys M W E D P} (hr : Reach Ω fwd s) {a b : M}
    (hb : b ∉ Ω.bad) (hab : s.ep a = s.ep b) : ∀ w ∈ s.rep b, Adm Ω s (s.ep a) w := by
  have : HAdm Ω s := by
    clear hab hb
    induction hr with
    | init => intro _ _ w hw; exact absurd hw (Set.notMem_empty _)
    | step hr hst ih => exact hst.hadm h0 hr.amb ih
  intro w hw; rw [hab]; exact this b hb w hw

end Screen

/-! ## Counterexamples: each hypothesis of `r2_guard` is needed, and the code's
epoch-0 rule lets one tomb stop a whole new epoch from forming

Devices are numbers: 0 the issuer, 1 a member that follows late, 2 the
device removed, 3 a member on a sibling branch. Epoch 0 is genesis; epochs
1 and 2 are both numbered 1 (siblings). -/

namespace Cex

/-- Epoch numbers: genesis 0, everything else 1. -/
def num1 (e : ℕ) : ℕ := if e = 0 then 0 else 1

/-- The rekey from genesis by device 0 at time `t` with cut `c` and base `b`,
removing device 2. -/
def rk (L : Set ℕ) (c : Set ℕ) (b : Set ℕ) (h : ℕ → Set ℕ) (t : ℕ) : Doc ℕ ℕ ℕ ℕ :=
  ⟨0, 0, L, {2}, c, b, h, t⟩

/-! ### (HL) A forged tag: the removed device deletes in epoch 0 under a replica id
tagged with the new epoch. Epoch-0 replicas take every tomb (`lax0`); a member
forwards the replica it left behind, and the new epoch's guard admits the
tomb by its tag. -/

def wA : World ℕ ℕ ℕ ℕ ℕ where
  g := 0
  num := num1
  num_g := rfl
  m0 := {0, 1, 2}
  bad := {2}
  dot := id
  lab := fun _ => 1
  tomb := fun _ => True
  wauth := fun _ => 2
  wtime := fun _ => 1
  pairs := fun _ => ∅
  pauth := fun _ => 2
  ptime := fun _ => 0
  tomb_pairs := fun _ _ => rfl
  pairs_time := fun _ _ h => absurd h (Set.notMem_empty _)
  lax0 := True

def a1 : Sys ℕ ℕ ℕ ℕ ℕ := issueS (init wA) 0 1 {0, 1} {2}
def a2 : Sys ℕ ℕ ℕ ℕ ℕ := mk wA a1 2 1
def a3 : Sys ℕ ℕ ℕ ℕ ℕ := recv wA a2 1 {1} ∅
def a4 : Sys ℕ ℕ ℕ ℕ ℕ := followS a3 1 1
def a5 : Sys ℕ ℕ ℕ ℕ ℕ := recv wA a4 1 {1} ∅

theorem forged_tag :
    Reach wA (fun s y o => Under s.doc o (s.ep y)) a5 ∧ a5.doc 1 = some (rk {0, 1} ∅ ∅ (fun _ => ∅) 0) ∧
    wA.bad ⊆ (rk {0, 1} ∅ ∅ (fun _ => ∅) 0).removed ∧
    (∀ w, (rk {0, 1} ∅ ∅ (fun _ => ∅) 0).time ≤ wA.wtime w → wA.dot w ∉ (rk {0, 1} ∅ ∅ (fun _ => ∅) 0).cut) ∧
    a5.ep 1 = 1 ∧ 1 ∈ a5.rep 1 ∧ Post wA (rk {0, 1} ∅ ∅ (fun _ => ∅) 0) 1 := by
  have hd : a1.doc 1 = some (rk {0, 1} ∅ ∅ (fun _ => ∅) 0) := by simp [a1, issueS, init, rk, wA]
  refine ⟨?_, by simpa [a5, a4, a3, a2, recv, followS, mk] using hd, by simp [wA, rk],
    fun _ _ h => absurd h (Set.notMem_empty _), by simp [a5, recv, a4, followS],
    by simp [a5, recv, a4, followS], by simp [Post, wA, rk]⟩
  refine Reach.step (s := a4) (Reach.step (s := a3) (Reach.step (s := a2) (Reach.step (s := a1) (Reach.step (Reach.init) ?_) ?_) ?_) ?_) ?_
  · exact Step.issue (by simp [wA]) rfl (by simp [wA]) (by simp [wA, num1, init]) (by simp)
      (by intro x hx; left; simp [init, wA] at hx ⊢; omega) (by intro x hx; left; simp [init, wA] at hx ⊢; omega)
      (Set.disjoint_left.2 (by simp)) (by intro d hd; simp [init, wA] at hd)
  · exact Step.bmake (by simp [wA]) (Or.inl ⟨by simp [a1, issueS, init, wA], by simp [wA]⟩) rfl
      (by simp [a1, issueS, init, wA]) (by simp [wA])
  · refine Step.sync (f := 0) (a := 1) (b := 2) ⟨Or.inl (by simp [a2, mk, a1, issueS, init, wA]), Or.inl ⟨rfl, by simp [wA]⟩⟩
      ⟨Or.inl (by simp [a2, mk, a1, issueS, init, wA]), Or.inl ⟨rfl, by simp [wA]⟩⟩
      (by simp [a2, mk]) (fun _ w hw => Or.inl ⟨trivial, trivial, rfl⟩)
  · refine Step.follow (d := rk {0, 1} ∅ ∅ (fun _ => ∅) 0) (by simpa [a3, a2, recv, mk] using hd)
      (Or.inr (Or.inl ⟨_, by simpa [a3, a2, recv, mk] using hd, by simp [rk]⟩))
  · refine Step.forward (x := 1) (o := 0) (by simp [wA]) (by simp [wA]) ?_ ?_ ?_
    · intro w hw; simp at hw; subst hw
      simp [a4, followS, a3, recv, a2, mk, a1, issueS, init, wA]
    · show Under a4.doc 0 (a4.ep 1)
      have : a4.ep 1 = 1 := by simp [a4, followS]
      rw [this]
      exact Under.step (d := rk {0, 1} ∅ ∅ (fun _ => ∅) 0) (by simpa [a4, followS, a3, a2, recv, mk] using hd)
        Under.refl
    · intro w hw; simp at hw; subst hw
      right; left; simp [wA, num1, a4, followS]

/-! ### (HB) A sibling branch: device 3 issues a rekey of its own from epoch 0
(it does not remove device 2) after taking in a write device 2 made after
device 0's rekey removed it, merges that write's field into a write of its own
on the sibling branch, moves to device 0's branch, and forwards the replica it
left behind. The guard sees the current epoch number and admits the merged
write: the removed device's post-cut field is in the new epoch. -/

def wB : World ℕ ℕ ℕ ℕ ℕ where
  g := 0
  num := num1
  num_g := rfl
  m0 := {0, 2, 3}
  bad := ∅
  dot := fun w => w + 10
  lab := fun w => if w = 3 then 1 else 0
  tomb := fun _ => False
  wauth := fun w => if w = 3 then 3 else 2
  wtime := fun w => if w = 3 then 3 else 1
  pairs := fun _ => {1}
  pauth := fun _ => 2
  ptime := fun _ => 1
  tomb_pairs := fun _ h => h.elim
  pairs_time := by intro w p _; by_cases h : w = 3 <;> simp [h]
  lax0 := False

def b1 : Sys ℕ ℕ ℕ ℕ ℕ := issueS (init wB) 0 1 {0, 3} {2}
def b2 : Sys ℕ ℕ ℕ ℕ ℕ := mk wB b1 2 2
def b3 : Sys ℕ ℕ ℕ ℕ ℕ := recv wB b2 3 {2} ∅
def b4 : Sys ℕ ℕ ℕ ℕ ℕ := issueS b3 3 2 {3} ∅
def b5 : Sys ℕ ℕ ℕ ℕ ℕ := mk wB b4 3 3
def b6 : Sys ℕ ℕ ℕ ℕ ℕ := followS b5 3 1
def b7 : Sys ℕ ℕ ℕ ℕ ℕ := recv wB b6 3 {3} ∅

theorem sibling :
    Reach wB (fun _ _ _ => True) b7 ∧ b7.doc 1 = some (rk {0, 3} ∅ ∅ (fun _ => ∅) 0) ∧
    wB.bad ⊆ (rk {0, 3} ∅ ∅ (fun _ => ∅) 0).removed ∧ ¬ wB.lax0 ∧
    (∀ w, (rk {0, 3} ∅ ∅ (fun _ => ∅) 0).time ≤ wB.wtime w → wB.dot w ∉ (rk {0, 3} ∅ ∅ (fun _ => ∅) 0).cut) ∧
    b7.ep 3 = 1 ∧ 3 ∈ b7.rep 3 ∧ 1 ∈ wB.pairs 3 ∧ wB.pauth 1 ∈ (rk {0, 3} ∅ ∅ (fun _ => ∅) 0).removed ∧
    ¬ BaseP wB (rk {0, 3} ∅ ∅ (fun _ => ∅) 0) 1 ∧ (rk {0, 3} ∅ ∅ (fun _ => ∅) 0).time ≤ wB.ptime 1 := by
  have hd : b1.doc 1 = some (rk {0, 3} ∅ ∅ (fun _ => ∅) 0) := by simp [b1, issueS, init, rk, wB]
  have hd5 : b5.doc 1 = some (rk {0, 3} ∅ ∅ (fun _ => ∅) 0) := by
    simpa [b5, mk, b4, issueS, b3, b2, recv] using hd
  refine ⟨?_, by simpa [b7, b6, recv, followS] using hd5, by simp [wB],
    fun h => h, fun _ _ h => absurd h (Set.notMem_empty _), by simp [b7, recv, b6, followS],
    by simp [b7, recv, b6, followS], by simp [wB], by simp [wB, rk],
    by simp [BaseP, rk], by simp [rk, wB]⟩
  refine Reach.step (s := b6) (Reach.step (s := b5) (Reach.step (s := b4) (Reach.step (s := b3) (Reach.step (s := b2) (Reach.step (s := b1) (Reach.step
    Reach.init ?_) ?_) ?_) ?_) ?_) ?_) ?_
  · exact Step.issue (by simp [wB]) rfl (by simp [wB]) (by simp [wB, num1, init]) (by simp)
      (by intro x hx; left; simp [init, wB] at hx ⊢; omega)
      (by intro x hx; left; simp [init, wB] at hx ⊢; omega)
      (Set.disjoint_left.2 (by simp)) (by intro d hd; simp [init, wB] at hd)
  · exact Step.commit (by simp [wB]) (Or.inl ⟨by simp [b1, issueS, init, wB], by simp [wB]⟩)
      (by simp [wB]) (by simp [wB, b1, issueS, init]) (by simp [wB, b1, issueS, init, num1])
      (by simp [b1, issueS, init]) (by intro p hp; left; right; simp [wB, newP, b1, issueS, init] at hp ⊢)
  · refine Step.sync (f := 0) (a := 3) (b := 2) ⟨Or.inl (by simp [b2, mk, b1, issueS, init, wB]), Or.inl ⟨rfl, by simp [wB]⟩⟩
      ⟨Or.inl (by simp [b2, mk, b1, issueS, init, wB]), Or.inl ⟨rfl, by simp [wB]⟩⟩
      (by simp [b2, mk]) (fun _ w hw => ?_)
    simp at hw; subst hw; right; left; simp [wB, num1]
  · exact Step.issue (by simp [wB]) (by simp [b3, recv, b2, mk, b1, issueS, init])
      (by simp [wB]) (by simp [wB, num1, b3, recv, b2, mk, b1, issueS, init]) (by simp)
      (by intro x hx; simp at hx; subst hx; left; simp [b3, recv, b2, mk, b1, issueS, init, wB])
      (by intro x hx; simp at hx) (Set.disjoint_left.2 (by simp))
      (by intro d hd; simp [b3, recv, b2, mk, b1, issueS, init, wB] at hd)
  · exact Step.commit (m := 3) (w := 3) (by simp [wB])
      (Or.inr (Or.inl ⟨⟨b3.ep 3, 3, {3}, ∅, b3.vec 3, b3.rep 3, b3.rep, b3.clock⟩, by simp [b4, issueS], by simp⟩))
      (by simp [wB]) (by simp [wB, b4, issueS, b3, recv, b2, mk, b1, init])
      (by simp [wB, b4, issueS, num1])
      (by simp [wB, b4, issueS, b3, recv, b2, mk, b1, init])
      (by intro p hp; left; left; left; refine ⟨2, ?_, by simpa [wB] using hp⟩
          simp [b4, issueS, b3, recv, b2, mk, b1, init, wB])
  · exact Step.follow (d := rk {0, 3} ∅ ∅ (fun _ => ∅) 0) (by simpa [b5, mk, b4, issueS, b3, b2, recv] using hd)
      (Or.inr (Or.inl ⟨_, hd5, by simp [rk]⟩))
  · refine Step.forward (x := 3) (o := 2) (by simp [wB]) (by simp [wB]) ?_ trivial ?_
    · intro w hw; simp at hw; subst hw
      simp [b6, followS, b5, mk, b4, issueS]
    · intro w hw; simp at hw; subst hw
      right; left; simp [wB, num1, b6, followS]

/-! ### (HC) A forged dot under the cut: the removed device writes, after the
rekey, under a dot of the issuer's that the cut covers. A member takes it in
the old room, follows, and forwards its old replica into its fresh replica
before the base arrives: the guard checks the cut, which covers the dot. -/

def wC : World ℕ ℕ ℕ ℕ ℕ where
  g := 0
  num := num1
  num_g := rfl
  m0 := {0, 1, 2}
  bad := {2}
  dot := fun _ => 20
  lab := fun _ => 0
  tomb := fun _ => False
  wauth := fun w => if w = 4 then 0 else 2
  wtime := fun w => if w = 4 then 0 else 2
  pairs := fun _ => ∅
  pauth := fun _ => 0
  ptime := fun _ => 0
  tomb_pairs := fun _ h => h.elim
  pairs_time := fun _ _ h => absurd h (Set.notMem_empty _)
  lax0 := False

def c1 : Sys ℕ ℕ ℕ ℕ ℕ := mk wC (init wC) 0 4
def c2 : Sys ℕ ℕ ℕ ℕ ℕ := issueS c1 0 1 {0, 1} {2}
def c3 : Sys ℕ ℕ ℕ ℕ ℕ := mk wC c2 2 5
def c4 : Sys ℕ ℕ ℕ ℕ ℕ := recv wC c3 1 {5} ∅
def c5 : Sys ℕ ℕ ℕ ℕ ℕ := followS c4 1 1
def c6 : Sys ℕ ℕ ℕ ℕ ℕ := recv wC c5 1 {5} ∅

theorem dot_under_cut :
    Reach wC (fun s y o => Under s.doc o (s.ep y)) c6 ∧
    c6.doc 1 = some (rk {0, 1} {20} {4} c1.rep 1) ∧ wC.bad ⊆ (rk {0, 1} {20} {4} c1.rep 1).removed ∧
    ¬ wC.lax0 ∧ c6.ep 1 = 1 ∧ 5 ∈ c6.rep 1 ∧ Post wC (rk {0, 1} {20} {4} c1.rep 1) 5 := by
  have hd : c2.doc 1 = some (rk {0, 1} {20} {4} c1.rep 1) := by
    simp [c2, issueS, c1, mk, init, rk, wC]
  have hd4 : c4.doc 1 = some (rk {0, 1} {20} {4} c1.rep 1) := by simpa [c4, recv, c3, mk] using hd
  refine ⟨?_, by simpa [c6, c5, recv, followS] using hd4, by simp [wC, rk], fun h => h,
    by simp [c6, recv, c5, followS], by simp [c6, recv, c5, followS], by simp [Post, wC, rk]⟩
  refine Reach.step (s := c5) (Reach.step (s := c4) (Reach.step (s := c3) (Reach.step (s := c2) (Reach.step (s := c1) (Reach.step
    Reach.init ?_) ?_) ?_) ?_) ?_) ?_
  · exact Step.commit (by simp [wC]) (Or.inl ⟨rfl, by simp [wC]⟩) (by simp [wC])
      (by simp [wC, init]) (by simp [wC, init, num1]) (by simp [init])
      (by intro p hp; simp [wC] at hp)
  · exact Step.issue (by simp [wC]) (by simp [c1, mk, init]) (by simp [wC])
      (by simp [wC, num1, c1, mk, init]) (by simp)
      (by intro x hx; left; simp [c1, mk, init, wC] at hx ⊢; omega)
      (by intro x hx; left; simp [c1, mk, init, wC] at hx ⊢; omega)
      (Set.disjoint_left.2 (by simp)) (by intro d hd; simp [c1, mk, init, wC] at hd)
  · exact Step.bmake (by simp [wC]) (Or.inl ⟨by simp [c2, issueS, c1, mk, init, wC], by simp [wC]⟩)
      (by simp [wC]) (by simp [wC, c2, issueS, c1, mk, init]) (by intro p hp; simp [wC] at hp)
  · refine Step.sync (f := 0) (a := 1) (b := 2) ⟨Or.inl (by simp [c3, mk, c2, issueS, c1, init, wC]), Or.inl ⟨rfl, by simp [wC]⟩⟩
      ⟨Or.inl (by simp [c3, mk, c2, issueS, c1, init, wC]), Or.inl ⟨rfl, by simp [wC]⟩⟩
      (by simp [c3, mk]) (fun _ w hw => ?_)
    simp at hw; subst hw; right; left; simp [wC, num1]
  · exact Step.follow (d := rk {0, 1} {20} {4} c1.rep 1) hd4
      (Or.inr (Or.inl ⟨_, hd4, by simp [rk]⟩))
  · refine Step.forward (x := 1) (o := 0) (by simp [wC]) (by simp [wC]) ?_ ?_ ?_
    · intro w hw; simp at hw; subst hw
      simp [c5, followS, c4, recv, c3, mk, c2, issueS, c1, init, wC]
    · show Under c5.doc 0 (c5.ep 1)
      have : c5.ep 1 = 1 := by simp [c5, followS]
      rw [this]
      exact Under.step (d := rk {0, 1} {20} {4} c1.rep 1) (by simpa [c5, followS] using hd4) Under.refl
    · intro w hw; simp at hw; subst hw
      right; right
      refine ⟨by simp [wC, num1, c5, followS], 1, rk {0, 1} {20} {4} c1.rep 1, ?_, ?_, ?_, ?_⟩
      · simp [c5, followS]; exact Under.refl
      · simpa [c5, followS] using hd4
      · simp [rk, wC, num1]
      · simp [rk, wC]

/-! ### The code's epoch-0 rule stops a new epoch from forming. Before the first
rekey, a hostile member deletes under a replica id tagged 2 (`<id>02`).
Epoch-0 replicas take every tomb, so the issuer holds it; after the rekey it
is in the base, and no epoch-1 replica's guard admits it: every follower
refuses the issuer's delta or listing whole (`Screened`). -/

def wD : World ℕ ℕ ℕ ℕ ℕ where
  g := 0
  num := num1
  num_g := rfl
  m0 := {0, 1, 2}
  bad := {2}
  dot := fun _ => 30
  lab := fun _ => 2
  tomb := fun _ => True
  wauth := fun _ => 2
  wtime := fun _ => 0
  pairs := fun _ => ∅
  pauth := fun _ => 2
  ptime := fun _ => 0
  tomb_pairs := fun _ _ => rfl
  pairs_time := fun _ _ h => absurd h (Set.notMem_empty _)
  lax0 := True

def d1 : Sys ℕ ℕ ℕ ℕ ℕ := mk wD (init wD) 2 6
def d2 : Sys ℕ ℕ ℕ ℕ ℕ := recv wD d1 0 {6} ∅
def d3 : Sys ℕ ℕ ℕ ℕ ℕ := issueS d2 0 1 {0, 1} {2}
def d4 : Sys ℕ ℕ ℕ ℕ ℕ := followS d3 1 1

theorem screened_base :
    Reach wD (fun _ _ _ => False) d4 ∧ 0 ∉ wD.bad ∧ 1 ∉ wD.bad ∧ d4.ep 0 = 1 ∧ d4.ep 1 = 1 ∧
    6 ∈ d4.rep 0 ∧ ¬ Adm wD d4 (d4.ep 1) 6 := by
  refine ⟨?_, by simp [wD], by simp [wD], by simp [d4, followS, d3, issueS],
    by simp [d4, followS], by simp [d4, followS, d3, issueS, d2, recv, d1, mk, init, wD], ?_⟩
  · refine Reach.step (s := d3) (Reach.step (s := d2) (Reach.step (s := d1) (Reach.step Reach.init ?_) ?_) ?_) ?_
    · exact Step.bmake (by simp [wD]) (Or.inl ⟨rfl, by simp [wD]⟩) rfl (by simp [wD, init])
        (by intro p hp; simp [wD] at hp)
    · refine Step.sync (f := 0) (a := 0) (b := 2) ⟨Or.inl (by simp [d1, mk, init, wD]), Or.inl ⟨rfl, by simp [wD]⟩⟩
        ⟨Or.inl (by simp [d1, mk, init, wD]), Or.inl ⟨rfl, by simp [wD]⟩⟩
        (by simp [d1, mk]) (fun _ w hw => Or.inl ⟨trivial, trivial, rfl⟩)
    · exact Step.issue (by simp [wD]) (by simp [d2, recv, d1, mk, init]) (by simp [wD])
        (by simp [wD, num1, d2, recv, d1, mk, init]) (by simp)
        (by intro x hx; left; simp [d2, recv, d1, mk, init, wD] at hx ⊢; omega)
        (by intro x hx; left; simp [d2, recv, d1, mk, init, wD] at hx ⊢; omega)
        (Set.disjoint_left.2 (by simp)) (by intro d hd; simp [d2, recv, d1, mk, init, wD] at hd)
    · exact Step.follow (d := rk {0, 1} {30} {6} d2.rep 1) (by simp [d3, issueS, d2, recv, d1, mk, init, rk, wD])
        (Or.inr (Or.inl ⟨rk {0, 1} {30} {6} d2.rep 1, by simp [d3, issueS, d2, recv, d1, mk, init, rk, wD], by simp [rk]⟩))
  · rintro (⟨_, _, h⟩ | h | ⟨h, _⟩) <;> simp [wD, num1, d4, followS] at h

/-! ### A write delivered to a remaining member, but not to the issuer.
Device 2 (honest until removed) writes 7, with the field pair 1 (a photo it
added). Device 1 takes it in. Device 0, which never saw it, removes device 2:
its cut and base lack 7. Device 1 follows (`delivered_lost`): no replica of the
new branch holds pair 1, and pair 1 is no pair of the base. Without the carry
step that is for good: R2 then says every pair of a removed device in the
branch is a pair of the base. So without it "lost only if no remaining device
received it" (the white paper's promise 1) would be false; the loss condition
would be "the issuer's cut does not cover it" (`EpochStore.gone_after_follow`).
`delivered_carried`: device 1 carries it (`carryP`: write 7 is in the replica
it left behind in epoch 0, and it held 7 when rekey 1, the first of its new
path not on epoch 0's path, was issued), and pair 1 is in the new branch.
`r2_exclusion` allows exactly that: pair 1 was made before the rekey. -/

def wE : World ℕ ℕ ℕ ℕ ℕ where
  g := 0
  num := num1
  num_g := rfl
  m0 := {0, 1, 2}
  bad := ∅
  dot := fun w => w + 40
  lab := fun w => if w = 8 then 1 else 0
  tomb := fun _ => False
  wauth := fun w => if w = 7 then 2 else 1
  wtime := fun w => if w = 8 then 2 else 0
  pairs := fun w => if w = 7 ∨ w = 8 then {1} else ∅
  pauth := fun _ => 2
  ptime := fun _ => 0
  tomb_pairs := fun _ h => h.elim
  pairs_time := fun _ _ _ => Nat.zero_le _
  lax0 := False

def e1 : Sys ℕ ℕ ℕ ℕ ℕ := mk wE (init wE) 2 7
def e2 : Sys ℕ ℕ ℕ ℕ ℕ := recv wE e1 1 {7} ∅
def e3 : Sys ℕ ℕ ℕ ℕ ℕ := issueS e2 0 1 {0, 1} {2}
def e4 : Sys ℕ ℕ ℕ ℕ ℕ := followS e3 1 1
/-- Device 1's carry commit: write 8, with pair 1. -/
def e5 : Sys ℕ ℕ ℕ ℕ ℕ := mk wE e4 1 8

/-- Device 0's rekey: removes device 2, cut and base empty. -/
def dE : Doc ℕ ℕ ℕ ℕ := rk {0, 1} ∅ ∅ e2.rep 1

theorem delivered_lost :
    Reach wE (fun _ _ _ => False) e4 ∧ e4.doc 1 = some dE ∧
    7 ∈ e2.rep 1 ∧ 1 ∉ dE.removed ∧ e4.ep 1 = 1 ∧
    wE.pauth 1 ∈ dE.removed ∧ ¬ BaseP wE dE 1 ∧ wE.ptime 1 < dE.time ∧
    ∀ m, Under e4.doc 1 (e4.ep m) → ∀ w ∈ e4.rep m, 1 ∉ wE.pairs w := by
  have hd : e3.doc 1 = some dE := by
    simp [e3, issueS, e2, recv, e1, mk, init, dE, rk, wE]
  refine ⟨?_, by simpa [e4, followS] using hd, by simp [e2, recv, e1, mk, init, wE],
    by simp [dE, rk], by simp [e4, followS], by simp [wE, dE, rk], ?_, by simp [wE, dE, rk], ?_⟩
  · refine Reach.step (s := e3) (Reach.step (s := e2) (Reach.step (s := e1) (Reach.step Reach.init ?_) ?_) ?_) ?_
    · exact Step.commit (m := 2) (w := 7) (by simp [wE]) (Or.inl ⟨rfl, by simp [wE]⟩) (by simp [wE])
        (by simp [wE, init]) (by simp [wE, init, num1]) (by simp [init])
        (by intro p hp; left; right; simp [wE, newP, init] at hp ⊢)
    · refine Step.sync (f := 0) (a := 1) (b := 2) ⟨Or.inl (by simp [e1, mk, init, wE]), Or.inl ⟨rfl, by simp [wE]⟩⟩
        ⟨Or.inl (by simp [e1, mk, init, wE]), Or.inl ⟨rfl, by simp [wE]⟩⟩
        (by simp [e1, mk]) (fun _ w hw => ?_)
      simp at hw; subst hw; right; left; simp [wE, num1]
    · exact Step.issue (by simp [wE]) (by simp [e2, recv, e1, mk, init]) (by simp [wE])
        (by simp [wE, num1, e2, recv, e1, mk, init]) (by simp)
        (by intro x hx; left; simp [e2, recv, e1, mk, init, wE] at hx ⊢; omega)
        (by intro x hx; left; simp [e2, recv, e1, mk, init, wE] at hx ⊢; omega)
        (Set.disjoint_left.2 (by simp)) (by intro d hd; simp [e2, recv, e1, mk, init, wE] at hd)
    · exact Step.follow (d := dE) hd (Or.inr (Or.inl ⟨_, hd, by simp [dE, rk]⟩))
  · rintro ⟨b, hb, _⟩; simp [dE, rk] at hb
  · intro m hm w hw hp
    by_cases h2 : m = 2
    · subst h2
      have he : e4.ep 2 = 0 := by simp [e4, followS, e3, issueS, e2, recv, e1, mk, init, wE]
      rw [he] at hm
      have := Under.of_none hm (by simp [e4, followS, e3, issueS, e2, recv, e1, mk, init])
      omega
    · have : e4.rep m = ∅ := by
        by_cases h1 : m = 1
        · subst h1; simp [e4, followS]
        · simp [e4, followS, e3, issueS, e2, recv, e1, mk, init, h1, h2]
      rw [this] at hw; exact absurd hw (Set.notMem_empty _)

/-- **The carry brings it back.** After `delivered_lost`, device 1
commits write 8 with pair 1, carried (`carryP`); the run stays reachable with
no forwarding, and a member of the new branch holds the removed device's pair
1, which is no pair of the base but was made before the rekey. -/
theorem delivered_carried :
    Reach wE (fun _ _ _ => False) e5 ∧ e5.doc 1 = some dE ∧ e5.ep 1 = 1 ∧ 8 ∈ e5.rep 1 ∧
    1 ∈ wE.pairs 8 ∧ wE.pauth 1 ∈ dE.removed ∧ ¬ BaseP wE dE 1 ∧ wE.ptime 1 < dE.time := by
  obtain ⟨hr, hd4, -, -, he, hrem, hnb, ht, -⟩ := delivered_lost
  have hn0 : e4.doc 0 = none := by simp [e4, followS, e3, issueS, e2, recv, e1, mk, init]
  refine ⟨Reach.step hr ?_, by simpa [e5, mk] using hd4, show e4.ep 1 = 1 from he,
    by simp [e5, mk], by simp [wE], hrem, hnb, ht⟩
  refine Step.commit (m := 1) (w := 8) (by simp [wE])
    (by rw [he]; exact Or.inr (Or.inl ⟨dE, hd4, by simp [dE, rk]⟩))
    (by simp [wE]) (by simp [wE, e4, followS, e3, issueS, e2, recv, e1, mk, init])
    (by rw [he]; simp [wE, num1]) (by simp [e4, followS]) ?_
  intro p hp
  have hp1 : p = 1 := by simpa [wE] using hp
  subst hp1
  right
  simp only [carryP, Set.mem_setOf_eq]
  refine ⟨0, 7, 1, dE, ?_, by simp [wE], by rw [he]; exact Under.refl, hd4,
    fun h => absurd (Under.of_none h hn0) (by omega), show Under e4.doc 0 0 from Under.refl, ?_⟩
  · simp [e4, followS, e3, issueS, e2, recv, e1, mk, init, wE]
  · simp [dE, rk, e2, recv, e1, mk, init, wE]


end Cex

end SyncModel.Epochs
