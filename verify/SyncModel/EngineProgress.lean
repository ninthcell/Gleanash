import SyncModel.EngineInv
import Mathlib.Tactic.Set

/-!
# Y2 (part): beliefs stay below the truth, so a delta never meets a gap

The machine sends deltas for its *belief* of the peer's vector (`opt_v`:
the last vector the peer showed, joined with everything sent since) and
pipelines them. `NG` says, for every ordered pair `a → b`:
- every delta in flight from `a` to `b` was made for a vector `b` will cover
  when it arrives: `for ≤ b.V ⊔ (the vs of the deltas ahead of it)`;
- `a`'s belief is below what `b` has or will have from the deltas in flight
  (or, while `a`'s listing is out, below that listing's vector joined with it);
- the connection is symmetric, a session that is not up is fresh and has
  nothing in flight, and while `b` has not processed `a`'s hello that hello
  is at the head of `a → b` (so `b` never drops a delta for lack of a hello).

`SReach.no_gap`: in every reachable state, the delta at the head of a
channel passes the receiver's `Gap` check. So in an honest system the
`Gap → hello` path of the machine (rate-limited to one hello per 2 s, after
which nothing retries) is never taken: no re-hello loop and no stall on it.
-/

namespace SyncModel
namespace Engine

open Classical
set_option linter.unusedSectionVars false
set_option linter.deprecated false

variable {Dev Rec N : Type} [DecidableEq Dev] [DecidableEq N] {ev : Dot Dev → Event Dev Rec}

/-- The `vs` of the deltas in a list of messages. -/
def pend : List (Msg Dev) → VC Dev
  | [] => vzero
  | .delta _ s :: l => vjoin s.V (pend l)
  | _ :: l => pend l

def IsDelta : Msg Dev → Prop
  | .delta _ _ => True
  | _ => False

theorem pend_append (l1 l2 : List (Msg Dev)) : pend (l1 ++ l2) = vjoin (pend l1) (pend l2) := by
  induction l1 with
  | nil => funext j; simp [pend, vjoin, vzero]
  | cons m l ih =>
    cases m <;> simp only [List.cons_append, pend, ih]
    funext j; simp only [vjoin]; omega

theorem pend_nodelta {l : List (Msg Dev)} (h : ∀ m ∈ l, ¬ IsDelta m) : pend l = vzero := by
  induction l with
  | nil => rfl
  | cons m l ih =>
    cases m with
    | delta f s => exact absurd trivial (h _ List.mem_cons_self)
    | _ => simp only [pend]; exact ih (fun k hk => h k (List.mem_cons_of_mem _ hk))

theorem vjoin_zero (v : VC Dev) : vjoin v vzero = v := by funext j; simp [vjoin, vzero]

theorem vle_join_mono {a b c d : VC Dev} (h1 : vle a c) (h2 : vle b d) : vle (vjoin a b) (vjoin c d) :=
  fun j => by simp only [vjoin]; have := h1 j; have := h2 j; omega

/-- `a`'s belief about `b` is below `W` (what `b` has or will have). -/
def BelOk (s : Sess Dev) (W : VC Dev) : Prop :=
  (s.fullOut = none → vle s.opt W) ∧ ∀ L, s.fullOut = some L → vle s.opt (vjoin L W)

theorem BelOk.mono {s : Sess Dev} {W W' : VC Dev} (h : BelOk s W) (hw : vle W W') : BelOk s W' :=
  ⟨fun h1 => vle_trans (h.1 h1) hw, fun L h1 => vle_trans (h.2 L h1) (vle_join_mono (vle_refl _) hw)⟩

