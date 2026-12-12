import Mathlib.Data.List.Basic
import Mathlib.Logic.Function.Basic
import Mathlib.Data.Set.Basic

/-!
# U4: tabs of one browser (`web/js/1a-store.js`)

All tabs share one IndexedDB journal; each holds a replica in memory, the
replay of the journal up to the last unit it applied (`seq`). A write
(`Store.write`) runs under the Web Lock `gleanash-store`, first catches up
with the journal (`catchUp`), then issues the dot from its replica and
journals the unit in one `durability: "strict"` transaction; only then is
the durable mark raised, so until then nothing shows the new dot. A failed
transaction reloads the replica from the journal (`persist` → `load`).

The model: units (`loc` = a local commit with its dot and write, `rot`),
tabs, the lock, and what tabs showed (`X`). H5 is the shape of `persist`: a
completed transaction is in the journal, a failed or interrupted one is not.
A tab or the whole browser can die at any point (its lock is released).
What a tab shows is its replica without the pending commit (the gate).

`no_dot_twice`: no dot is journaled twice; `u4_single_writer`: no two
different writes are ever shown under one dot. `catchup_needed`: a tab that
writes under the lock without catching up first does journal a dot twice.

Without Web Locks the code opens the store in one tab only (`claimTab`: a
claim message answered within 700 ms); that relies on message delivery
within that time and is not modelled.
-/

namespace SyncModel.Tabs

inductive TU where
  | loc (a n x : Nat)
  | rot (i : Nat)
  deriving DecidableEq

structure Img where
  dev : Nat
  cnt : Nat

def stepT (I : Img) : TU → Img
  | .loc _ _ _ => ⟨I.dev, I.cnt + 1⟩
  | .rot i => ⟨i, 0⟩

def rep (l : List TU) : Img := l.foldl stepT ⟨0, 0⟩

theorem rep_snoc (l : List TU) (u : TU) : rep (l ++ [u]) = stepT (rep l) u := by
  simp [rep, List.foldl_append]

structure Tab where
  seq : Nat
  pend : Option TU

structure BW where
  J : List TU
  tabs : Nat → Option Tab
  lock : Option Nat
  X : Nat → Nat → Nat → Prop
  fresh : Nat

/-- A library just created: the first unit names the device. -/
def BW.zero : BW := ⟨[.rot 0], fun _ => none, none, fun _ _ _ => False, 1⟩

inductive TStep (catchUp : Bool) : BW → BW → Prop
  /-- A tab opens the store: `load` (replay everything). -/
  | openTab (w : BW) (t : Nat) : w.tabs t = none →
      TStep catchUp w { w with tabs := Function.update w.tabs t (some ⟨w.J.length, none⟩) }
  /-- `exclusive`: take the lock; `write` catches up first. -/
  | acquire (w : BW) (t : Nat) (tb : Tab) : w.lock = none → w.tabs t = some tb → tb.pend = none →
      TStep catchUp w { w with
        lock := some t
        tabs := Function.update w.tabs t (some ⟨if catchUp then w.J.length else tb.seq, none⟩) }
  /-- `replica.commit` on the tab's replica (not yet journaled). -/
  | commit (w : BW) (t : Nat) (tb : Tab) : w.lock = some t → w.tabs t = some tb → tb.pend = none →
      TStep catchUp w { w with
        fresh := w.fresh + 1
        tabs := Function.update w.tabs t
          (some ⟨tb.seq, some (.loc (rep (w.J.take tb.seq)).dev (rep (w.J.take tb.seq)).cnt w.fresh)⟩) }
  /-- The strict transaction completes. -/
  | persist (w : BW) (t : Nat) (tb : Tab) (u : TU) : w.lock = some t → w.tabs t = some tb →
      tb.pend = some u →
      TStep catchUp w { w with
        J := w.J ++ [u]
        tabs := Function.update w.tabs t (some ⟨w.J.length + 1, none⟩) }
  /-- It fails: the replica is reloaded from the journal. -/
  | fail (w : BW) (t : Nat) (tb : Tab) (u : TU) : w.tabs t = some tb → tb.pend = some u →
      TStep catchUp w { w with tabs := Function.update w.tabs t (some ⟨w.J.length, none⟩) }
  /-- `rotate`: a fresh id, journaled (one transaction). -/
  | rotate (w : BW) (t : Nat) (tb : Tab) : w.lock = some t → w.tabs t = some tb → tb.pend = none →
      TStep catchUp w { w with
        J := w.J ++ [.rot w.fresh]
        fresh := w.fresh + 1
        tabs := Function.update w.tabs t (some ⟨w.J.length + 1, none⟩) }
  | release (w : BW) (t : Nat) (tb : Tab) : w.lock = some t → w.tabs t = some tb → tb.pend = none →
      TStep catchUp w { w with lock := none }
  /-- Any tab shows its replica (without a pending commit), at any time. -/
  | expose (w : BW) (t : Nat) (tb : Tab) : w.tabs t = some tb →
      TStep catchUp w { w with X := fun a n x => w.X a n x ∨ TU.loc a n x ∈ w.J.take tb.seq }
  /-- A tab closes or dies; Web Locks release its lock. -/
  | closeTab (w : BW) (t : Nat) :
      TStep catchUp w { w with
        tabs := Function.update w.tabs t none
        lock := if w.lock = some t then none else w.lock }
  /-- The browser dies: every tab, every lock. -/
  | crash (w : BW) : TStep catchUp w { w with tabs := fun _ => none, lock := none }

