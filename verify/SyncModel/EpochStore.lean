import SyncModel.Store
import SyncModel.UserProps

/-!
# The store's theorems across epochs (§9 of the README, R1/R2 rows)

The store model (`Store.lean`) predates key epochs. With epochs a replica
moves in three new ways: an issuer keeps its replica and moves to the epoch
it opens (`issue`); a follower starts a fresh, empty replica in the new epoch
(`follow`, `Store::reset_replica`); and the epoch guard refuses a whole delta
or listing (`Screened`), which leaves the replica as it was. Deltas and full
reconciles happen only between replicas of one epoch (one room).

`EReach ev`: the states (epoch, replica) a device can be in, in any execution
with epochs, with the global history `ev` (one dot, one write: U1 with tagged
ids below, and no hostile forgery reaching the replica — `Epochs.r2_*`).

- `EReach.reach`: every such replica is `Store.Reach`. So, per epoch-branch
  and across it: `vers_eq` (held = `live V`), `converge` (equal vectors ⇒
  equal versions), `no_resurrection`, `concurrent_survives`, `frontier`,
  `never_deleted` hold unchanged (`epoch_vers_eq`, `epoch_converge`). The
  progress results (`sync_both_ways`, `rejoin`, `Chain.converge`) need the
  guard to accept, which `Epochs.never_screened` gives between honest
  members of one epoch (with tags screened in epoch 0 too).