/-- The fields of a session the belief invariant reads. -/
structure Keep (s s' : Sess Dev) : Prop where
  up : s'.up = s.up
  hello : s'.hello = s.hello
  opt : s'.opt = s.opt
  fullOut : s'.fullOut = s.fullOut
  fullIn : s'.fullIn = s.fullIn
  owe : s'.owe = s.owe
  listingDue : s'.listingDue = s.listingDue

theorem Keep.refl (s : Sess Dev) : Keep s s := ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

theorem Keep.dirty (s : Sess Dev) (b : Bool) : Keep s { s with dirty := b } :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- A handler result changes no session but the one with `x` beyond `dirty`. -/
def Others (n n' : Node Dev N) (x : N) : Prop := ∀ z, z ≠ x → Keep (n.sess z) (n'.sess z)

theorem Others.refl (n : Node Dev N) (x : N) : Others n n x := fun z _ => Keep.refl _

theorem Others.trans {n1 n2 n3 : Node Dev N} {x : N} (h1 : Others n1 n2 x) (h2 : Others n2 n3 x) :
    Others n1 n3 x := fun z hz =>
  let a := h1 z hz; let b := h2 z hz
  ⟨b.up.trans a.up, b.hello.trans a.hello, b.opt.trans a.opt, b.fullOut.trans a.fullOut,
    b.fullIn.trans a.fullIn, b.owe.trans a.owe, b.listingDue.trans a.listingDue⟩

theorem Others.setSess (n : Node Dev N) (x : N) (s : Sess Dev) :
    Others n (SyncModel.Engine.setSess n x s) x := by
  intro z hz; simp only [SyncModel.Engine.setSess, Function.update_of_ne hz]; exact Keep.refl _

theorem forward_sess (n : Node Dev N) (z : N) : Keep (n.sess z) ((forward n).sess z) := by
  simp only [forward]; split
  · exact Keep.dirty _ _
  · exact Keep.refl _

theorem Others.forward (n : Node Dev N) (x : N) : Others n (SyncModel.Engine.forward n) x :=
  fun z _ => forward_sess n z

theorem Others.sendListing (n : Node Dev N) (x : N) : Others n (sendListing n x).n x := by
  unfold SyncModel.Engine.sendListing; split
  · exact Others.setSess _ _ _
  · exact Others.setSess n x _

theorem Others.afterApply (n : Node Dev N) (x : N) (vs : VC Dev) : Others n (afterApply n x vs).n x := by
  unfold SyncModel.Engine.afterApply; dsimp only; split
  · exact Others.setSess _ _ _
  · exact (Others.setSess _ _ _).trans (Others.forward _ _)

theorem Others.compare (n : Node Dev N) (x : N) (v : VC Dev) (dg : Option (Set (Dot Dev))) :
    Others n (compare n x v dg).n x := by
  unfold SyncModel.Engine.compare; split
  · split
    · exact Others.setSess _ _ _
    · exact Others.refl _ _
  · exact Others.refl _ _

theorem Others.endCheck {n : Node Dev N} {r : Res Dev N} {x : N} (h : Others n r.n x) (fi : FullIn Dev) :
    Others n (endCheck r x fi).n x := by
  unfold SyncModel.Engine.endCheck; split
  · split
    · split
      · exact h.trans (Others.setSess _ _ _)
      · exact h.trans (Others.sendListing _ _)
    · exact h
  · exact h

theorem Others.finish (n : Node Dev N) (x : N) (fi : FullIn Dev) : Others n (finish ev n x fi).n x := by
  unfold SyncModel.Engine.finish; dsimp only; split
  · have h := (Others.setSess n x { n.sess x with fullIn := none }).trans
      (Others.afterApply ({ SyncModel.Engine.setSess n x { n.sess x with fullIn := none } with
        st := full ev (SyncModel.Engine.setSess n x { n.sess x with fullIn := none }).st fi.b }) x fi.b.V)
    split
    · exact h
    · exact h.endCheck fi
  · exact Others.setSess _ _ _

theorem Others.recv (n : Node Dev N) (x : N) (m : Msg Dev) (rh : Bool) :
    Others n (recv ev n x m rh).n x := by
  cases m with
  | hello v dg =>
    simp only [SyncModel.Engine.recv]; split
    · exact Others.setSess _ _ _
    · exact (Others.setSess _ _ _).trans (Others.compare _ _ _ _)
  | delta f b =>
    simp only [SyncModel.Engine.recv]; split
    · exact Others.refl _ _
    · split
      · exact Others.afterApply { n with st := delta ev n.st b f } x b.V
      · exact Others.refl _ _
  | ack v dg => simp only [SyncModel.Engine.recv]; exact (Others.setSess _ _ _).trans (Others.compare _ _ _ _)
  | fullReq => simp only [SyncModel.Engine.recv]; exact Others.sendListing _ _
  | listing b dg =>
    simp only [SyncModel.Engine.recv]; split
    · exact Others.refl _ _
    · split
      · exact (Others.setSess _ _ _).trans (Others.finish _ _ _)
      · exact Others.setSess _ _ _
  | want w => simp only [SyncModel.Engine.recv]; exact Others.setSess _ _ _
  | data w =>
    simp only [SyncModel.Engine.recv]; split
    · exact Others.refl _ _
    · split
      · exact Others.setSess _ _ _
      · split
        · exact Others.finish _ _ _
        · exact Others.setSess _ _ _
  | gone => simp only [SyncModel.Engine.recv]; exact Others.setSess _ _ _

/-- Listings being received come from states below the peer's vector `vx`. -/
def FiB (s : Sess Dev) (vx : VC Dev) : Prop := ∀ fi, s.fullIn = some fi → vle fi.b.V vx

/-- How a handler may change the session with its peer: `up` and `hello`
unchanged, the belief bound and the listing bound kept. -/
structure XOk (s s' : Sess Dev) (W vx : VC Dev) : Prop where
  up : s'.up = s.up
  hello : s'.hello = s.hello
  bel : BelOk s W → BelOk s' W
  fib : FiB s vx → FiB s' vx

theorem XOk.refl (s : Sess Dev) (W vx : VC Dev) : XOk s s W vx := ⟨rfl, rfl, id, id⟩

theorem XOk.trans {s1 s2 s3 : Sess Dev} {W vx : VC Dev} (h1 : XOk s1 s2 W vx) (h2 : XOk s2 s3 W vx) :
    XOk s1 s3 W vx := ⟨h2.up.trans h1.up, h2.hello.trans h1.hello, h2.bel ∘ h1.bel, h2.fib ∘ h1.fib⟩

theorem setSess_self (n : Node Dev N) (x : N) (s : Sess Dev) : (setSess n x s).sess x = s := by
  simp [setSess]

theorem XOk.sendListing (n : Node Dev N) (x : N) (W vx : VC Dev) :
    XOk (n.sess x) ((sendListing n x).n.sess x) W vx := by
  unfold SyncModel.Engine.sendListing; split
  · rw [setSess_self]
    refine ⟨rfl, rfl, fun _ => ⟨fun h => (by cases h), fun L h => ?_⟩, fun h => h⟩
    cases h; exact vle_join_left _ _
  · show XOk _ ((setSess n x _).sess x) W vx
    rw [setSess_self]; exact ⟨rfl, rfl, fun h => h, fun h => h⟩

theorem XOk.forward (n : Node Dev N) (x : N) (W vx : VC Dev) :
    XOk (n.sess x) ((forward n).sess x) W vx :=
  let k := forward_sess n x
  ⟨k.up, k.hello, fun h => by unfold BelOk; rw [k.opt, k.fullOut]; exact h,
    fun h => by unfold FiB; rw [k.fullIn]; exact h⟩

theorem XOk.afterApply (n : Node Dev N) (x : N) {vs W vx : VC Dev} (hvs : vle vs W) :
    XOk (n.sess x) ((afterApply n x vs).n.sess x) W vx := by
  have h1 : XOk (n.sess x) ((setSess n x { n.sess x with opt := vjoin (n.sess x).opt vs }).sess x)
      W vx := by
    rw [setSess_self]
    refine ⟨rfl, rfl, fun h => ⟨fun h0 => ?_, fun L h0 => ?_⟩, fun h => h⟩
    · have := h.1 h0
      intro j; simp only [vjoin]; have := this j; have := hvs j; omega
    · have := h.2 L h0
      intro j; simp only [vjoin]; have := this j; have := hvs j; simp only [vjoin] at *; omega
  unfold SyncModel.Engine.afterApply; dsimp only; split
  · exact h1
  · exact h1.trans (XOk.forward _ _ _ _)

theorem XOk.compare (n : Node Dev N) (x : N) (v : VC Dev) (dg : Option (Set (Dot Dev))) (W vx : VC Dev) :
    XOk (n.sess x) ((compare n x v dg).n.sess x) W vx := by
  unfold SyncModel.Engine.compare; split
  · split
    · rw [setSess_self]; exact ⟨rfl, rfl, fun h => h, fun h => h⟩
    · exact XOk.refl _ _ _
  · exact XOk.refl _ _ _

theorem XOk.endCheck {s : Sess Dev} {r : Res Dev N} {x : N} {W vx : VC Dev} (h : XOk s (r.n.sess x) W vx)
    (fi : FullIn Dev) : XOk s ((endCheck r x fi).n.sess x) W vx := by
  unfold SyncModel.Engine.endCheck; split
  · split
    · split
      · show XOk s ((setSess r.n x _).sess x) W vx
        rw [setSess_self]; exact h.trans ⟨rfl, rfl, fun h => h, fun h => h⟩
      · exact h.trans (XOk.sendListing _ _ _ _)
    · exact h
  · exact h

theorem XOk.finish (n : Node Dev N) (x : N) {fi : FullIn Dev} {W vx : VC Dev} (hb : vle fi.b.V W) :
    XOk (n.sess x) ((finish ev n x fi).n.sess x) W vx := by
  have h0 : XOk (n.sess x) ((setSess n x { n.sess x with fullIn := none }).sess x) W vx := by
    rw [setSess_self]; exact ⟨rfl, rfl, fun h => h, fun _ fi h => by cases h⟩
  unfold SyncModel.Engine.finish; dsimp only; split
  · have h := h0.trans (XOk.afterApply ({ SyncModel.Engine.setSess n x { n.sess x with fullIn := none } with
        st := full ev (SyncModel.Engine.setSess n x { n.sess x with fullIn := none }).st fi.b }) x
        (vx := vx) hb)
    split
    · exact h
    · exact h.endCheck fi
  · exact h0

/-- The session with the sender after handling one of its messages. -/
theorem recv_x (n : Node Dev N) (x : N) (m : Msg Dev) (rh : Bool) {W vx : VC Dev} (hW : vle vx W)
    (hm : MsgH ev vx m) (hfi : FiB (n.sess x) vx) :
    ((recv ev n x m rh).n.sess x).up = (n.sess x).up ∧
    (BelOk (n.sess x) W → BelOk ((recv ev n x m rh).n.sess x) W) ∧
    FiB ((recv ev n x m rh).n.sess x) vx ∧
    (((recv ev n x m rh).n.sess x).hello = false → (n.sess x).hello = false ∧ ∀ v dg, m ≠ .hello v dg) := by
  cases m with
  | hello v dg =>
    have hset : ((setSess n x { n.sess x with
        hello := true, opt := v, fullOut := none, listingDue := false, repairing := false,
        dirty := true }).sess x) = { n.sess x with
        hello := true, opt := v, fullOut := none, listingDue := false, repairing := false,
        dirty := true } := setSess_self _ _ _
    have key : ∀ s' : Sess Dev, XOk ({ n.sess x with
        hello := true, opt := v, fullOut := none, listingDue := false, repairing := false,
        dirty := true }) s' W vx → s'.up = (n.sess x).up ∧
        (BelOk (n.sess x) W → BelOk s' W) ∧ FiB s' vx ∧ (s'.hello = false → (n.sess x).hello = false ∧
          ∀ v' dg', Msg.hello v dg ≠ .hello v' dg') := by
      intro s' h
      refine ⟨h.up, fun _ => h.bel ⟨fun _ => vle_trans hm.1 hW, fun L h => by cases h⟩, h.fib hfi,
        fun hf => absurd (h.hello.symm.trans hf) (by simp)⟩
    simp only [SyncModel.Engine.recv]; split
    · exact key _ (by rw [hset]; exact XOk.refl _ _ _)
    · have hc := XOk.compare (setSess n x { n.sess x with
          hello := true, opt := v, fullOut := none, listingDue := false, repairing := false,
          dirty := true }) x v dg W vx
      rw [hset] at hc; exact key _ hc
  | delta f b =>
    have : XOk (n.sess x) ((recv ev n x (.delta f b) rh).n.sess x) W vx := by
      simp only [SyncModel.Engine.recv]; split
      · exact XOk.refl _ _ _
      · split
        · exact XOk.afterApply { n with st := delta ev n.st b f } x (vle_trans hm hW)
        · exact XOk.refl _ _ _
    exact ⟨this.up, this.bel, this.fib hfi, fun h => ⟨this.hello.symm.trans h, fun _ _ h => by cases h⟩⟩
  | ack v dg =>
    have : XOk (n.sess x) ((recv ev n x (.ack v dg) rh).n.sess x) W vx := by
      simp only [SyncModel.Engine.recv]
      refine XOk.trans ?_ (XOk.compare _ _ _ _ _ _)
      rw [setSess_self]
      refine ⟨rfl, rfl, fun h => ⟨fun h0 => ?_, fun L h0 => ?_⟩, fun h => h⟩
      · dsimp only at h0 ⊢
        split at h0
        · rename_i hL; obtain ⟨L, hL, hLv⟩ := hL
          have := h.2 L hL
          intro j; simp only [vjoin]; have := this j; have := hLv j; have := hm.1 j; have := hW j
          simp only [vjoin] at *; omega
        · have := h.1 h0
          intro j; simp only [vjoin]; have := this j; have := hm.1 j; have := hW j; omega
      · dsimp only at h0 ⊢
        split at h0
        · cases h0
        · have := h.2 L h0
          intro j; simp only [vjoin]; have := this j; have := hm.1 j; have := hW j
          simp only [vjoin] at *; omega
    exact ⟨this.up, this.bel, this.fib hfi, fun h => ⟨this.hello.symm.trans h, fun _ _ h => by cases h⟩⟩
  | fullReq =>
    have : XOk (n.sess x) ((recv ev n x .fullReq rh).n.sess x) W vx := by
      simp only [SyncModel.Engine.recv]; exact XOk.sendListing _ _ _ _
    exact ⟨this.up, this.bel, this.fib hfi, fun h => ⟨this.hello.symm.trans h, fun _ _ h => by cases h⟩⟩
  | listing b dg =>
    have : XOk (n.sess x) ((recv ev n x (.listing b dg) rh).n.sess x) W vx := by
      simp only [SyncModel.Engine.recv]; split
      · exact XOk.refl _ _ _
      · split
        · refine XOk.trans ?_ (XOk.finish (fi := ⟨b, dg, 0, 0, ∅⟩) _ x (vle_trans hm.1 hW))
          rw [setSess_self]; exact ⟨rfl, rfl, fun h => h, fun h => h⟩
        · rw [setSess_self]
          refine ⟨rfl, rfl, fun h => h, fun _ fi h => ?_⟩
          cases h; exact hm.1
    exact ⟨this.up, this.bel, this.fib hfi, fun h => ⟨this.hello.symm.trans h, fun _ _ h => by cases h⟩⟩
  | want w =>
    have : XOk (n.sess x) ((recv ev n x (.want w) rh).n.sess x) W vx := by
      simp only [SyncModel.Engine.recv]; rw [setSess_self]; exact ⟨rfl, rfl, fun h => h, fun h => h⟩
    exact ⟨this.up, this.bel, this.fib hfi, fun h => ⟨this.hello.symm.trans h, fun _ _ h => by cases h⟩⟩
  | data w =>
    have : XOk (n.sess x) ((recv ev n x (.data w) rh).n.sess x) W vx := by
      simp only [SyncModel.Engine.recv]; split
      · exact XOk.refl _ _ _
      · rename_i fi hfi'
        have hb : vle fi.b.V vx := hfi fi hfi'
        split
        · rw [setSess_self]; exact ⟨rfl, rfl, fun h => h, fun _ fi h => by cases h⟩
        · split
          · exact XOk.finish (fi := { fi with fetched := fi.fetched ∪ w, answered := fi.answered + 1 })
              _ x (vle_trans hb hW)
          · rw [setSess_self]
            refine ⟨rfl, rfl, fun h => h, fun _ fi' h => ?_⟩
            cases h; exact hb
    exact ⟨this.up, this.bel, this.fib hfi, fun h => ⟨this.hello.symm.trans h, fun _ _ h => by cases h⟩⟩
  | gone =>
    have : XOk (n.sess x) ((recv ev n x .gone rh).n.sess x) W vx := by
      simp only [SyncModel.Engine.recv]; rw [setSess_self]
      exact ⟨rfl, rfl, fun h => h, fun _ fi h => by cases h⟩
    exact ⟨this.up, this.bel, this.fib hfi, fun h => ⟨this.hello.symm.trans h, fun _ _ h => by cases h⟩⟩

theorem BelOk.keep {s s' : Sess Dev} {W : VC Dev} (k : Keep s s') (h : BelOk s W) : BelOk s' W := by
  unfold BelOk; rw [k.opt, k.fullOut]; exact h

theorem FiB.keep {s s' : Sess Dev} {vx : VC Dev} (k : Keep s s') (h : FiB s vx) : FiB s' vx := by
  unfold FiB; rw [k.fullIn]; exact h

theorem FiB.mono {s : Sess Dev} {v w : VC Dev} (h : FiB s v) (hv : vle v w) : FiB s w :=
  fun fi hf => vle_trans (h fi hf) hv

theorem split_app {l1 l2 ch out : List (Msg Dev)} {m : Msg Dev} (h : l1 ++ m :: l2 = ch ++ out) :
    (∃ r, ch = l1 ++ m :: r) ∨ (∃ c, l1 = ch ++ c ∧ out = c ++ m :: l2) := by
  rcases List.append_eq_append_iff.1 h with ⟨a', h1, h2⟩ | ⟨c', h1, h2⟩
  · cases a' with
    | nil => right; exact ⟨[], by simpa using h1.symm, by simpa using h2.symm⟩
    | cons a r =>
      left; simp only [List.cons_append, List.cons.injEq] at h2
      obtain ⟨rfl, -⟩ := h2; exact ⟨r, h1⟩
  · right; exact ⟨c', h1, h2⟩

/-- The belief invariant (see the file header). -/
structure NG (g : Sys Dev N) : Prop where
  self : ∀ a, ((g.node a).sess a).up = false
  sym : ∀ a b, ((g.node a).sess b).up = ((g.node b).sess a).up
  empty : ∀ a b, ((g.node a).sess b).up = false → g.ch a b = []
  act : ∀ a b, ((g.node a).sess b).up = false →
    ((g.node a).sess b).owe = [] ∧ ((g.node a).sess b).listingDue = false
  head : ∀ a b, ((g.node a).sess b).up = true → ((g.node b).sess a).hello = false →
    ∃ v dg l, g.ch a b = .hello v dg :: l
  dl : ∀ a b l1 f s l2, g.ch a b = l1 ++ .delta f s :: l2 → vle f (vjoin (g.node b).st.V (pend l1))
  bel : ∀ a b, BelOk ((g.node a).sess b) (vjoin (g.node b).st.V (pend (g.ch a b)))
  fib : ∀ a b, FiB ((g.node a).sess b) (g.node b).st.V

theorem ng_sys0 (i : N → Dev) : NG (sys0 i : Sys Dev N) where
  self _ := rfl
  sym _ _ := rfl
  empty _ _ _ := rfl
  act _ _ _ := ⟨rfl, rfl⟩
  head _ _ h := by cases h
  dl _ _ l1 f s l2 h := by
    have : (l1 ++ Msg.delta f s :: l2).length = 0 := by rw [← h]; rfl
    simp at this
  bel _ _ := ⟨fun _ => fun j => Nat.zero_le _, fun L h => by cases h⟩
  fib _ _ fi h := by cases h

/-- Steps that only change device states: vectors grow, the session fields the
invariant reads stay, channels stay. -/
theorem NG.nodes {g g' : Sys Dev N} (hg : NG g) (hch : g'.ch = g.ch)
    (hV : ∀ z, vle (g.node z).st.V (g'.node z).st.V)
    (hk : ∀ z w, Keep ((g.node z).sess w) ((g'.node z).sess w)) : NG g' where
  self a := (hk a a).up.trans (hg.self a)
  sym a b := by rw [(hk a b).up, (hk b a).up]; exact hg.sym a b
  empty a b h := by rw [hch]; exact hg.empty a b ((hk a b).up.symm.trans h)
  act a b h := by
    rw [(hk a b).owe, (hk a b).listingDue]; exact hg.act a b ((hk a b).up.symm.trans h)
  head a b h1 h2 := by
    rw [hch]; exact hg.head a b ((hk a b).up.symm.trans h1) ((hk b a).hello.symm.trans h2)
  dl a b l1 f s l2 h := by
    rw [hch] at h
    exact vle_trans (hg.dl a b l1 f s l2 h) (vle_join_mono (hV b) (vle_refl _))
  bel a b := by
    rw [hch]
    exact ((hg.bel a b).keep (hk a b)).mono (vle_join_mono (hV b) (vle_refl _))
  fib a b := ((hg.fib a b).keep (hk a b)).mono (hV b)

theorem setSess_sess (n : Node Dev N) (y : N) (s : Sess Dev) (z : N) :
    (setSess n y s).sess z = if z = y then s else n.sess z := by
  by_cases hz : z = y
  · subst hz; simp [setSess]
  · simp [setSess, Function.update_of_ne hz, hz]

theorem NG.rot {g : Sys Dev N} (hg : NG g) (x : N) (d : Dev) : NG (rotSys g x d) := by
  have hs : ∀ a b, ((rotSys g x d).node a).sess b = if a = x ∨ b = x then sess0 else (g.node a).sess b := by
    intro a b; simp only [rotSys]; split
    · rename_i h; subst h; simp
    · rename_i h; rw [setSess_sess]; simp [h]
  have hst : ∀ a, ((rotSys g x d).node a).st = (g.node a).st := by
    intro a; simp only [rotSys]; split
    · rename_i h; subst h; rfl
    · rfl
  have hc : ∀ a b, (rotSys g x d).ch a b = if a = x ∨ b = x then [] else g.ch a b := fun _ _ => rfl
  refine ⟨fun a => ?_, fun a b => ?_, fun a b h => ?_, fun a b h => ?_, fun a b h1 h2 => ?_,
    fun a b l1 f s l2 h => ?_, fun a b => ?_, fun a b => ?_⟩
  · rw [hs]; split
    · rfl
    · exact hg.self a
  · rw [hs, hs]; by_cases h1 : a = x ∨ b = x
    · rw [if_pos h1, if_pos (Or.comm.1 h1)]
    · rw [if_neg h1, if_neg (fun h => h1 (Or.comm.1 h))]; exact hg.sym a b
  · rw [hc]; split
    · rfl
    · rename_i h1; rw [hs, if_neg h1] at h; exact hg.empty a b h
  · rw [hs] at h ⊢; split
    · exact ⟨rfl, rfl⟩
    · rename_i h1; rw [if_neg h1] at h; exact hg.act a b h
  · rw [hs] at h1; split at h1
    · cases h1
    · rename_i h3; rw [hs, if_neg (fun h => h3 (Or.comm.1 h))] at h2; rw [hc, if_neg h3]
      exact hg.head a b h1 h2
  · rw [hc] at h; split at h
    · have : (l1 ++ Msg.delta f s :: l2).length = 0 := by rw [← h]; rfl
      simp at this
    · rw [hst]; exact hg.dl a b l1 f s l2 h
  · rw [hs, hc, hst]; split
    · exact ⟨fun _ => fun j => Nat.zero_le _, fun L h => by cases h⟩
    · exact hg.bel a b
  · rw [hs, hst]; split
    · intro fi h; cases h
    · exact hg.fib a b

theorem NG.down {g : Sys Dev N} (hg : NG g) (x y : N) : NG (downSys g x y) := by
  have hs : ∀ a b, ((downSys g x y).node a).sess b =
      if (a = x ∧ b = y) ∨ (a = y ∧ b = x) then sess0 else (g.node a).sess b := by
    intro a b; simp only [downSys]
    by_cases ha : a = x <;> by_cases hay : a = y <;> by_cases hbx : b = x <;> by_cases hby : b = y <;>
      simp_all [setSess_sess]
  have hst : ∀ a, ((downSys g x y).node a).st = (g.node a).st := by
    intro a; simp only [downSys]; split
    · rename_i h; subst h; rfl
    · split
      · rename_i h; subst h; rfl
      · rfl
  have hc : ∀ a b, (downSys g x y).ch a b = if (a = x ∧ b = y) ∨ (a = y ∧ b = x) then [] else g.ch a b :=
    fun _ _ => rfl
  have hsw : ∀ a b, ((a = x ∧ b = y) ∨ (a = y ∧ b = x)) ↔ ((b = x ∧ a = y) ∨ (b = y ∧ a = x)) := by
    intro a b; tauto
  refine ⟨fun a => ?_, fun a b => ?_, fun a b h => ?_, fun a b h => ?_, fun a b h1 h2 => ?_,
    fun a b l1 f s l2 h => ?_, fun a b => ?_, fun a b => ?_⟩
  · rw [hs]; split
    · rfl
    · exact hg.self a
  · rw [hs, hs]; by_cases h1 : (a = x ∧ b = y) ∨ (a = y ∧ b = x)
    · rw [if_pos h1, if_pos ((hsw a b).1 h1)]
    · rw [if_neg h1, if_neg (fun h => h1 ((hsw a b).2 h))]; exact hg.sym a b
  · rw [hc]; split
    · rfl
    · rename_i h1; rw [hs, if_neg h1] at h; exact hg.empty a b h
  · rw [hs] at h ⊢; split
    · exact ⟨rfl, rfl⟩
    · rename_i h1; rw [if_neg h1] at h; exact hg.act a b h
  · rw [hs] at h1; split at h1
    · cases h1
    · rename_i h3; rw [hs, if_neg (fun h => h3 ((hsw a b).2 h))] at h2; rw [hc, if_neg h3]
      exact hg.head a b h1 h2
  · rw [hc] at h; split at h
    · have : (l1 ++ Msg.delta f s :: l2).length = 0 := by rw [← h]; rfl
      simp at this
    · rw [hst]; exact hg.dl a b l1 f s l2 h
  · rw [hs, hc, hst]; split
    · exact ⟨fun _ => fun j => Nat.zero_le _, fun L h => by cases h⟩
    · exact hg.bel a b
  · rw [hs, hst]; split
    · intro fi h; cases h
    · exact hg.fib a b

theorem put_st_V (g : Sys Dev N) (x y : N) (n : Node Dev N) (ms : List (Msg Dev)) (z : N)
    (hst : n.st = (g.node x).st) : ((put g x y n ms).node z).st = (g.node z).st := by
  rw [put_node]; split
  · subst_vars; exact hst
  · rfl

/-- A device changes only its session with `y` (and `dirty` elsewhere), keeps
its replica, and appends `out` to `x → y`. -/
theorem NG.send {g : Sys Dev N} (hg : NG g) {x y : N} {n : Node Dev N} {out : List (Msg Dev)}
    (hst : n.st = (g.node x).st) (ho : Others (g.node x) n y)
    (hup : (n.sess y).up = ((g.node x).sess y).up) (hupT : ((g.node x).sess y).up = true)
    (hhe : (n.sess y).hello = ((g.node x).sess y).hello)
    (hbel : BelOk (n.sess y) (vjoin (vjoin (g.node y).st.V (pend (g.ch x y))) (pend out)))
    (hfib : FiB (n.sess y) (g.node y).st.V)
    (hdl : ∀ k1 f s l2, out = k1 ++ .delta f s :: l2 →
      vle f (vjoin (g.node y).st.V (pend (g.ch x y ++ k1)))) :
    NG (put g x y n out) := by
  have hxy : x ≠ y := fun h => by subst h; rw [hg.self x] at hupT; cases hupT
  have hV : ∀ z, ((put g x y n out).node z).st = (g.node z).st := fun z => put_st_V g x y n out z hst
  -- sessions
  have hs : ∀ a b, (a = x → b = y → ((put g x y n out).node a).sess b = n.sess y) ∧
      (¬ (a = x ∧ b = y) → Keep ((g.node a).sess b) (((put g x y n out).node a).sess b)) := by
    intro a b
    refine ⟨fun ha hb => by subst ha hb; rw [put_node, if_pos rfl], fun hab => ?_⟩
    rw [put_node]; split
    · rename_i ha; subst ha; exact ho b (fun hb => hab ⟨rfl, hb⟩)
    · exact Keep.refl _
  have hc : ∀ a b, (put g x y n out).ch a b = if a = x ∧ b = y then g.ch a b ++ out else g.ch a b :=
    fun a b => put_ch g x y n out a b
  refine ⟨fun a => ?_, fun a b => ?_, fun a b h => ?_, fun a b h => ?_, fun a b h1 h2 => ?_,
    fun a b l1 f s l2 h => ?_, fun a b => ?_, fun a b => ?_⟩
  · exact ((hs a a).2 (fun h => hxy (h.1.symm.trans h.2))).up.trans (hg.self a)
  · by_cases h1 : a = x ∧ b = y
    · obtain ⟨rfl, rfl⟩ := h1
      rw [(hs a b).1 rfl rfl, hup, ((hs b a).2 (fun h => hxy h.1.symm)).up]; exact hg.sym a b
    · by_cases h2 : b = x ∧ a = y
      · obtain ⟨rfl, rfl⟩ := h2
        rw [(hs b a).1 rfl rfl, hup, ((hs a b).2 (fun h => hxy h.1.symm)).up]; exact hg.sym a b
      · rw [((hs a b).2 h1).up, ((hs b a).2 h2).up]; exact hg.sym a b
  · rw [hc]; split
    · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
      rw [(hs a b).1 rfl rfl, hup, hupT] at h; cases h
    · rename_i hab; exact hg.empty a b (((hs a b).2 hab).up.symm.trans h)
  · by_cases hab : a = x ∧ b = y
    · obtain ⟨rfl, rfl⟩ := hab; rw [(hs a b).1 rfl rfl, hup, hupT] at h; cases h
    · have k := (hs a b).2 hab; rw [k.owe, k.listingDue]; exact hg.act a b (k.up.symm.trans h)
  · rw [hc]
    by_cases hab : a = x ∧ b = y
    · obtain ⟨rfl, rfl⟩ := hab
      rw [if_pos ⟨rfl, rfl⟩]
      have h2' : ((g.node b).sess a).hello = false :=
        ((hs b a).2 (fun h => hxy h.1.symm)).hello.symm.trans h2
      obtain ⟨v, dg, l, hl⟩ := hg.head a b hupT h2'
      exact ⟨v, dg, l ++ out, by rw [hl]; rfl⟩
    · rw [if_neg hab]
      have h1' := ((hs a b).2 hab).up.symm.trans h1
      by_cases hba : b = x ∧ a = y
      · obtain ⟨rfl, rfl⟩ := hba
        rw [(hs b a).1 rfl rfl, hhe] at h2; exact hg.head a b h1' h2
      · exact hg.head a b h1' (((hs b a).2 hba).hello.symm.trans h2)
  · rw [hV]; rw [hc] at h; split at h
    · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
      rcases split_app h.symm with ⟨r, hr⟩ | ⟨c, hc1, hc2⟩
      · exact hg.dl a b l1 f s r hr
      · subst hc1; exact hdl c f s l2 hc2
    · exact hg.dl a b l1 f s l2 h
  · rw [hV, hc]; split
    · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
      rw [(hs a b).1 rfl rfl, pend_append]
      have : vjoin (g.node b).st.V (vjoin (pend (g.ch a b)) (pend out)) =
          vjoin (vjoin (g.node b).st.V (pend (g.ch a b))) (pend out) := by
        funext j; simp only [vjoin]; omega
      rw [this]; exact hbel
    · rename_i hab; exact (hg.bel a b).keep ((hs a b).2 hab)
  · rw [hV]
    by_cases hab : a = x ∧ b = y
    · obtain ⟨rfl, rfl⟩ := hab; rw [(hs a b).1 rfl rfl]; exact hfib
    · exact (hg.fib a b).keep ((hs a b).2 hab)

theorem NG.sendRes {g : Sys Dev N} (hg : NG g) {x y : N} {r : Res Dev N}
    (hst : r.n.st = (g.node x).st) (ho : Others (g.node x) r.n y)
    (hup : (r.n.sess y).up = ((g.node x).sess y).up) (hupT : ((g.node x).sess y).up = true)
    (hhe : (r.n.sess y).hello = ((g.node x).sess y).hello)
    (hbel : BelOk (r.n.sess y) (vjoin (vjoin (g.node y).st.V (pend (g.ch x y))) (pend r.out)))
    (hfib : FiB (r.n.sess y) (g.node y).st.V)
    (hdl : ∀ k1 f s l2, r.out = k1 ++ .delta f s :: l2 →
      vle f (vjoin (g.node y).st.V (pend (g.ch x y ++ k1)))) :
    NG (put g x y r.n r.out) := hg.send hst ho hup hupT hhe hbel hfib hdl

theorem nodelta_dl {out : List (Msg Dev)} (h : ∀ m ∈ out, ¬ IsDelta m) (W : List (Msg Dev) → VC Dev) :
    ∀ k1 f s l2, out = k1 ++ .delta f s :: l2 → vle f (W k1) := by
  intro k1 f s l2 he
  exact absurd trivial (h (.delta f s) (by rw [he]; simp))

theorem NG.listing {g : Sys Dev N} (hg : NG g) {x y : N} (hupT : ((g.node x).sess y).up = true) :
    NG (put g x y (sendListing (g.node x) y).n (sendListing (g.node x) y).out) := by
  have hx := XOk.sendListing (g.node x) y (vjoin (g.node y).st.V (pend (g.ch x y))) (g.node y).st.V
  have hout : ∀ m ∈ (sendListing (g.node x) y).out, ¬ IsDelta m := by
    unfold sendListing; split
    · intro m hm; simp only [List.mem_singleton] at hm; subst hm; exact id
    · intro m hm; cases hm
  refine hg.sendRes (sendListing_st _ _) (Others.sendListing _ _) hx.up hupT hx.hello ?_ (hx.fib (hg.fib x y))
    (nodelta_dl hout _)
  rw [pend_nodelta hout, vjoin_zero]; exact hx.bel (hg.bel x y)

theorem NG.tick {g : Sys Dev N} (hg : NG g) {x y : N} (hupT : ((g.node x).sess y).up = true)
    (hfo : ((g.node x).sess y).fullOut = none) :
    NG (put g x y (tickRes (g.node x) y).n (tickRes (g.node x) y).out) := by
  have hb := hg.bel x y
  unfold tickRes
  split
  · exact hg.sendRes rfl (fun z _ => Keep.refl _) rfl hupT rfl
      (by simp only [pend, vjoin_zero]; exact hb) (hg.fib x y) (by intro k1 f s l2 h; simp at h)
  · split
    · exact hg.listing hupT
    · split
      · refine hg.sendRes rfl (Others.setSess _ _ _) (by rw [setSess_self]) hupT (by rw [setSess_self])
          ?_ (by rw [setSess_self]; exact hg.fib x y) (by intro k1 f s l2 h; simp at h)
        rw [setSess_self]; simp only [pend, vjoin_zero]; exact hb
      · rename_i hH hV
        refine hg.sendRes rfl (Others.setSess _ _ _) (by rw [setSess_self]) hupT (by rw [setSess_self])
          ?_ (by rw [setSess_self]; exact hg.fib x y) ?_
        · rw [setSess_self]
          refine ⟨fun _ => ?_, fun L h => by simp only at h; rw [hfo] at h; cases h⟩
          exact vle_join_mono (hb.1 hfo) (by simp only [pend]; rw [vjoin_zero]; exact vle_refl _)
        · intro k1 f s l2 h
          have hk : k1 = [] := by
            cases k1 with
            | nil => rfl
            | cons a r => simp at h
          subst hk
          simp only [List.nil_append, List.cons.injEq, Msg.delta.injEq] at h
          obtain ⟨⟨rfl, rfl⟩, -⟩ := h
          rw [List.append_nil]; exact hb.1 hfo

theorem NG.serve {g : Sys Dev N} (hg : NG g) {x y : N} {w : Set (Dot Dev)}
    {rest : List (Set (Dot Dev))} (hw : ((g.node x).sess y).owe = w :: rest) :
    NG (put g x y (serveRes (g.node x) y w rest).n (serveRes (g.node x) y w rest).out) := by
  have hupT : ((g.node x).sess y).up = true := by
    by_contra h; rw [Bool.not_eq_true] at h; rw [(hg.act x y h).1] at hw; cases hw
  have hb := hg.bel x y
  unfold serveRes
  split
  · have hout : ∀ m ∈ [if w ⊆ (g.node x).st.vers then Msg.data w else (Msg.gone : Msg Dev)],
        ¬ IsDelta m := by
      intro m hm; simp only [List.mem_singleton] at hm; subst hm; split <;> exact id
    refine hg.sendRes rfl (Others.setSess _ _ _) (by rw [setSess_self]) hupT (by rw [setSess_self])
      ?_ (by rw [setSess_self]; exact hg.fib x y) (nodelta_dl hout _)
    rw [setSess_self, pend_nodelta hout, vjoin_zero]; exact hb
  · exact hg.sendRes rfl (fun z _ => Keep.refl _) rfl hupT rfl
      (by simp only [pend, vjoin_zero]; exact hb) (hg.fib x y) (by intro k1 f s l2 h; simp at h)

theorem NG.stall {g : Sys Dev N} (hg : NG g) {x y : N} (hupT : ((g.node x).sess y).up = true) :
    NG (put g x y (stallRes (g.node x) y).n (stallRes (g.node x) y).out) := by
  have hout : ∀ m ∈ (stallRes (g.node x) y).out, ¬ IsDelta m := by
    intro m hm; simp only [stallRes, List.mem_singleton] at hm; subst hm; exact id
  refine hg.sendRes rfl (Others.setSess _ _ _) (by simp only [stallRes]; rw [setSess_self]) hupT
    (by simp only [stallRes]; rw [setSess_self]) ?_ ?_ (nodelta_dl hout _)
  · rw [pend_nodelta hout, vjoin_zero]; simp only [stallRes]; rw [setSess_self]; exact hg.bel x y
  · simp only [stallRes]; rw [setSess_self]; intro fi h; cases h

/-- No delta in a list. -/
def NoD (l : List (Msg Dev)) : Prop := ∀ k ∈ l, ¬ IsDelta k

theorem NoD.nil : NoD ([] : List (Msg Dev)) := fun _ h => by cases h

theorem NoD.single {m : Msg Dev} (h : ¬ IsDelta m) : NoD [m] := by
  intro k hk; simp only [List.mem_singleton] at hk; subst hk; exact h

theorem NoD.append {l1 l2 : List (Msg Dev)} (h1 : NoD l1) (h2 : NoD l2) : NoD (l1 ++ l2) := by
  intro k hk; rcases List.mem_append.1 hk with h | h
  · exact h1 k h
  · exact h2 k h

theorem NoD.sendListing (n : Node Dev N) (y : N) : NoD (sendListing n y).out := by
  unfold SyncModel.Engine.sendListing; split
  · exact NoD.single id
  · exact NoD.nil

theorem NoD.afterApply (n : Node Dev N) (x : N) (vs : VC Dev) : NoD (afterApply n x vs).out := by
  unfold SyncModel.Engine.afterApply; dsimp only; split
  · exact NoD.nil
  · exact NoD.single id

theorem NoD.compare (n : Node Dev N) (x : N) (v : VC Dev) (dg : Option (Set (Dot Dev))) :
    NoD (compare n x v dg).out := by
  unfold SyncModel.Engine.compare; split
  · split
    · exact NoD.single id
    · exact NoD.nil
  · exact NoD.nil

theorem NoD.endCheck {r : Res Dev N} (h : NoD r.out) (x : N) (fi : FullIn Dev) :
    NoD (endCheck r x fi).out := by
  unfold SyncModel.Engine.endCheck; split
  · split
    · split
      · exact h
      · exact h.append (NoD.sendListing _ _)
    · exact h
  · exact h

theorem NoD.finish (n : Node Dev N) (x : N) (fi : FullIn Dev) : NoD (finish ev n x fi).out := by
  unfold SyncModel.Engine.finish; dsimp only; split
  · split
    · exact NoD.afterApply _ _ _
    · exact (NoD.afterApply _ _ _).endCheck x fi
  · exact NoD.single id

theorem NoD.recv (n : Node Dev N) (x : N) (m : Msg Dev) (rh : Bool) : NoD (recv ev n x m rh).out := by
  have hh : NoD (if rh then [helloOf n] else []) := by
    cases rh
    · exact NoD.nil
    · exact NoD.single id
  cases m with
  | hello v dg =>
    simp only [SyncModel.Engine.recv]; split
    · exact NoD.nil
    · exact NoD.compare _ _ _ _
  | delta f b =>
    simp only [SyncModel.Engine.recv]; split
    · exact NoD.nil
    · split
      · exact NoD.afterApply _ _ _
      · exact hh
  | ack v dg => simp only [SyncModel.Engine.recv]; exact NoD.compare _ _ _ _
  | fullReq => simp only [SyncModel.Engine.recv]; exact NoD.sendListing _ _
  | listing b dg =>
    simp only [SyncModel.Engine.recv]; split
    · exact NoD.nil
    · split
      · exact NoD.finish _ _ _
      · exact NoD.single id
  | want w => simp only [SyncModel.Engine.recv]; exact NoD.nil
  | data w =>
    simp only [SyncModel.Engine.recv]; split
    · exact NoD.nil
    · split
      · exact hh
      · split
        · exact NoD.finish _ _ _
        · exact NoD.nil
  | gone => simp only [SyncModel.Engine.recv]; exact NoD.single id

theorem NG.up {g : Sys Dev N} (hg : NG g) {x y : N} (hxy : x ≠ y) : NG (upSys g x y) := by
  have hs : ∀ a b, ((upSys g x y).node a).sess b =
      if (a = x ∧ b = y) ∨ (a = y ∧ b = x) then { up := true } else (g.node a).sess b := by
    intro a b; simp only [upSys]
    by_cases ha : a = x <;> by_cases hay : a = y <;> by_cases hbx : b = x <;> by_cases hby : b = y <;>
      simp_all [setSess_sess, askFlush] <;> split <;> simp_all [setSess_sess]
  have hst : ∀ a, ((upSys g x y).node a).st = (g.node a).st := by
    intro a; simp only [upSys]; split
    · rename_i h; subst h; exact askFlush_st _
    · split
      · rename_i h; subst h; exact askFlush_st _
      · rfl
  have hc : ∀ a b, (upSys g x y).ch a b = if a = x ∧ b = y then [helloOf (g.node x)]
      else if a = y ∧ b = x then [helloOf (g.node y)] else g.ch a b := fun _ _ => rfl
  have hsw : ∀ a b, ((a = x ∧ b = y) ∨ (a = y ∧ b = x)) ↔ ((b = x ∧ a = y) ∨ (b = y ∧ a = x)) := by
    intro a b; tauto
  have nod : ∀ (h : Msg Dev) l1 f s l2, ¬ IsDelta h → [h] ≠ l1 ++ .delta f s :: l2 := by
    intro h l1 f s l2 hd he
    exact NoD.single hd (.delta f s) (by rw [he]; simp) trivial
  refine ⟨fun a => ?_, fun a b => ?_, fun a b h => ?_, fun a b h => ?_, fun a b h1 h2 => ?_,
    fun a b l1 f s l2 h => ?_, fun a b => ?_, fun a b => ?_⟩
  · rw [hs, if_neg (by rintro (⟨rfl, h⟩ | ⟨rfl, h⟩) <;> simp_all)]; exact hg.self a
  · rw [hs, hs]; by_cases h1 : (a = x ∧ b = y) ∨ (a = y ∧ b = x)
    · rw [if_pos h1, if_pos ((hsw a b).1 h1)]
    · rw [if_neg h1, if_neg (fun h => h1 ((hsw a b).2 h))]; exact hg.sym a b
  · rw [hs] at h; split at h
    · cases h
    · rename_i h1; rw [hc, if_neg (fun h => h1 (Or.inl h)), if_neg (fun h => h1 (Or.inr h))]
      exact hg.empty a b h
  · rw [hs] at h ⊢; split at h
    · cases h
    · rename_i h1; rw [if_neg h1]; exact hg.act a b h
  · rw [hc]
    by_cases hab : a = x ∧ b = y
    · rw [if_pos hab]; exact ⟨_, _, [], rfl⟩
    · rw [if_neg hab]; by_cases hab' : a = y ∧ b = x
      · rw [if_pos hab']; exact ⟨_, _, [], rfl⟩
      · rw [if_neg hab']
        have h1' : ((g.node a).sess b).up = true := by
          rw [hs, if_neg (by tauto)] at h1; exact h1
        have h2' : ((g.node b).sess a).hello = false := by
          rw [hs, if_neg (by tauto)] at h2; exact h2
        exact hg.head a b h1' h2'
  · rw [hc] at h
    split at h
    · exact absurd h (nod _ _ _ _ _ (by simp [IsDelta, helloOf]))
    · split at h
      · exact absurd h (nod _ _ _ _ _ (by simp [IsDelta, helloOf]))
      · rw [hst]; exact hg.dl a b l1 f s l2 h
  · rw [hs, hc, hst]; split
    · exact ⟨fun _ => fun j => Nat.zero_le _, fun L h => by cases h⟩
    · rename_i h1; rw [if_neg (fun h => h1 (Or.inl h)), if_neg (fun h => h1 (Or.inr h))]
      exact hg.bel a b
  · rw [hs, hst]; split
    · intro fi h; cases h
    · exact hg.fib a b

theorem recv_delta_V (n : Node Dev N) (x : N) (f : VC Dev) (b : State Dev) (rh : Bool)
    (hh : (n.sess x).hello = true) (hf : vle f n.st.V) :
    (recv ev n x (.delta f b) rh).n.st.V = vjoin n.st.V b.V := by
  simp only [SyncModel.Engine.recv, hh, Bool.true_eq_false, if_false, if_pos hf]
  rw [afterApply_st]; rfl

/-- Delivering the head `m` of `x → y`. -/
theorem NG.deliver {g : Sys Dev N} (hg : NG g) (hon : Hon ev g) {x y : N} {m : Msg Dev}
    {rest : List (Msg Dev)} {rh : Bool} (hxy : x ≠ y) (hch : g.ch x y = m :: rest) :
    NG (put ⟨g.node, chSet g.ch x y rest⟩ y x (recv ev (g.node y) x m rh).n
      (recv ev (g.node y) x m rh).out) := by
  set r := recv ev (g.node y) x m rh with hr
  set g2 := put ⟨g.node, chSet g.ch x y rest⟩ y x r.n r.out with hg2
  have hyx : y ≠ x := fun h => hxy h.symm
  have hupxy : ((g.node x).sess y).up = true := by
    by_contra h; rw [Bool.not_eq_true] at h; rw [hg.empty x y h] at hch; cases hch
  have hupyx : ((g.node y).sess x).up = true := (hg.sym y x).trans hupxy
  have hmh : MsgH ev (g.node x).st.V m := hon.ch x y m (by rw [hch]; exact List.mem_cons_self)
  have hrx := recv_x (ev := ev) (g.node y) x m rh (W := vjoin (g.node x).st.V (pend (g.ch y x)))
    (vle_join_left _ _) hmh (hg.fib y x)
  have ho := Others.recv (ev := ev) (g.node y) x m rh
  have hout : NoD r.out := NoD.recv _ _ _ _
  have hVy : vle (g.node y).st.V r.n.st.V :=
    (recv_spec (hon.good.st y) (hon.good.fi y) x (hon.good.ch x y m (by rw [hch]; exact List.mem_cons_self))
      rh).1.vle
  -- what the delivered message adds to the receiver
  have hpend : ∀ l, vle (vjoin (g.node y).st.V (pend (m :: l))) (vjoin r.n.st.V (pend l)) := by
    intro l
    cases m with
    | delta f s =>
      have hhel : ((g.node y).sess x).hello = true := by
        by_contra h; rw [Bool.not_eq_true] at h
        obtain ⟨v, dg, l', hl⟩ := hg.head x y hupxy h
        rw [hch] at hl; cases hl
      have hf : vle f (g.node y).st.V := by
        have := hg.dl x y [] f s rest (by rw [hch]; rfl)
        simp only [pend] at this; rw [vjoin_zero] at this; exact this
      rw [hr, recv_delta_V _ _ _ _ _ hhel hf]
      intro j; simp only [pend, vjoin]; omega
    | _ => exact vle_join_mono hVy (vle_refl _)
  -- the new system, pointwise
  have hnode : ∀ a, g2.node a = if a = y then r.n else g.node a := fun a => put_node _ _ _ _ _ a
  have hchan : ∀ a b, g2.ch a b = if a = y ∧ b = x then g.ch y x ++ r.out
      else if a = x ∧ b = y then rest else g.ch a b := by
    intro a b; rw [hg2, put_ch]; simp only [chSet_apply]
    by_cases h1 : a = y ∧ b = x
    · obtain ⟨rfl, rfl⟩ := h1; simp [hxy]
    · rw [if_neg h1, if_neg h1]
  have hV : ∀ a, vle (g.node a).st.V (g2.node a).st.V := by
    intro a; rw [hnode]; split
    · subst_vars; exact hVy
    · exact vle_refl _
  have hVx : (g2.node x).st.V = (g.node x).st.V := by rw [hnode, if_neg hxy]
  have hVyy : (g2.node y).st.V = r.n.st.V := by rw [hnode, if_pos rfl]
  have hsx : (g2.node y).sess x = r.n.sess x := by rw [hnode, if_pos rfl]
  have hk : ∀ a b, ¬ (a = y ∧ b = x) → Keep ((g.node a).sess b) ((g2.node a).sess b) := by
    intro a b hab; rw [hnode]; split
    · subst_vars; exact ho b (fun h => hab ⟨rfl, h⟩)
    · exact Keep.refl _
  have hup : ∀ a b, ((g2.node a).sess b).up = ((g.node a).sess b).up := by
    intro a b; by_cases hab : a = y ∧ b = x
    · obtain ⟨rfl, rfl⟩ := hab; rw [hsx]; exact hrx.1
    · exact (hk a b hab).up
  refine ⟨fun a => ?_, fun a b => ?_, fun a b h => ?_, fun a b h => ?_, fun a b h1 h2 => ?_,
    fun a b l1 f s l2 h => ?_, fun a b => ?_, fun a b => ?_⟩
  · rw [hup]; exact hg.self a
  · rw [hup, hup]; exact hg.sym a b
  · rw [hup] at h; rw [hchan]
    split
    · rename_i hab; obtain ⟨rfl, rfl⟩ := hab; rw [hupyx] at h; cases h
    · split
      · rename_i _ hab; obtain ⟨rfl, rfl⟩ := hab; rw [hupxy] at h; cases h
      · exact hg.empty a b h
  · rw [hup] at h
    have hab : ¬ (a = y ∧ b = x) := by rintro ⟨rfl, rfl⟩; rw [hupyx] at h; cases h
    rw [(hk a b hab).owe, (hk a b hab).listingDue]; exact hg.act a b h
  · rw [hup] at h1; rw [hchan]
    split
    · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
      have h2' : ((g.node b).sess a).hello = false := by
        rw [← (hk b a (fun h => hxy h.1)).hello]; exact h2
      obtain ⟨v, dg, l, hl⟩ := hg.head a b h1 h2'
      exact ⟨v, dg, l ++ r.out, by rw [hl]; rfl⟩
    · split
      · rename_i _ hab; obtain ⟨rfl, rfl⟩ := hab
        rw [hsx] at h2
        obtain ⟨h3, h4⟩ := hrx.2.2.2 h2
        obtain ⟨v, dg, l, hl⟩ := hg.head a b h1 h3
        rw [hch] at hl; cases hl; exact absurd rfl (h4 v dg)
      · rename_i hab1 hab2
        have hba : ¬ (b = y ∧ a = x) := fun h => hab2 ⟨h.2, h.1⟩
        exact hg.head a b h1 ((hk b a hba).hello.symm.trans h2)
  · rw [hchan] at h
    split at h
    · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
      rcases split_app h.symm with ⟨r', hr'⟩ | ⟨c, -, hc2⟩
      · rw [hVx]; exact hg.dl a b l1 f s r' hr'
      · exact absurd trivial (hout (.delta f s) (by rw [hc2]; simp))
    · split at h
      · rename_i _ hab; obtain ⟨rfl, rfl⟩ := hab
        have := hg.dl a b (m :: l1) f s l2 (by rw [hch, h]; rfl)
        rw [hVyy]; exact vle_trans this (hpend l1)
      · exact vle_trans (hg.dl a b l1 f s l2 h) (vle_join_mono (hV b) (vle_refl _))
  · rw [hchan]
    split
    · rename_i hab; obtain ⟨rfl, rfl⟩ := hab
      rw [hsx, hVx, pend_append, pend_nodelta hout, vjoin_zero]; exact hrx.2.1 (hg.bel a b)
    · split
      · rename_i hab1 hab; obtain ⟨rfl, rfl⟩ := hab
        rw [hVyy]
        have := (hg.bel a b).keep (hk a b hab1)
        rw [hch] at this; exact this.mono (hpend rest)
      · rename_i hab1 _
        exact ((hg.bel a b).keep (hk a b hab1)).mono (vle_join_mono (hV b) (vle_refl _))
  · by_cases hab : a = y ∧ b = x
    · obtain ⟨rfl, rfl⟩ := hab; rw [hsx, hVx]; exact hrx.2.2.1
    · exact ((hg.fib a b).keep (hk a b hab)).mono (hV b)

theorem NG.step {g g' : Sys Dev N} (hg : NG g) (hon : Hon ev g) (hs : Step ev g g') : NG g' := by
  have hvle := hs.vle hon.good
  cases hs with
  | @commit x r p _ _ =>
    refine hg.nodes rfl hvle (fun z w => ?_)
    simp only [setNode]; by_cases hz : z = x
    · subst hz; simp only [Function.update_self, commitNode]; exact forward_sess _ w
    · simp only [Function.update_of_ne hz]; exact Keep.refl _
  | @prune x t _ =>
    refine hg.nodes rfl hvle (fun z w => ?_)
    simp only [setNode]; by_cases hz : z = x
    · subst hz; simp only [Function.update_self]; exact Keep.refl _
    · simp only [Function.update_of_ne hz]; exact Keep.refl _
  | @durable x =>
    refine hg.nodes rfl hvle (fun z w => ?_)
    simp only [setNode]; by_cases hz : z = x
    · subst hz; simp only [Function.update_self]; exact Keep.refl _
    · simp only [Function.update_of_ne hz]; exact Keep.refl _
  | @up x y hxy _ _ => exact hg.up hxy
  | @down x y => exact hg.down x y
  | @rotate x d _ => exact hg.rot x d
  | @tick x y hu _ _ hfo => exact hg.tick hu hfo
  | @serve x y w rest hw => exact hg.serve hw
  | @listDue x y hl _ =>
    have hupT : ((g.node x).sess y).up = true := by
      by_contra h; rw [Bool.not_eq_true] at h; rw [(hg.act x y h).2] at hl; cases hl
    exact hg.listing hupT
  | @stall x y hu => exact hg.stall hu
  | @deliver x y m rest rh d hxy hch _ =>
    unfold deliverSys; dsimp only
    have h2 := hg.deliver hon (rh := rh) hxy hch
    split
    · exact h2.rot y d
    · exact h2

theorem SReach.ng {g : Sys Dev N} (h : SReach ev g) : NG g := by
  induction h with
  | init i => exact ng_sys0 i
  | step hr hs ih => exact ih.step hr.hon hs

/-- **No gap, ever.** In every reachable state, a delta at the head of a
channel reaches a receiver that has the sender's hello and whose vector
covers the delta's `for`: it is applied, never answered with a re-hello. -/
theorem SReach.no_gap {g : Sys Dev N} (h : SReach ev g) {x y : N} {f : VC Dev} {s : State Dev}
    {rest : List (Msg Dev)} (hch : g.ch x y = .delta f s :: rest) :
    ((g.node y).sess x).hello = true ∧ vle f (g.node y).st.V := by
  have hg := h.ng
  have hupxy : ((g.node x).sess y).up = true := by
    by_contra h; rw [Bool.not_eq_true] at h; rw [hg.empty x y h] at hch; cases hch
  refine ⟨?_, ?_⟩
  · by_contra hh; rw [Bool.not_eq_true] at hh
    obtain ⟨v, dg, l, hl⟩ := hg.head x y hupxy hh
    rw [hch] at hl; cases hl
  · have := hg.dl x y [] f s rest (by rw [hch]; rfl)
    simp only [pend] at this; rw [vjoin_zero] at this; exact this

/-- Hence delivering it never re-hellos: the receiver's handler is the apply. -/
theorem SReach.deliver_delta {g : Sys Dev N} (h : SReach ev g) {x y : N} {f : VC Dev}
    {s : State Dev} {rest : List (Msg Dev)} (hch : g.ch x y = .delta f s :: rest) (rh : Bool) :
    recv ev (g.node y) x (.delta f s) rh =
      afterApply { g.node y with st := delta ev (g.node y).st s f } x s.V := by
  obtain ⟨hh, hf⟩ := h.no_gap hch
  simp only [SyncModel.Engine.recv, hh, Bool.true_eq_false, if_false, if_pos hf]

/-! ## Quiescence: nothing in flight, nothing due ⇒ equal vectors

`Due n`: every ready session (`up`, peer's hello received) that is not dirty
already believes the peer has all of `n`'s vector. Together with `NG.bel` a
quiet connection (nothing in flight, no listing out, no delta due) has equal
vectors on both ends. -/

/-- A ready session that has no delta due believes the peer has my whole vector. -/
def Due (n : Node Dev N) : Prop :=
  ∀ z, (n.sess z).up = true → (n.sess z).hello = true → (n.sess z).dirty = false →
    vle n.st.V (n.sess z).opt

theorem Due.setSess {n : Node Dev N} (h : Due n) {y : N} {s : Sess Dev}
    (hs : s.up = true → s.hello = true → s.dirty = false → vle n.st.V s.opt) :
    Due (SyncModel.Engine.setSess n y s) := by
  intro z h1 h2 h3; rw [setSess_sess] at h1 h2 h3 ⊢; split at h1
  · rw [if_pos ‹_›] at h2 h3 ⊢; exact hs h1 h2 h3
  · rw [if_neg ‹_›] at h2 h3 ⊢; exact h z h1 h2 h3

/-- After `forward`, every ready session is dirty: any vector is fine. -/
theorem Due.forward (n : Node Dev N) : Due (SyncModel.Engine.forward n) := by
  intro z h1 h2 h3; simp only [SyncModel.Engine.forward] at h1 h2 h3 ⊢
  split at h3
  · cases h3
  · rename_i hr; exact absurd ⟨by split at h1 <;> simp_all, by split at h2 <;> simp_all⟩ hr

theorem Due.sendListing {n : Node Dev N} (h : Due n) (y : N) : Due (sendListing n y).n := by
  unfold SyncModel.Engine.sendListing; split
  · exact h.setSess (fun _ _ _ => vle_refl _)
  · exact fun z => (h.setSess (y := y) (s := { n.sess y with listingDue := true })
      (fun h1 h2 h3 => h y h1 h2 h3)) z

theorem Due.compare {n : Node Dev N} (h : Due n) (x : N) (v : VC Dev) (dg : Option (Set (Dot Dev))) :
    Due (compare n x v dg).n := by
  unfold SyncModel.Engine.compare; split
  · split
    · exact h.setSess (fun h1 h2 h3 => h x h1 h2 h3)
    · exact h
  · exact h

theorem Due.afterApply (n : Node Dev N) (x : N) (vs : VC Dev) (hrot : (afterApply n x vs).rot = false) :
    Due (afterApply n x vs).n := by
  unfold SyncModel.Engine.afterApply at hrot ⊢; dsimp only at hrot ⊢; split
  · rename_i hc; rw [if_pos hc] at hrot; cases hrot
  · exact Due.forward _

theorem Due.endCheck {r : Res Dev N} (h : Due r.n) (x : N) (fi : FullIn Dev) : Due (endCheck r x fi).n := by
  unfold SyncModel.Engine.endCheck; split
  · split
    · split
      · exact h.setSess (fun h1 h2 h3 => h x h1 h2 h3)
      · exact h.sendListing x
    · exact h
  · exact h

theorem endCheck_rot (r : Res Dev N) (x : N) (fi : FullIn Dev) (h : r.rot = false) :
    (endCheck r x fi).rot = false := by
  unfold endCheck; split
  · split
    · split <;> rfl
    · exact h
  · exact h

theorem Due.finish {n : Node Dev N} (h : Due n) (x : N) (fi : FullIn Dev)
    (hrot : (finish ev n x fi).rot = false) : Due (finish ev n x fi).n := by
  unfold SyncModel.Engine.finish at hrot ⊢; dsimp only at hrot ⊢; split
  · rename_i hn; rw [if_pos hn] at hrot
    split
    · rename_i hr; rw [if_pos hr] at hrot; rw [hrot] at hr; cases hr
    · rename_i hr; exact (Due.afterApply _ _ _ (Bool.eq_false_iff.2 hr)).endCheck x fi
  · exact h.setSess (fun h1 h2 h3 => h x h1 h2 h3)

theorem Due.recv {n : Node Dev N} (h : Due n) (x : N) (m : Msg Dev) (rh : Bool)
    (hrot : (recv ev n x m rh).rot = false) : Due (recv ev n x m rh).n := by
  cases m with
  | hello v dg =>
    simp only [SyncModel.Engine.recv] at hrot ⊢; split
    · rename_i hc; rw [if_pos hc] at hrot; cases hrot
    · exact (h.setSess (fun _ _ h3 => by cases h3)).compare x v dg
  | delta f b =>
    simp only [SyncModel.Engine.recv] at hrot ⊢; split
    · exact h
    · rename_i hh; rw [if_neg hh] at hrot; split
      · rename_i hf; rw [if_pos hf] at hrot; exact Due.afterApply _ _ _ hrot
      · exact h
  | ack v dg =>
    simp only [SyncModel.Engine.recv]
    refine (h.setSess (fun h1 h2 h3 => ?_)).compare x v dg
    exact vle_trans (h x h1 h2 h3) (vle_join_left _ _)
  | fullReq => simp only [SyncModel.Engine.recv]; exact h.sendListing x
  | listing b dg =>
    simp only [SyncModel.Engine.recv] at hrot ⊢; split
    · exact h
    · rename_i hh; rw [if_neg hh] at hrot; split
      · rename_i hw; rw [if_pos hw] at hrot
        exact Due.finish (n := SyncModel.Engine.setSess n x { n.sess x with repairing := false })
          (h.setSess (fun h1 h2 h3 => h x h1 h2 h3)) x ⟨b, dg, 0, 0, ∅⟩ hrot
      · exact h.setSess (fun h1 h2 h3 => h x h1 h2 h3)
  | want w =>
    simp only [SyncModel.Engine.recv]; exact h.setSess (fun h1 h2 h3 => h x h1 h2 h3)
  | data w =>
    simp only [SyncModel.Engine.recv] at hrot ⊢; split
    · exact h
    · rename_i fi hfi; rw [hfi] at hrot; dsimp only at hrot; split
      · exact h.setSess (fun h1 h2 h3 => h x h1 h2 h3)
      · rename_i h1; rw [if_neg h1] at hrot; split
        · rename_i h2; rw [if_pos h2] at hrot; exact h.finish x _ hrot
        · exact h.setSess (fun h1 h2 h3 => h x h1 h2 h3)
  | gone => simp only [SyncModel.Engine.recv]; exact h.setSess (fun h1 h2 h3 => h x h1 h2 h3)

theorem Due.tick {n : Node Dev N} (h : Due n) (y : N) : Due (tickRes n y).n := by
  unfold tickRes; split
  · exact h
  · split
    · exact h.sendListing y
    · split
      · rename_i hV; exact h.setSess (fun _ _ _ => hV)
      · exact h.setSess (fun _ _ _ => vle_join_right _ _)

theorem Due.step {g g' : Sys Dev N} (hd : ∀ z, Due (g.node z)) (hs : Step ev g g') :
    ∀ z, Due (g'.node z) := by
  have putD : ∀ x y (n : Node Dev N) ms, Due n → ∀ z, Due ((put g x y n ms).node z) := by
    intro x y n ms hn z; rw [put_node]; split
    · exact hn
    · exact hd z
  have setD : ∀ x (n : Node Dev N), Due n → ∀ z, Due ((setNode g x n).node z) := by
    intro x n hn z; simp only [setNode]; by_cases hz : z = x
    · subst hz; simp only [Function.update_self]; exact hn
    · simp only [Function.update_of_ne hz]; exact hd z
  have rotD : ∀ (g : Sys Dev N) x d, (∀ z, z ≠ x → Due (g.node z)) → ∀ z, Due ((rotSys g x d).node z) := by
    intro g x d h z; simp only [rotSys]; split
    · intro w h1; cases h1
    · rename_i hz; exact (h z hz).setSess (fun h1 => by cases h1)
  cases hs with
  | @commit x r p _ _ => exact setD x _ (Due.forward _)
  | @prune x t _ => exact setD x _ (hd x)
  | @durable x => exact setD x _ (hd x)
  | @up x y _ _ _ =>
    intro z; simp only [upSys]
    have : ∀ (w : N) (s : Node Dev N) (q : N), Due s → Due (askFlush (SyncModel.Engine.setSess s q { up := true })) := by
      intro w s q hs; unfold askFlush; split
      · exact hs.setSess (fun _ h => by cases h)
      · exact fun z => (hs.setSess (y := q) (s := { up := true }) (fun _ h => by cases h)) z
    split
    · exact this z _ y (hd x)
    · split
      · exact this z _ x (hd y)
      · exact hd z
  | @down x y =>
    intro z; simp only [downSys]; split
    · exact (hd x).setSess (fun h => by cases h)
    · split
      · exact (hd y).setSess (fun h => by cases h)
      · exact hd z
  | @rotate x d _ => exact rotD g x d (fun z _ => hd z)
  | @tick x y _ _ _ _ => exact putD x y _ _ ((hd x).tick y)
  | @serve x y w rest _ =>
    refine putD x y _ _ ?_
    unfold serveRes; split
    · exact (hd x).setSess (fun h1 h2 h3 => hd x y h1 h2 h3)
    · exact hd x
  | @listDue x y _ _ => exact putD x y _ _ ((hd x).sendListing y)
  | @stall x y _ =>
    exact putD x y _ _ ((hd x).setSess (fun h1 h2 h3 => hd x y h1 h2 h3))
  | @deliver x y m rest rh d hxy hch _ =>
    unfold deliverSys; dsimp only
    split
    · rename_i hrot
      refine rotD _ y d (fun z hz => ?_)
      rw [put_node, if_neg hz]; exact hd z
    · rename_i hrot
      intro z; rw [put_node]; split
      · exact (hd y).recv x m rh (Bool.eq_false_iff.2 hrot)
      · exact hd z

theorem SReach.due {g : Sys Dev N} (h : SReach ev g) : ∀ z, Due (g.node z) := by
  induction h with
  | init i => intro z w h; cases h
  | step _ hs ih => exact Due.step ih hs

/-- **Y2, quiescence.** If the connection `x`–`y` is up, nothing is in flight
between them and neither has its listing out, then either one of them has a
delta due (a `tick` is enabled) or their vectors — and so their versions —
are equal. So a quiet connection never rests in a state with different
vectors. -/
theorem SReach.quiet_equal {g : Sys Dev N} (h : SReach ev g) {x y : N}
    (hup : ((g.node x).sess y).up = true) (hxy : g.ch x y = []) (hyx : g.ch y x = [])
    (hfx : ((g.node x).sess y).fullOut = none) (hfy : ((g.node y).sess x).fullOut = none) :
    ((g.node x).sess y).dirty = true ∨ ((g.node y).sess x).dirty = true ∨
      ((g.node x).st.V = (g.node y).st.V ∧ (g.node x).st.vers = (g.node y).st.vers) := by
  have hg := h.ng
  have hd := h.due
  have hup' : ((g.node y).sess x).up = true := (hg.sym y x).trans hup
  have hel : ∀ a b, ((g.node a).sess b).up = true → g.ch b a = [] → ((g.node a).sess b).hello = true := by
    intro a b hu hc
    by_contra hh; rw [Bool.not_eq_true] at hh
    obtain ⟨v, dg, l, hl⟩ := hg.head b a ((hg.sym b a).trans hu) hh
    rw [hc] at hl; cases hl
  by_cases dx : ((g.node x).sess y).dirty = true
  · exact Or.inl dx
  by_cases dy : ((g.node y).sess x).dirty = true
  · exact Or.inr (Or.inl dy)
  right; right
  rw [Bool.not_eq_true] at dx dy
  have h1 : vle (g.node x).st.V (g.node y).st.V := by
    have := (hg.bel x y).1 hfx; rw [hxy] at this; simp only [pend] at this; rw [vjoin_zero] at this
    exact vle_trans (hd x y hup (hel x y hup hyx) dx) this
  have h2 : vle (g.node y).st.V (g.node x).st.V := by
    have := (hg.bel y x).1 hfy; rw [hyx] at this; simp only [pend] at this; rw [vjoin_zero] at this
    exact vle_trans (hd y x hup' (hel y x hup' hxy) dy) this
  have hV : (g.node x).st.V = (g.node y).st.V := funext fun j => Nat.le_antisymm (h1 j) (h2 j)
  exact ⟨hV, h.converge hV⟩

/-- **No delta ping-pong.** A delta goes out only when the sender's vector is
not below its belief, and sending it raises the belief strictly. Since
`NG.bel` keeps the belief below the receiver's vector joined with what is in
flight (bounded by the join of both vectors when nobody writes), a device
sends at most `Σ_j T j` deltas to a peer between two resets of its belief
(a hello or a listing): an empty forward is skipped, never sent. -/
theorem tick_raises (n : Node Dev N) (y : N) (h : (tickRes n y).out ≠ []) :
    (∃ s dg, (tickRes n y).out = [.listing s dg]) ∨
    (vle (n.sess y).opt ((tickRes n y).n.sess y).opt ∧ ¬ vle ((tickRes n y).n.sess y).opt (n.sess y).opt) := by
  unfold tickRes at h ⊢
  by_cases h1 : n.dur ≠ n.ctr
  · rw [if_pos h1] at h; exact absurd rfl h
  · rw [if_neg h1] at h ⊢
    by_cases h2 : ¬ vle n.st.H (n.sess y).opt
    · rw [if_pos h2] at h ⊢
      left; unfold sendListing at h ⊢
      by_cases h3 : n.dur = n.ctr
      · rw [if_pos h3]; exact ⟨_, _, rfl⟩
      · rw [if_neg h3] at h; exact absurd rfl h
    · rw [if_neg h2] at h ⊢
      by_cases hV : vle n.st.V (n.sess y).opt
      · rw [if_pos hV] at h; exact absurd rfl h
      · rw [if_neg hV]; right; rw [setSess_self]
        exact ⟨vle_join_left _ _, fun h' => hV (vle_trans (vle_join_right _ _) h')⟩

end Engine
end SyncModel