inductive TReach (catchUp : Bool) : BW → Prop
  | zero : TReach catchUp BW.zero
  | step {w w' : BW} : TReach catchUp w → TStep catchUp w w' → TReach catchUp w'

structure TInv (w : BW) : Prop where
  seq_le : ∀ t tb, w.tabs t = some tb → tb.seq ≤ w.J.length
  holder : ∀ t, w.lock = some t → ∃ tb, w.tabs t = some tb ∧ tb.seq = w.J.length
  pend : ∀ t tb u, w.tabs t = some tb → tb.pend = some u →
    w.lock = some t ∧ ∃ x, u = .loc (rep w.J).dev (rep w.J).cnt x
  front : ∀ a n x, TU.loc a n x ∈ w.J → (a = (rep w.J).dev → n < (rep w.J).cnt) ∧ a < w.fresh
  dev_lt : (rep w.J).dev < w.fresh
  uniq : ∀ a n x y, TU.loc a n x ∈ w.J → TU.loc a n y ∈ w.J → x = y
  shown : ∀ a n x, w.X a n x → TU.loc a n x ∈ w.J

theorem upd_some' {α : Type} {fs : Nat → Option α} {p q : Nat} {a g : α}
    (h : Function.update fs p (some a) q = some g) : (q = p ∧ g = a) ∨ (q ≠ p ∧ fs q = some g) := by
  by_cases hq : q = p
  · subst hq; simp at h; exact Or.inl ⟨rfl, h.symm⟩
  · rw [Function.update_of_ne hq] at h; exact Or.inr ⟨hq, h⟩

theorem TInv.step {w w' : BW} (hi : TInv w) (hs : TStep true w w') : TInv w' := by
  cases hs with
  | openTab t ht =>
    refine { hi with seq_le := ?_, holder := ?_, pend := ?_ }
    · intro q g hq
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨_, hq⟩
      · exact le_refl _
      · exact hi.seq_le q g hq
    · intro q hq
      obtain ⟨tb, htb, hs⟩ := hi.holder q hq
      have : q ≠ t := fun h => by subst h; rw [ht] at htb; cases htb
      exact ⟨tb, by simp [Function.update_of_ne this, htb], hs⟩
    · intro q g u hq hu
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨_, hq⟩
      · cases hu
      · exact hi.pend q g u hq hu
  | acquire t tb hl ht hp =>
    refine { hi with seq_le := ?_, holder := ?_, pend := ?_ }
    · intro q g hq
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨_, hq⟩
      · exact le_refl _
      · exact hi.seq_le q g hq
    · intro q hq
      simp only [Option.some.injEq] at hq
      subst hq
      exact ⟨_, Function.update_self _ _ _, rfl⟩
    · intro q g u hq hu
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨_, hq⟩
      · cases hu
      · have := (hi.pend q g u hq hu).1; rw [hl] at this; cases this
  | commit t tb hl ht hp =>
    obtain ⟨tb', htb', hseq⟩ := hi.holder t hl
    rw [ht] at htb'; cases htb'
    refine { hi with
      seq_le := ?_, holder := ?_, pend := ?_, front := fun a n x h => ?_
      dev_lt := Nat.lt_succ_of_lt hi.dev_lt }
    · intro q g hq
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨_, hq⟩
      · exact hi.seq_le t tb ht
      · exact hi.seq_le q g hq
    · intro q hq
      rw [hl] at hq; cases hq
      exact ⟨_, Function.update_self _ _ _, hseq⟩
    · intro q g u hq hu
      rcases upd_some' hq with ⟨rfl, rfl⟩ | ⟨_, hq⟩
      · simp only [Option.some.injEq] at hu
        subst hu
        rw [hseq, List.take_length]
        exact ⟨hl, _, rfl⟩
      · exact hi.pend q g u hq hu
    · exact ⟨(hi.front a n x h).1, Nat.lt_succ_of_lt (hi.front a n x h).2⟩
  | persist t tb u hl ht hp =>
    obtain ⟨_, x, rfl⟩ := hi.pend t tb u ht hp
    have hrep : rep (w.J ++ [.loc (rep w.J).dev (rep w.J).cnt x]) = ⟨(rep w.J).dev, (rep w.J).cnt + 1⟩ := by
      rw [rep_snoc]; rfl
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro q g hq
      simp only [List.length_append, List.length_singleton]
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨_, hq⟩
      · exact le_refl _
      · have := hi.seq_le q g hq; omega
    · intro q hq
      rw [hl] at hq; cases hq
      exact ⟨_, Function.update_self _ _ _, by simp⟩
    · intro q g u hq hu
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨hne, hq⟩
      · cases hu
      · have := (hi.pend q g u hq hu).1; rw [hl] at this; cases this; exact absurd rfl hne
    · intro a n y h
      rw [hrep]
      rcases List.mem_append.1 h with h | h
      · obtain ⟨h1, h2⟩ := hi.front a n y h
        exact ⟨fun ha => Nat.lt_succ_of_lt (h1 ha), h2⟩
      · simp at h; obtain ⟨rfl, rfl, rfl⟩ := h
        exact ⟨fun _ => Nat.lt_succ_self _, hi.dev_lt⟩
    · rw [hrep]; exact hi.dev_lt
    · intro a n y z hy hz
      rcases List.mem_append.1 hy with hy1 | hy1 <;> rcases List.mem_append.1 hz with hz1 | hz1
      · exact hi.uniq a n y z hy1 hz1
      · simp at hz1; obtain ⟨rfl, rfl, rfl⟩ := hz1
        exact absurd ((hi.front _ _ y hy1).1 rfl) (Nat.lt_irrefl _)
      · simp at hy1; obtain ⟨rfl, rfl, rfl⟩ := hy1
        exact absurd ((hi.front _ _ z hz1).1 rfl) (Nat.lt_irrefl _)
      · simp at hy1 hz1; rw [hy1.2.2, hz1.2.2]
    · intro a n y h; exact List.mem_append_left _ (hi.shown a n y h)
  | fail t tb u ht hp =>
    have hl := (hi.pend t tb u ht hp).1
    refine { hi with seq_le := ?_, holder := ?_, pend := ?_ }
    · intro q g hq
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨_, hq⟩
      · exact le_refl _
      · exact hi.seq_le q g hq
    · intro q hq
      rw [hl] at hq; cases hq
      exact ⟨_, Function.update_self _ _ _, rfl⟩
    · intro q g u' hq hu
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨_, hq⟩
      · cases hu
      · exact hi.pend q g u' hq hu
  | rotate t tb hl ht hp =>
    have hrep : rep (w.J ++ [.rot w.fresh]) = ⟨w.fresh, 0⟩ := by rw [rep_snoc]; rfl
    refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro q g hq
      simp only [List.length_append, List.length_singleton]
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨_, hq⟩
      · exact le_refl _
      · have := hi.seq_le q g hq; omega
    · intro q hq
      rw [hl] at hq; cases hq
      exact ⟨_, Function.update_self _ _ _, by simp⟩
    · intro q g u hq hu
      rcases upd_some' hq with ⟨_, rfl⟩ | ⟨hne, hq⟩
      · cases hu
      · have := (hi.pend q g u hq hu).1; rw [hl] at this; cases this; exact absurd rfl hne
    · intro a n y h
      rw [hrep]
      rcases List.mem_append.1 h with h | h
      · have := (hi.front a n y h).2
        exact ⟨fun ha => by simp only at ha; omega, Nat.lt_succ_of_lt this⟩
      · simp at h
    · rw [hrep]; exact Nat.lt_succ_self _
    · intro a n y z hy hz
      rcases List.mem_append.1 hy with hy | hy
      · rcases List.mem_append.1 hz with hz | hz
        · exact hi.uniq a n y z hy hz
        · simp at hz
      · simp at hy
    · intro a n y h; exact List.mem_append_left _ (hi.shown a n y h)
  | release t tb hl ht hp =>
    refine { hi with holder := fun q hq => (by cases hq), pend := fun q g u hq hu => ?_ }
    obtain ⟨hl', _⟩ := hi.pend q g u hq hu
    rw [hl] at hl'; cases hl'
    rw [ht] at hq; cases hq; rw [hp] at hu; cases hu
  | expose t tb ht =>
    refine { hi with shown := fun a n x h => ?_ }
    rcases h with h | h
    · exact hi.shown a n x h
    · exact List.mem_of_mem_take h
  | closeTab t =>
    have hfs : ∀ q g, Function.update w.tabs t none q = some g → q ≠ t ∧ w.tabs q = some g := by
      intro q g h
      by_cases hq : q = t
      · subst hq; simp at h
      · rw [Function.update_of_ne hq] at h; exact ⟨hq, h⟩
    refine { hi with
      seq_le := fun q g hq => hi.seq_le q g (hfs q g hq).2
      holder := fun q hq => ?_, pend := fun q g u hq hu => ?_ }
    · split at hq
      · cases hq
      · rename_i hne
        obtain ⟨tb, htb, hs⟩ := hi.holder q hq
        have : q ≠ t := fun h => hne (h ▸ hq)
        exact ⟨tb, by simp [Function.update_of_ne this, htb], hs⟩
    · obtain ⟨hne, hq⟩ := hfs q g hq
      obtain ⟨hl, hx⟩ := hi.pend q g u hq hu
      refine ⟨?_, hx⟩
      rw [if_neg (by rw [hl]; simpa using hne)]; exact hl
  | crash =>
    exact { hi with
      seq_le := fun _ _ h => by cases h
      holder := fun _ h => by cases h
      pend := fun _ _ _ h => by cases h }

theorem TReach.inv {w : BW} (h : TReach true w) : TInv w := by
  induction h with
  | zero =>
    refine ⟨fun _ _ h => (by cases h), fun _ h => (by cases h), fun _ _ _ h => (by cases h), ?_,
      (by simp [BW.zero, rep, stepT]), ?_, fun _ _ _ h => h.elim⟩
    · intro a n x h; simp [BW.zero] at h
    · intro a n x y h; simp [BW.zero] at h
  | step _ hs ih => exact ih.step hs

/-- No dot is journaled twice (with different writes). -/
theorem no_dot_twice {w : BW} (h : TReach true w) {a n x y : Nat}
    (hx : TU.loc a n x ∈ w.J) (hy : TU.loc a n y ∈ w.J) : x = y :=
  h.inv.uniq a n x y hx hy

/-- **U4.** Tabs never show two different writes under one dot. -/
theorem u4_single_writer {w : BW} (h : TReach true w) {a n x y : Nat}
    (hx : w.X a n x) (hy : w.X a n y) : x = y :=
  no_dot_twice h (h.inv.shown a n x hx) (h.inv.shown a n y hy)

/-- Without the catch-up under the lock, two tabs that opened together each
journal dot `(0, 0)`. -/
theorem catchup_needed : ∃ w : BW, TReach false w ∧ ∃ a n x y, TU.loc a n x ∈ w.J ∧
    TU.loc a n y ∈ w.J ∧ x ≠ y := by
  have h1 := TReach.step (TReach.zero (catchUp := false)) (TStep.openTab _ 0 rfl)
  have h2 := TReach.step h1 (TStep.openTab _ 1 rfl)
  have h3 := TReach.step h2 (TStep.acquire _ 0 ⟨1, none⟩ rfl rfl rfl)
  have h4 := TReach.step h3 (TStep.commit _ 0 ⟨1, none⟩ rfl rfl rfl)
  have h5 := TReach.step h4 (TStep.persist _ 0 ⟨1, some (.loc 0 0 1)⟩ (.loc 0 0 1) rfl rfl rfl)
  have h6 := TReach.step h5 (TStep.release _ 0 ⟨2, none⟩ rfl rfl rfl)
  have h7 := TReach.step h6 (TStep.acquire _ 1 ⟨1, none⟩ rfl rfl rfl)
  have h8 := TReach.step h7 (TStep.commit _ 1 ⟨1, none⟩ rfl rfl rfl)
  have h9 := TReach.step h8 (TStep.persist _ 1 ⟨1, some (.loc 0 0 2)⟩ (.loc 0 0 2) rfl rfl rfl)
  exact ⟨_, h9, 0, 0, 1, 2, by simp, by simp, by decide⟩

end SyncModel.Tabs