- `gone_after_follow` (**E1 with disconnect**): after following, a record the
  device's old replica held is absent from a replica of the new epoch that
  holds the base only if (a) that replica has seen a delete of the record
  (a user's delete, emptying the trash, a tidy, or a delete in the base), or
  (b) it has seen no write of the record at all — so the issuer had not seen
  the held version (`¬ cov cut x`: the removed device's unsynced changes,
  or a creation by a device whose creation never reached the base),
  and nobody has re-created it in the new epoch (the follower's own creations
  are replayed: `Follow.replay_keeps`). That is the complete list.
- `tags_ok`, `ids_fresh` (**U1 with tagged ids**): with ids `(random base, epoch
  tag)`, a fresh base on every follow and rotation, rotations keeping the tag
  and commits refused under a foreign tag, every dot is written by one replica
  lifetime, and its tag is the epoch number the writer was in — the
  assumption of `admissible_tomb`.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.EpochStore

open SyncModel SyncModel.UserProps

variable {Dev Rec E : Type} [DecidableEq Dev] (ev : Dot Dev → Event Dev Rec)

/-- A device's (epoch, replica) in any execution with epochs. -/
inductive EReach (g : E) : E × State Dev → Prop
  | init : EReach g (g, init)
  | commit {e : E} {s : State Dev} {i : Dev} {r : Rec} {p : Bool} :
      EReach g (e, s) → ev ⟨i, s.V i⟩ = ⟨r, p, s.V⟩ → EReach g (e, commit ev s i r p)
  | prune {e : E} {s : State Dev} {t : Dot Dev} : EReach g (e, s) → t ∈ s.tombs → EReach g (e, prune s t)
  /-- A delta from a replica of the same epoch, accepted by the guard. -/
  | delta {e : E} {a b : State Dev} {f : VC Dev} : EReach g (e, a) → EReach g (e, b) →
      vle f a.V → vle b.H f → EReach g (e, delta ev a b f)
  /-- A full reconcile with a replica of the same epoch, accepted by the guard. -/
  | full {e : E} {a b : State Dev} : EReach g (e, a) → EReach g (e, b) → EReach g (e, full ev a b)
  /-- The issuer moves to the epoch it opens; its replica is the base. -/
  | issue {e e' : E} {s : State Dev} : EReach g (e, s) → EReach g (e', s)
  /-- A follower starts a fresh replica in the new epoch. -/
  | follow {e f : E} {s : State Dev} : EReach g (e, s) → EReach g (f, init)

theorem EReach.reach {g : E} {x : E × State Dev} (h : EReach ev g x) : Reach ev x.2 := by
  induction h with
  | init => exact Reach.init
  | commit _ hev ih => exact Reach.commit ih hev
  | prune _ ht ih => exact Reach.prune ih ht
  | delta _ _ hf hH iha ihb => exact Reach.delta iha ihb hf hH
  | full _ _ iha ihb => exact Reach.full iha ihb
  | issue _ ih => exact ih
  | follow _ _ => exact Reach.init

/-- `Reach.vers_eq` with epochs. -/
theorem epoch_vers_eq {g e : E} {s : State Dev} (h : EReach ev g (e, s)) : s.vers = live ev s.V :=
  h.reach.vers_eq

/-- `converge` with epochs: two replicas (of any epochs) with equal vectors hold
the same versions. -/
theorem epoch_converge {g e e' : E} {a b : State Dev} (ha : EReach ev g (e, a))
    (hb : EReach ev g (e', b)) (hV : a.V = b.V) : a.vers = b.vers :=
  converge ha.reach hb.reach hV

/-- `never_deleted` (E1 at the store layer) with epochs. -/
theorem epoch_never_deleted {g e : E} {s : State Dev} (h : EReach ev g (e, s)) {r : Rec}
    (hnodel : ∀ t, cov s.V t → (ev t).rid = r → (ev t).put = true) {d : Dot Dev}
    (hd : cov s.V d) (hr : (ev d).rid = r) : ∃ x ∈ s.vers, (ev x).rid = r ∧ Below ev d x :=
  never_deleted h.reach hnodel hd hr

/-- **E1 with disconnect: the complete list of losses at a follow.** `x` is a
version of record `r` that the device held before following. `s` is a
replica of the new epoch holding the base (`cut ≤ s.V`) that holds no version
of `r`. Then either `s` has seen a delete of `r`, or `s` has seen no write of
`r` at all — in particular the issuer had not seen `x`, and nobody has written
`r` in the new epoch (a creation of the follower's own is replayed, R3). -/
theorem gone_after_follow {g e : E} {s : State Dev} (hs : EReach ev g (e, s)) {cut : VC Dev}
    (hcut : vle cut s.V) {x : Dot Dev} {r : Rec} (hxr : (ev x).rid = r)
    (hgone : ∀ y ∈ s.vers, (ev y).rid ≠ r) :
    (∃ t, cov s.V t ∧ (ev t).rid = r ∧ (ev t).put = false) ∨
      ((∀ d, cov s.V d → (ev d).rid ≠ r) ∧ ¬ cov cut x) := by
  by_cases hdel : ∃ t, cov s.V t ∧ (ev t).rid = r ∧ (ev t).put = false
  · exact Or.inl hdel
  · right
    have hnodel : ∀ t, cov s.V t → (ev t).rid = r → (ev t).put = true := by
      intro t ht hr
      cases hp : (ev t).put
      · exact absurd ⟨t, ht, hr, hp⟩ hdel
      · rfl
    have hnone : ∀ d, cov s.V d → (ev d).rid ≠ r := by
      intro d hd hr
      obtain ⟨y, hy, hyr, _⟩ := epoch_never_deleted ev hs hnodel hd hr
      exact hgone y hy hyr
    exact ⟨hnone, fun hc => hnone x (cov_mono hcut hc) hxr⟩

/-! ## U1 with tagged ids -/

/-- Replica ids: a random base and an epoch tag (`<base>0<n>`). The model draws
bases from a counter (fresh); the code draws them at random without `0`. -/
structure Rid where
  base : Nat
  tag : Nat
deriving DecidableEq

/-- One device's id lifecycle: current id, epoch number, dots written so far
(each with the epoch number it was written in), next fresh base. -/
structure IdSt where
  cur : Rid
  epn : Nat
  cnt : Nat
  dots : List (Rid × Nat × Nat)   -- (id, counter, epoch number)
  next : Nat

inductive IdStep : IdSt → IdSt → Prop
  /-- `commit`: refused unless the id's tag is the epoch (`commit`'s check). -/
  | commit {s : IdSt} : s.cur.tag = s.epn →
      IdStep s { s with cnt := s.cnt + 1, dots := (s.cur, s.cnt + 1, s.epn) :: s.dots }
  /-- `rotate`: a fresh base, the same tag. -/
  | rotate {s : IdSt} : IdStep s { s with cur := ⟨s.next, s.cur.tag⟩, cnt := 0, next := s.next + 1 }
  /-- `follow` (`reset_replica`) or `issue`: a fresh base tagged with the new epoch. -/
  | follow {s : IdSt} (n : Nat) :
      IdStep s { s with cur := ⟨s.next, n⟩, epn := n, cnt := 0, next := s.next + 1 }

inductive IdReach : IdSt → Prop
  | init (b : Nat) : IdReach ⟨⟨b, 0⟩, 0, 0, [], b + 1⟩
  | step {s s' : IdSt} : IdReach s → IdStep s s' → IdReach s'

/-- Every dot written was written under a tag equal to the writer's epoch, by
an id whose base is below `next`; the current base is the last one drawn and
its own dots are counted by `cnt`. -/
theorem idreach_inv {s : IdSt} (h : IdReach s) :
    (∀ d ∈ s.dots, d.1.tag = d.2.2 ∧ d.1.base < s.next) ∧ s.cur.base < s.next ∧
      (∀ d ∈ s.dots, d.1 = s.cur → d.2.1 ≤ s.cnt) := by
  induction h with
  | init b => refine ⟨?_, ?_, ?_⟩ <;> simp
  | step _ hst ih =>
    obtain ⟨h1, h2, h3⟩ := ih
    cases hst with
    | commit ht =>
      refine ⟨?_, h2, ?_⟩
      · intro d hd
        rcases List.mem_cons.1 hd with rfl | hd
        · exact ⟨ht, h2⟩
        · exact h1 d hd
      · intro d hd hdc
        rcases List.mem_cons.1 hd with rfl | hd
        · exact le_refl _
        · exact Nat.le_succ_of_le (h3 d hd hdc)
    | rotate =>
      refine ⟨fun d hd => ⟨(h1 d hd).1, Nat.lt_succ_of_lt (h1 d hd).2⟩, by simp, ?_⟩
      intro d hd hdc
      have := (h1 d hd).2
      rw [hdc] at this; simp at this
    | follow n =>
      refine ⟨fun d hd => ⟨(h1 d hd).1, Nat.lt_succ_of_lt (h1 d hd).2⟩, by simp, ?_⟩
      intro d hd hdc
      have := (h1 d hd).2
      rw [hdc] at this; simp at this

/-- **Tags are honest.** Every dot an honest replica writes carries the epoch
it was written in (`admissible_tomb`'s assumption). -/
theorem tags_ok {s : IdSt} (h : IdReach s) : ∀ d ∈ s.dots, d.1.tag = d.2.2 :=
  fun d hd => ((idreach_inv h).1 d hd).1

/-- **No dot twice.** One device never writes two dots with the same id and
counter: each lifetime has its own base, and counters grow within one. -/
theorem ids_fresh {s : IdSt} (h : IdReach s) :
    s.dots.Pairwise (fun a b => (a.1, a.2.1) ≠ (b.1, b.2.1)) := by
  induction h with
  | init b => simp
  | @step s s' hr hst ih =>
    have hinv := idreach_inv hr
    cases hst with
    | commit ht =>
      refine List.Pairwise.cons ?_ ih
      intro d hd heq
      have h1 : s.cur = d.1 := congrArg Prod.fst heq
      have h2 : s.cnt + 1 = d.2.1 := congrArg Prod.snd heq
      have := hinv.2.2 d hd h1.symm
      omega
    | rotate => exact ih
    | follow n => exact ih

end SyncModel.EpochStore
