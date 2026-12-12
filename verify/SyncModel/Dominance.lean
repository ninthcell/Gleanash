import SyncModel.Branches

/-!
# A removal is not undone by the removed

`Branches.lean` models a plain seniority choice of branch (the old rule):
from each epoch, the most senior rekey that lists me (`Branches.Pick`). Nothing
stops a removed device from issuing another rekey from an epoch it was a member
of. `Cex.old_rule_follows_removed_root`: the lost root `R` (most senior) is
removed by `A`; `R` then issues, from the same epoch, a rekey listing every
member, and every member, `A` included, follows it. Since `R` holds its key
forever, the root can never be removed for good.

The rule modelled here (the current rule, `Win`):

- `Sub T d r`: `r` is `d` or a rekey below `d`'s epoch (its subtree).
- `Bar T d' d` (barred): siblings, and a rekey in `d'`'s subtree removes the
  issuer of `d` itself. A barred rekey is never followed by choice.
- `Dom T d' d` (taints): siblings, and a rekey in `d'`'s subtree removes the
  issuer of some rekey in `d`'s subtree. `Bar` is the case where that rekey
  is `d`. `Dom` alone never bars; it only answers a `Bar`.
- `Cand T e d`: every sibling that bars `d` is tainted by `d` in turn (a
  mutual removal, possibly through the subtrees). A rekey barred one way only
  (the removed device's own) is no candidate.
- `Win`: the most senior candidate, **if nothing bars it**. Otherwise (and
  when there is no candidate at all, e.g. a cycle of one-way removals) the
  epoch is `Contested`: there a device takes only its own `stay` choice (the
  child its current path already takes, or its user's answer, `Keeps`);
  otherwise it stops and asks.

The earlier rules, kept below as counterexamples (`Win234`, `Win1`, both on
`Dom`):

- The seniority rule (`Win234`): the most senior rekey not tainted wins;
  contested if all are.
  `Cex1`: a removed `X` counter-removes its remover `A`; `A`'s and
  `X`'s taint each other and a third, junior, untainted rekey `B` wins,
  listing `X`.
- The first fix (`Win1`): candidates are the rekeys not tainted one way; the
  most senior must be untainted. `Cex2`, `Cex3` (the second a reported
  case): a device acting inside the winner's branch taints it one way from
  a sibling that removed that device, so the sibling wins without a question:
  `X` captures (`Cex2`) or a removal by the winner is undone (`Cex3`).

Results:

- `removed_cannot_switch` / `removed_only_contests`: whatever
  rekeys a device `x` removed on the winner's branch adds, anywhere, the winner
  stays or the epoch becomes contested.
- `route_det`: the route is a function of the documents and the device's own
  `stay` (R4 without contested epochs needs no `stay`: `follows_main`).
- `barred_never_picked`, `barred_forever` (`Bar` is monotone in `T`): once a
  device knows a removal of `x`, no later document makes it follow, by choice,
  a rekey `x` issued.
- `no_capture`: a barred rekey on a route was the device's own `stay`.
- `removal_holds`: if the remover's rekey wins, the removed issuer's sibling
  is on no route at all, whatever the seniority.
- `mutual_bar`: a mutual removal bars both ways (and each taints the other).
  `contested_of_all_barred`: every rekey barred means contested.
- `pick_eq_old`: where no rekey from `e` is barred (every honest case without
  a removal of an issuer), `Pick` is the old `Branches.Pick`.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Dominance

open SyncModel.Branches (RDoc)

variable {M E : Type}

/-- `r` is `d` or lies below `d`'s epoch. -/
inductive Sub (T : Set (RDoc M E)) (d : RDoc M E) : RDoc M E → Prop
  | refl : Sub T d d
  | step {r r' : RDoc M E} : Sub T d r → r' ∈ T → r'.frm = r.id → Sub T d r'

theorem Sub.mono {T T' : Set (RDoc M E)} (h : T ⊆ T') {d r : RDoc M E} (hs : Sub T d r) :
    Sub T' d r := by
  induction hs with
  | refl => exact Sub.refl
  | step _ hr hf ih => exact Sub.step ih (h hr) hf

theorem Sub.mem {T : Set (RDoc M E)} {d r : RDoc M E} (h : Sub T d r) : r = d ∨ r ∈ T := by
  cases h with
  | refl => exact Or.inl rfl
  | step _ hr _ => exact Or.inr hr

/-- A set holding `d` and closed under children holds `d`'s subtree. -/
theorem Sub.closed {T S : Set (RDoc M E)} {d : RDoc M E} (hd : d ∈ S)
    (hS : ∀ r ∈ S, ∀ r' ∈ T, r'.frm = r.id → r' ∈ S) {r : RDoc M E} (h : Sub T d r) : r ∈ S := by
  induction h with
  | refl => exact hd
  | step _ hr hf ih => exact hS _ ih _ hr hf

/-- In a flat set (every rekey from `e`, none with id `e`) a subtree is its root. -/
theorem sub_eq_of_flat {T : Set (RDoc M E)} {e : E} (hT : ∀ r ∈ T, r.frm = e) {d r : RDoc M E}
    (hd : d.id ≠ e) (h : Sub T d r) : r = d := by
  induction h with
  | refl => rfl
  | step _ hr hf ih => subst ih; exact absurd (hf.symm.trans (hT _ hr)) hd

/-- `d'` taints its sibling `d`: a rekey in `d'`'s subtree removes the issuer
of a rekey in `d`'s subtree. -/
def Dom (T : Set (RDoc M E)) (d' d : RDoc M E) : Prop :=
  d' ∈ T ∧ d'.frm = d.frm ∧ d' ≠ d ∧ ∃ r r', Sub T d r ∧ Sub T d' r' ∧ r.issuer ∈ r'.removed

theorem Dom.mono {T T' : Set (RDoc M E)} (h : T ⊆ T') {d' d : RDoc M E} (hd : Dom T d' d) :
    Dom T' d' d := by
  obtain ⟨h1, h2, h3, r, r', hr, hr', hx⟩ := hd
  exact ⟨h h1, h2, h3, r, r', hr.mono h, hr'.mono h, hx⟩

/-- `d'` bars its sibling `d`: a rekey in `d'`'s subtree removes `d`'s issuer. -/
def Bar (T : Set (RDoc M E)) (d' d : RDoc M E) : Prop :=
  d' ∈ T ∧ d'.frm = d.frm ∧ d' ≠ d ∧ ∃ r', Sub T d' r' ∧ d.issuer ∈ r'.removed

theorem Bar.mono {T T' : Set (RDoc M E)} (h : T ⊆ T') {d' d : RDoc M E} (hd : Bar T d' d) :
    Bar T' d' d := by
  obtain ⟨h1, h2, h3, r', hr', hx⟩ := hd
  exact ⟨h h1, h2, h3, r', hr'.mono h, hx⟩

theorem Bar.dom {T : Set (RDoc M E)} {d' d : RDoc M E} (h : Bar T d' d) : Dom T d' d := by
  obtain ⟨h1, h2, h3, r', hr', hx⟩ := h
  exact ⟨h1, h2, h3, d, r', Sub.refl, hr', hx⟩

/-- A rekey from `e` that no sibling bars. -/
def Clear (T : Set (RDoc M E)) (e : E) (d : RDoc M E) : Prop :=
  d ∈ T ∧ d.frm = e ∧ ∀ d', ¬ Bar T d' d

/-- A rekey from `e` that taints back every sibling barring it. -/
def Cand (T : Set (RDoc M E)) (e : E) (d : RDoc M E) : Prop :=
  d ∈ T ∧ d.frm = e ∧ ∀ d', Bar T d' d → Dom T d d'

/-- `Tree::winner`: the most senior candidate from `e`, which must be clear. -/
def Win (key : RDoc M E → Nat) (T : Set (RDoc M E)) (e : E) (d : RDoc M E) : Prop :=
  Clear T e d ∧ ∀ d', Cand T e d' → key d ≤ key d'

/-- `e` has rekeys and no winner. -/
def Contested (key : RDoc M E → Nat) (T : Set (RDoc M E)) (e : E) : Prop :=
  (∃ d ∈ T, d.frm = e) ∧ ∀ d, ¬ Win key T e d

/-- `choose`'s step outside contested epochs: the most senior clear rekey from
`e` that lists `m`. -/
def Pick (key : RDoc M E → Nat) (T : Set (RDoc M E)) (e : E) (m : M) (d : RDoc M E) : Prop :=
  Clear T e d ∧ m ∈ d.listed ∧ (∀ d', Clear T e d' → m ∈ d'.listed → key d ≤ key d') ∧
    ¬ Contested key T e

/-- At a contested epoch, the device's own choice: `stay e` is the child its
current path takes from `e`, or its user's answer. -/
def Keeps (key : RDoc M E → Nat) (T : Set (RDoc M E)) (m : M) (stay : E → Option (RDoc M E))
    (e : E) (d : RDoc M E) : Prop :=
  Contested key T e ∧ stay e = some d ∧ d ∈ T ∧ d.frm = e ∧ m ∈ d.listed

/-- `choose` from `e` takes the rekeys `l` and ends in `f`. -/
inductive Route (key : RDoc M E → Nat) (T : Set (RDoc M E)) (m : M)
    (stay : E → Option (RDoc M E)) : E → List (RDoc M E) → E → Prop
  | stop {e : E} : (∀ d, ¬ Pick key T e m d) → (∀ d, ¬ Keeps key T m stay e d) →
      Route key T m stay e [] e
  | pick {e f : E} {d : RDoc M E} {l : List (RDoc M E)} : Pick key T e m d →
      Route key T m stay d.id l f → Route key T m stay e (d :: l) f
  | keep {e f : E} {d : RDoc M E} {l : List (RDoc M E)} : Keeps key T m stay e d →
      Route key T m stay d.id l f → Route key T m stay e (d :: l) f

/-- The main line from `e`: the winner while there is one. -/
inductive Main (key : RDoc M E → Nat) (T : Set (RDoc M E)) : E → E → Prop
  | stop {e : E} : (∀ d, ¬ Win key T e d) → Main key T e e
  | next {e f : E} {d : RDoc M E} : Win key T e d → Main key T d.id f → Main key T e f

variable {key : RDoc M E → Nat}

theorem clear_cand {T : Set (RDoc M E)} {e : E} {d : RDoc M E} (h : Clear T e d) : Cand T e d :=
  ⟨h.1, h.2.1, fun d' hd => absurd hd (h.2.2 d')⟩

theorem win_not_contested {T : Set (RDoc M E)} {e : E} {d : RDoc M E} (h : Win key T e d) :
    ¬ Contested key T e :=
  fun hc => hc.2 d h

theorem pick_unique {T : Set (RDoc M E)} (hk : ∀ d ∈ T, ∀ d' ∈ T, key d = key d' → d = d')
    {e : E} {m : M} {d d' : RDoc M E} (h : Pick key T e m d) (h' : Pick key T e m d') : d = d' :=
  hk d h.1.1 d' h'.1.1 (le_antisymm (h.2.2.1 d' h'.1 h'.2.1) (h'.2.2.1 d h.1 h.2.1))

theorem win_unique {T : Set (RDoc M E)} (hk : ∀ d ∈ T, ∀ d' ∈ T, key d = key d' → d = d')
    {e : E} {d d' : RDoc M E} (h : Win key T e d) (h' : Win key T e d') : d = d' :=
  hk d h.1.1 d' h'.1.1 (le_antisymm (h.2 d' (clear_cand h'.1)) (h'.2 d (clear_cand h.1)))

/-- **R4: the route is a function of the documents and the device's own `stay`.** -/
theorem route_det {T : Set (RDoc M E)} (hk : ∀ d ∈ T, ∀ d' ∈ T, key d = key d' → d = d')
    {m : M} {stay : E → Option (RDoc M E)} {e f f' : E} {l l' : List (RDoc M E)}
    (h : Route key T m stay e l f) (h' : Route key T m stay e l' f') : l = l' ∧ f = f' := by
  induction h generalizing l' f' with
  | stop hn hs =>
    cases h' with
    | stop _ _ => exact ⟨rfl, rfl⟩
    | pick hp _ => exact absurd hp (hn _)
    | keep hkp _ => exact absurd hkp (hs _)
  | pick hp _ ih =>
    cases h' with
    | stop hn _ => exact absurd hp (hn _)
    | pick hp' hr' =>
      obtain rfl := pick_unique hk hp hp'
      obtain ⟨rfl, rfl⟩ := ih hr'
      exact ⟨rfl, rfl⟩
    | keep hkp _ => exact absurd hkp.1 hp.2.2.2
  | keep hkp _ ih =>
    cases h' with
    | stop _ hs => exact absurd hkp (hs _)
    | pick hp' _ => exact absurd hkp.1 hp'.2.2.2
    | keep hkp' hr' =>
      have h2 := hkp.2.1.symm.trans hkp'.2.1
      simp only [Option.some.injEq] at h2
      subst h2
      obtain ⟨rfl, rfl⟩ := ih hr'
      exact ⟨rfl, rfl⟩

/-- Every rekey a route takes is clear, or the device's own choice at a
contested epoch. -/
theorem route_taken {T : Set (RDoc M E)} {m : M} {stay : E → Option (RDoc M E)} {e f : E}
    {l : List (RDoc M E)} (h : Route key T m stay e l f) :
    ∀ d ∈ l, Clear T d.frm d ∨ Keeps key T m stay d.frm d := by
  induction h with
  | stop _ _ => intro d hd; simp at hd
  | pick hp _ ih =>
    intro d hd
    rcases List.mem_cons.1 hd with rfl | hd
    · left; rw [hp.1.2.1]; exact hp.1
    · exact ih d hd
  | keep hkp _ ih =>
    intro d hd
    rcases List.mem_cons.1 hd with rfl | hd
    · right; rw [hkp.2.2.2.1]; exact hkp
    · exact ih d hd

/-- A barred rekey is never picked. -/
theorem barred_never_picked {T : Set (RDoc M E)} {e : E} {m : M} {d d' : RDoc M E}
    (hd : Bar T d' d) : ¬ Pick key T e m d ∧ ¬ Win key T e d :=
  ⟨fun h => h.1.2.2 d' hd, fun h => h.1.2.2 d' hd⟩

/-- **Once known, a removal bars for good.** More documents never make a
barred rekey clear again. -/
theorem barred_forever {T T' : Set (RDoc M E)} (hT : T ⊆ T') {e : E} {m : M} {d d' : RDoc M E}
    (hd : Bar T d' d) : ¬ Pick key T' e m d ∧ ¬ Win key T' e d :=
  barred_never_picked (hd.mono hT)

/-- **No capture.** A barred rekey on a route was the device's own `stay` at a
contested epoch (the branch it was already on, or its user's answer). -/
theorem no_capture {T : Set (RDoc M E)} {m : M} {stay : E → Option (RDoc M E)} {e f : E}
    {l : List (RDoc M E)} (h : Route key T m stay e l f) {d d' : RDoc M E} (hd : d ∈ l)
    (hbar : Bar T d' d) : Keeps key T m stay d.frm d :=
  (route_taken h d hd).resolve_left fun hf => hf.2.2 d' hbar

/-- **The removal holds.** `dA` wins and its subtree removes the
issuer of its sibling `dX`. Then `dX` is on no member's route, whatever the
seniority of its issuer and whatever `stay`. -/
theorem removal_holds {T : Set (RDoc M E)} {dA dX : RDoc M E} (hA : Win key T dA.frm dA)
    (hbar : Bar T dA dX) {m : M} {stay : E → Option (RDoc M E)} {e f : E}
    {l : List (RDoc M E)} (h : Route key T m stay e l f) : dX ∉ l := by
  intro hx
  have hk := no_capture h hx hbar
  rw [← hbar.2.1] at hk
  exact win_not_contested hA hk.1

/-- The two cases of `Bar` the design names: the remover's own rekey against
the removed issuer's (`direct`), and a removal further down the remover's
branch against a rekey the removed device issued from an earlier epoch
(`ancestor`). -/
theorem bar_direct {T : Set (RDoc M E)} {d' d : RDoc M E} (h' : d' ∈ T) (hf : d'.frm = d.frm)
    (hne : d' ≠ d) (hx : d.issuer ∈ d'.removed) : Bar T d' d :=
  ⟨h', hf, hne, d', Sub.refl, hx⟩

theorem bar_ancestor {T : Set (RDoc M E)} {d' d r' : RDoc M E} (h' : d' ∈ T)
    (hf : d'.frm = d.frm) (hne : d' ≠ d) (hr' : Sub T d' r') (hx : d.issuer ∈ r'.removed) :
    Bar T d' d :=
  ⟨h', hf, hne, r', hr', hx⟩

/-- A removed device acting further down a sibling taints it (`below`): this
answers a bar that action makes, it never bars by itself. -/
theorem dom_below {T : Set (RDoc M E)} {d' d r : RDoc M E} (h' : d' ∈ T) (hf : d'.frm = d.frm)
    (hne : d' ≠ d) (hr : Sub T d r) (hx : r.issuer ∈ d'.removed) : Dom T d' d :=
  ⟨h', hf, hne, r, d', hr, Sub.refl, hx⟩

/-- In a flat set, barring is the direct case only. -/
theorem bar_flat {T : Set (RDoc M E)} {e : E} (hT : ∀ r ∈ T, r.frm = e) (hid : ∀ r ∈ T, r.id ≠ e)
    {d' d : RDoc M E} :
    Bar T d' d ↔ d' ∈ T ∧ d'.frm = d.frm ∧ d' ≠ d ∧ d.issuer ∈ d'.removed := by
  constructor
  · rintro ⟨h1, h2, h3, r', hr', hx⟩
    obtain rfl := sub_eq_of_flat hT (hid d' h1) hr'
    exact ⟨h1, h2, h3, hx⟩
  · rintro ⟨h1, h2, h3, hx⟩
    exact bar_direct h1 h2 h3 hx

/-- **A mutual removal bars both ways**, so each is a candidate and neither is
clear: the epoch is contested if one of them is the most senior candidate. -/
theorem mutual_bar {T : Set (RDoc M E)} {da db : RDoc M E} (ha : da ∈ T) (hb : db ∈ T)
    (hf : da.frm = db.frm) (hne : da ≠ db) (hab : db.issuer ∈ da.removed)
    (hba : da.issuer ∈ db.removed) : Bar T da db ∧ Bar T db da :=
  ⟨bar_direct ha hf hne hab, bar_direct hb hf.symm (Ne.symm hne) hba⟩

/-- Every rekey barred (this includes cycles of one-way removals, A↦B↦C↦A):
contested. -/
theorem contested_of_all_barred {T : Set (RDoc M E)} {e : E} (hex : ∃ d ∈ T, d.frm = e)
    (hall : ∀ d ∈ T, d.frm = e → ∃ d', Bar T d' d) : Contested key T e := by
  refine ⟨hex, fun d hw => ?_⟩
  obtain ⟨d', hd'⟩ := hall d hw.1.1 hw.1.2.1
  exact hw.1.2.2 d' hd'

/-- **Nothing else changes.** Where no rekey from `e` is barred, the step is
the old one (`Branches.Pick`). -/
theorem pick_eq_old {T : Set (RDoc M E)} {e : E}
    (hnd : ∀ d ∈ T, d.frm = e → ∀ d', ¬ Bar T d' d) {m : M} {d : RDoc M E} :
    Pick key T e m d ↔ Branches.Pick key T e m d := by
  have hclear : ∀ d, Clear T e d ↔ d ∈ T ∧ d.frm = e :=
    fun d => ⟨fun h => ⟨h.1, h.2.1⟩, fun h => ⟨h.1, h.2, hnd d h.1 h.2⟩⟩
  have hnc : ∀ d ∈ T, d.frm = e → ¬ Contested key T e := by
    intro d hd hf
    classical
    have hex : ∃ n, ∃ d ∈ T, d.frm = e ∧ key d = n := ⟨_, d, hd, hf, rfl⟩
    obtain ⟨d0, hd0, hf0, hk0⟩ := Nat.find_spec hex
    refine win_not_contested (d := d0) ⟨(hclear d0).2 ⟨hd0, hf0⟩, fun d' hc => ?_⟩
    rw [hk0]
    exact Nat.find_min' hex ⟨d', hc.1, hc.2.1, rfl⟩
  constructor
  · rintro ⟨hf, hm, hle, -⟩
    exact ⟨hf.1, hf.2.1, hm, fun d' hd' hfr hm' => hle d' ((hclear d').2 ⟨hd', hfr⟩) hm'⟩
  · rintro ⟨hd, hfr, hm, hle⟩
    exact ⟨(hclear d).2 ⟨hd, hfr⟩, hm, fun d' hf' hm' => hle d' hf'.1 hf'.2.1 hm', hnc d hd hfr⟩

theorem win_pick {T : Set (RDoc M E)} {e : E} {m : M} {d : RDoc M E} (h : Win key T e d)
    (hm : m ∈ d.listed) : Pick key T e m d :=
  ⟨h.1, hm, fun d' hd' _ => h.2 d' (clear_cand hd'), win_not_contested h⟩

/-- **R4: members on the main line end at its last epoch.** A member listed by
every winner follows the main line from `e` to `f`, unless `f` is contested
and the member keeps a branch of its own there. -/
theorem follows_main {T : Set (RDoc M E)} {m : M} {stay : E → Option (RDoc M E)} {e f : E}
    (h : Main key T e f) (hl : ∀ e' d, Win key T e' d → m ∈ d.listed)
    (hs : ∀ d, ¬ Keeps key T m stay f d) : ∃ l, Route key T m stay e l f := by
  induction h with
  | stop hn =>
    exact ⟨[], Route.stop (fun d hp => hp.2.2.2 ⟨⟨d, hp.1.1, hp.1.2.1⟩, hn⟩) hs⟩
  | next hw _ ih =>
    obtain ⟨l, hr⟩ := ih hs
    exact ⟨_, Route.pick (win_pick hw (hl _ _ hw)) hr⟩

theorem same_epoch {T : Set (RDoc M E)} (hk : ∀ d ∈ T, ∀ d' ∈ T, key d = key d' → d = d')
    {a b : M} {sa sb : E → Option (RDoc M E)} {e f fa fb : E} {la lb : List (RDoc M E)}
    (h : Main key T e f) (ha : ∀ e' d, Win key T e' d → a ∈ d.listed)
    (hb : ∀ e' d, Win key T e' d → b ∈ d.listed) (hsa : ∀ d, ¬ Keeps key T a sa f d)
    (hsb : ∀ d, ¬ Keeps key T b sb f d) (hra : Route key T a sa e la fa)
    (hrb : Route key T b sb e lb fb) : fa = f ∧ fb = f := by
  obtain ⟨_, ha'⟩ := follows_main h ha hsa
  obtain ⟨_, hb'⟩ := follows_main h hb hsb
  exact ⟨(route_det hk hra ha').2, (route_det hk hrb hb').2⟩

/-! ## The earlier rules, on `Dom`

The seniority rule (`Win234`): the most senior untainted rekey wins. The first
fix (`Cand1`, `Win1`): candidates are the rekeys not tainted one way; the most
senior one wins if it is untainted. -/

/-- A rekey from `e` that no sibling taints. -/
def Free (T : Set (RDoc M E)) (e : E) (d : RDoc M E) : Prop :=
  d ∈ T ∧ d.frm = e ∧ ∀ d', ¬ Dom T d' d

def Win234 (key : RDoc M E → Nat) (T : Set (RDoc M E)) (e : E) (d : RDoc M E) : Prop :=
  Free T e d ∧ ∀ d', Free T e d' → key d ≤ key d'

def Cand1 (T : Set (RDoc M E)) (e : E) (d : RDoc M E) : Prop :=
  d ∈ T ∧ d.frm = e ∧ ∀ d', Dom T d' d → Dom T d d'

def Win1 (key : RDoc M E → Nat) (T : Set (RDoc M E)) (e : E) (d : RDoc M E) : Prop :=
  Free T e d ∧ ∀ d', Cand1 T e d' → key d ≤ key d'

/-! ## A removed device can only raise a contest

`x` is removed somewhere on the winner `w`'s branch (`hx`). Whatever rekeys
`x` adds (`hnew`: every new document is `x`'s), at any epoch and on any
branch, including `w`'s own branch above its removal, no other rekey wins:
`w` still wins, or the epoch is contested. `hcl`: the documents known before
include the parent of each (a device holds the rekey that made an epoch
before any rekey from it). -/

theorem sub_back {T T' : Set (RDoc M E)} (hcl : ∀ r ∈ T, ∀ n ∈ T', r.frm = n.id → n ∈ T)
    {d r : RDoc M E} (hd : d ∈ T) (h : Sub T' d r) (hr : r ∈ T) : Sub T d r := by
  revert hr
  induction h with
  | refl => intro _; exact Sub.refl
  | @step r0 _ hs _ hf ih =>
    intro hr
    have h0 : r0 ∈ T := by
      rcases hs.mem with h0 | h0
      · rw [h0]; exact hd
      · exact hcl _ hr _ h0 hf
    exact Sub.step (ih h0) hr hf

theorem removed_cannot_switch {T T' : Set (RDoc M E)} (hT : T ⊆ T')
    (hk : ∀ d ∈ T', ∀ d' ∈ T', key d = key d' → d = d')
    (hcl : ∀ r ∈ T, ∀ n ∈ T', r.frm = n.id → n ∈ T)
    {x : M} (hnew : ∀ n ∈ T', n ∉ T → n.issuer = x)
    {e : E} {w : RDoc M E} (hw : Win key T e w) (hx : ∃ r, Sub T w r ∧ x ∈ r.removed)
    {w' : RDoc M E} (hw' : Win key T' e w') : w' = w := by
  obtain ⟨⟨hwT, hwe, hwf⟩, hwle⟩ := hw
  obtain ⟨rx, hrx, hxr⟩ := hx
  have hrx' := hrx.mono hT
  -- `w` taints a sibling on whose branch `x` issued
  have hdomx : ∀ d n, d.frm = e → d ≠ w → Sub T' d n → n.issuer = x → Dom T' w d :=
    fun d n hf hne hn hi =>
      ⟨hT hwT, hwe.trans hf.symm, Ne.symm hne, n, rx, hn, hrx', by rw [hi]; exact hxr⟩
  -- `w` stays a candidate: whatever bars it now, it taints back
  have hcand : Cand T' e w := by
    refine ⟨hT hwT, hwe, fun d' hd => ?_⟩
    obtain ⟨hd', hf, hne, r', hr', hrr⟩ := hd
    have hfe : d'.frm = e := hf.trans hwe
    by_cases hd'T : d' ∈ T
    · by_cases hr'T : r' ∈ T
      · exact absurd ⟨hd'T, hf, hne, r', sub_back hcl hd'T hr' hr'T, hrr⟩ (hwf d')
      · have hr'm : r' ∈ T' := hr'.mem.resolve_left (fun h => hr'T (by rw [h]; exact hd'T))
        exact hdomx d' r' hfe hne hr' (hnew r' hr'm hr'T)
    · exact hdomx d' d' hfe hne Sub.refl (hnew d' hd' hd'T)
  have hle : key w' ≤ key w := hw'.2 w hcand
  obtain ⟨⟨hw'T', hw'e, hw'f⟩, -⟩ := hw'
  by_cases hw'T : w' ∈ T
  · have hclear : Clear T e w' := ⟨hw'T, hw'e, fun d' hd => hw'f d' (hd.mono hT)⟩
    exact hk w' hw'T' w (hT hwT) (le_antisymm hle (hwle w' (clear_cand hclear)))
  · by_contra hne
    exact hw'f w ⟨hT hwT, hwe.trans hw'e.symm, Ne.symm hne, rx, hrx',
      by rw [hnew w' hw'T' hw'T]; exact hxr⟩

/-- **A removed device only raises a contest.** -/
theorem removed_only_contests {T T' : Set (RDoc M E)} (hT : T ⊆ T')
    (hk : ∀ d ∈ T', ∀ d' ∈ T', key d = key d' → d = d')
    (hcl : ∀ r ∈ T, ∀ n ∈ T', r.frm = n.id → n ∈ T)
    {x : M} (hnew : ∀ n ∈ T', n ∉ T → n.issuer = x)
    {e : E} {w : RDoc M E} (hw : Win key T e w) (hx : ∃ r, Sub T w r ∧ x ∈ r.removed) :
    Win key T' e w ∨ Contested key T' e := by
  by_cases h : Win key T' e w
  · exact Or.inl h
  · refine Or.inr ⟨⟨w, hT hw.1.1, hw.1.2.1⟩, fun d hd => h ?_⟩
    obtain rfl := removed_cannot_switch hT hk hcl hnew hw hx hd
    exact hd

/-! ## The attack under the old rule, and under the current one

Members `0` = `A`, `1` = `B`, `2` = `R` (the lost root, most senior). From
epoch `0`, `A` issued `dA` removing `R`; then `R` issued `dR` listing everyone. -/

namespace Cex

def dA : RDoc ℕ ℕ := ⟨1, 0, 0, {0, 1}, {2}⟩
def dR : RDoc ℕ ℕ := ⟨2, 0, 2, {0, 1, 2}, ∅⟩
def T : Set (RDoc ℕ ℕ) := {dA, dR}
/-- Seniority: `R` first. -/
def rank (d : RDoc ℕ ℕ) : ℕ := if d.issuer = 2 then 0 else 1

theorem mem_T {d : RDoc ℕ ℕ} : d ∈ T ↔ d = dA ∨ d = dR := by
  simp [T]

theorem dA_ne_dR : dA ≠ dR := fun h => by
  have := congrArg RDoc.id h
  simp [dA, dR] at this

/-- **The bug (`core/src/member/mod.rs` `pick`, test `seniority_concurrent_and_mutual_removal`):**
under the old rule `B`, and `A` itself, follow the removed root. -/
theorem old_rule_follows_removed_root :
    Branches.Pick rank T 0 1 dR ∧ Branches.Pick rank T 0 0 dR := by
  have hR : dR ∈ T := mem_T.2 (Or.inr rfl)
  refine ⟨⟨hR, rfl, by simp [dR], fun d' _ _ _ => by simp [rank, dR]⟩,
    ⟨hR, rfl, by simp [dR], fun d' _ _ _ => by simp [rank, dR]⟩⟩

theorem sub_flat {d r : RDoc ℕ ℕ} (hd : d ∈ T) (h : Sub T d r) : r = d := by
  induction h with
  | refl => rfl
  | step _ hr hf ih =>
    subst ih
    rcases mem_T.1 hd with rfl | rfl <;> rcases mem_T.1 hr with rfl | rfl <;> simp [dA, dR] at hf

theorem bar_dA_dR : Bar T dA dR := bar_direct (mem_T.2 (Or.inl rfl)) rfl dA_ne_dR (by simp [dA, dR])

theorem dA_clear : Clear T 0 dA := by
  refine ⟨mem_T.2 (Or.inl rfl), rfl, ?_⟩
  rintro d' ⟨h', -, hne, r', hr', hx⟩
  obtain rfl := sub_flat h' hr'
  rcases mem_T.1 h' with rfl | rfl
  · exact hne rfl
  · simp [dA, dR] at hx

theorem dR_not_cand : ¬ Cand T 0 dR := by
  rintro ⟨-, -, h⟩
  obtain ⟨-, -, -, r, r', -, hr', hx⟩ := h dA bar_dA_dR
  obtain rfl := sub_flat (mem_T.2 (Or.inr rfl)) hr'
  simp [dR] at hx

theorem dA_win : Win rank T 0 dA := by
  refine ⟨dA_clear, fun d' hc => ?_⟩
  rcases mem_T.1 hc.1 with rfl | rfl
  · exact le_refl _
  · exact absurd hc dR_not_cand

/-- **Fixed:** under the current rule `B` follows `A`'s rekey, and no route of any
member, with any `stay`, takes `R`'s. -/
theorem new_rule_holds :
    Pick rank T 0 1 dA ∧ ∀ (m : ℕ) stay (l : List (RDoc ℕ ℕ)) f, Route rank T m stay 0 l f → dR ∉ l :=
  ⟨win_pick dA_win (by simp [dA]), fun _ _ _ _ h => removal_holds dA_win bar_dA_dR h⟩

end Cex

/-! ## The hole: the removed device moves everyone to an older sibling

Members `1` (root), `2` = `A`, `3` = `B`, `4` = `X`, `5` = `Y`; seniority is
the number (`RDoc.issuer`, smaller first). From epoch `0`, `A` removes `X` and
`B`, not knowing, removes `Y`. Later `X` removes `A` from epoch `0`. -/

namespace Cex1

def dA : RDoc ℕ ℕ := ⟨1, 0, 2, {1, 2, 3, 5}, {4}⟩
def dB : RDoc ℕ ℕ := ⟨2, 0, 3, {1, 2, 3, 4}, {5}⟩
def dX : RDoc ℕ ℕ := ⟨3, 0, 4, {1, 3, 4, 5}, {2}⟩
def T : Set (RDoc ℕ ℕ) := {dA, dB}
def T' : Set (RDoc ℕ ℕ) := {dA, dB, dX}

theorem mem_T' {d : RDoc ℕ ℕ} : d ∈ T' ↔ d = dA ∨ d = dB ∨ d = dX := by simp [T']
theorem mem_T {d : RDoc ℕ ℕ} : d ∈ T ↔ d = dA ∨ d = dB := by simp [T]
theorem T_sub : T ⊆ T' := fun d h => by
  rcases mem_T.1 h with rfl | rfl <;> simp [T']

theorem flat' : ∀ r ∈ T', r.frm = 0 := by
  intro r hr; rcases mem_T'.1 hr with rfl | rfl | rfl <;> rfl
theorem ids' : ∀ r ∈ T', r.id ≠ 0 := by
  intro r hr; rcases mem_T'.1 hr with rfl | rfl | rfl <;> simp [dA, dB, dX]
theorem flat : ∀ r ∈ T, r.frm = 0 := fun r hr => flat' r (T_sub hr)
theorem ids : ∀ r ∈ T, r.id ≠ 0 := fun r hr => ids' r (T_sub hr)

theorem dA_ne_dX : dA ≠ dX := fun h => by simpa [dA, dX] using congrArg RDoc.id h

theorem bar_dA_dX : Bar T' dA dX := bar_direct (by simp [T']) rfl dA_ne_dX (by simp [dA, dX])
theorem bar_dX_dA : Bar T' dX dA :=
  bar_direct (by simp [T']) rfl (Ne.symm dA_ne_dX) (by simp [dA, dX])

/-- Before `X`'s rekey `A` wins (current rule). -/
theorem before : Win RDoc.issuer T 0 dA := by
  refine ⟨⟨by simp [T], rfl, fun d' hd => ?_⟩, fun d' hc => ?_⟩
  · obtain ⟨h', -, hne, hx⟩ := (bar_flat flat ids).1 hd
    rcases mem_T.1 h' with rfl | rfl
    · exact hne rfl
    · simp [dA, dB] at hx
  · rcases mem_T.1 hc.1 with rfl | rfl <;> simp [dA, dB]

/-- **The hole.** Under the seniority rule `B`'s rekey wins once `X`'s
is known, and it lists `X`: every member moves to a key `X` holds. -/
theorem gl234_moves_to_B : Win234 RDoc.issuer T' 0 dB ∧ 4 ∈ dB.listed := by
  have hB : Free T' 0 dB := by
    refine ⟨by simp [T'], rfl, fun d' hd => ?_⟩
    obtain ⟨h', -, hne, r, r', hr, hr', hx⟩ := hd
    obtain rfl := sub_eq_of_flat flat' (ids' _ (by simp [T'])) hr
    obtain rfl := sub_eq_of_flat flat' (ids' _ h') hr'
    rcases mem_T'.1 h' with rfl | rfl | rfl
    · simp [dA, dB] at hx
    · exact hne rfl
    · simp [dX, dB] at hx
  refine ⟨⟨hB, fun d' hf => ?_⟩, by simp [dB]⟩
  rcases mem_T'.1 hf.1 with rfl | rfl | rfl
  · exact absurd bar_dX_dA.dom (hf.2.2 _)
  · exact le_refl _
  · exact absurd bar_dA_dX.dom (hf.2.2 _)

/-- **Fixed:** under the current rule epoch `0` is contested. -/
theorem after : Contested RDoc.issuer T' 0 := by
  have hcand : Cand T' 0 dA := by
    refine ⟨by simp [T'], rfl, fun d' hd => ?_⟩
    obtain ⟨h', -, hne, hx⟩ := (bar_flat flat' ids').1 hd
    rcases mem_T'.1 h' with rfl | rfl | rfl
    · exact absurd rfl hne
    · simp [dA, dB] at hx
    · exact bar_dA_dX.dom
  refine ⟨⟨dA, by simp [T'], rfl⟩, fun d hw => ?_⟩
  rcases mem_T'.1 hw.1.1 with rfl | rfl | rfl
  · exact hw.1.2.2 _ bar_dX_dA
  · have := hw.2 dA hcand
    simp [dA, dB] at this
  · exact hw.1.2.2 _ bar_dA_dX

end Cex1

/-! ## The first fix is not enough (1): capture

`1` root, `2` = `A`, `3` = `B`, `4` = `X`, `5` = `Y`, `6` = `Z`. From epoch `0`
(ids are the rekeys'): `A` removes `Z` (`dA`, id 1) and `B` removes `Y`
(`dB`, id 2); `A` wins. On `B`'s branch, from epoch 2, `B` removes `X` (`c1`)
while the root removes `Z` (`c2`, senior, lists `X`). On `A`'s branch, from
epoch 1, `A` removes `X` (`rA`). Later `X`, still a member of epoch 1, issues
`dx` from it. -/

namespace Cex2

def dA : RDoc ℕ ℕ := ⟨1, 0, 2, {1, 2, 3, 4, 5}, {6}⟩
def dB : RDoc ℕ ℕ := ⟨2, 0, 3, {1, 2, 3, 4, 6}, {5}⟩
def c1 : RDoc ℕ ℕ := ⟨3, 2, 3, {1, 2, 3, 6}, {4}⟩
def c2 : RDoc ℕ ℕ := ⟨4, 2, 1, {1, 2, 3, 4}, {6}⟩
def rA : RDoc ℕ ℕ := ⟨5, 1, 2, {1, 2, 3, 5}, {4}⟩
def dx : RDoc ℕ ℕ := ⟨6, 1, 4, {1, 3, 4, 5}, {2}⟩
def T : Set (RDoc ℕ ℕ) := {dA, dB, c1, c2, rA}
def T' : Set (RDoc ℕ ℕ) := {dA, dB, c1, c2, rA, dx}

theorem mem_T' {d : RDoc ℕ ℕ} : d ∈ T' ↔ d = dA ∨ d = dB ∨ d = c1 ∨ d = c2 ∨ d = rA ∨ d = dx := by
  simp [T']
theorem mem_T {d : RDoc ℕ ℕ} : d ∈ T ↔ d = dA ∨ d = dB ∨ d = c1 ∨ d = c2 ∨ d = rA := by
  simp [T]
theorem T_sub : T ⊆ T' := fun d h => by
  rcases mem_T.1 h with rfl | rfl | rfl | rfl | rfl <;> simp [T']

/-- The subtrees, as sets closed under children. -/
def SA : Set (RDoc ℕ ℕ) := {dA, rA, dx}
def SB : Set (RDoc ℕ ℕ) := {dB, c1, c2}

theorem sub_A' {r : RDoc ℕ ℕ} (h : Sub T' dA r) : r = dA ∨ r = rA ∨ r = dx := by
  have : r ∈ SA := Sub.closed (by simp [SA]) (fun r hr r' hr' hf => by
    simp only [SA, Set.mem_insert_iff, Set.mem_singleton_iff] at hr ⊢
    rcases hr with rfl | rfl | rfl <;> rcases mem_T'.1 hr' with rfl | rfl | rfl | rfl | rfl | rfl <;>
      (revert hf; simp [dA, dB, c1, c2, rA, dx])) h
  simpa [SA] using this

theorem sub_B' {r : RDoc ℕ ℕ} (h : Sub T' dB r) : r = dB ∨ r = c1 ∨ r = c2 := by
  have : r ∈ SB := Sub.closed (by simp [SB]) (fun r hr r' hr' hf => by
    simp only [SB, Set.mem_insert_iff, Set.mem_singleton_iff] at hr ⊢
    rcases hr with rfl | rfl | rfl <;> rcases mem_T'.1 hr' with rfl | rfl | rfl | rfl | rfl | rfl <;>
      (revert hf; simp [dA, dB, c1, c2, rA, dx])) h
  simpa [SB] using this

/-- A rekey from `0` is `dA` or `dB`. -/
theorem from0 {d : RDoc ℕ ℕ} (h : d ∈ T') (hf : d.frm = 0) : d = dA ∨ d = dB := by
  rcases mem_T'.1 h with rfl | rfl | rfl | rfl | rfl | rfl <;> simp_all [c1, c2, rA, dx]

theorem dA_ne_dB : dA ≠ dB := fun h => by simpa [dA, dB] using congrArg RDoc.id h

/-- `A`'s branch does not taint `B`'s, with or without `dx`. -/
theorem not_dom_A_B : ¬ Dom T' dA dB := by
  rintro ⟨-, -, -, r, r', hr, hr', hx⟩
  rcases sub_B' hr with rfl | rfl | rfl <;> rcases sub_A' hr' with rfl | rfl | rfl <;>
    simp [dB, c1, c2, dA, rA, dx] at hx

/-- With `dx`, `B`'s branch taints `A`'s: `c1` removes `X`, who issued `dx`. -/
theorem dom_B_A : Dom T' dB dA :=
  ⟨by simp [T'], rfl, Ne.symm dA_ne_dB, dx, c1,
    Sub.step Sub.refl (by simp [T']) rfl, Sub.step Sub.refl (by simp [T']) rfl, by simp [dx, c1]⟩

/-- Nothing bars `A`'s rekey, with or without `dx`. -/
theorem dA_clear' : Clear T' 0 dA := by
  refine ⟨by simp [T'], rfl, fun d' hd => ?_⟩
  obtain ⟨h', hf, hne, r', hr', hx⟩ := hd
  rcases from0 h' hf with rfl | rfl
  · exact hne rfl
  · rcases sub_B' hr' with rfl | rfl | rfl <;> simp [dA, dB, c1, c2] at hx

theorem dA_le {S : Set (RDoc ℕ ℕ)} (hS : S ⊆ T') :
    ∀ d', d' ∈ S → d'.frm = 0 → dA.issuer ≤ d'.issuer := fun d' h hf => by
  rcases from0 (hS h) hf with rfl | rfl <;> simp [dA, dB]

/-- Before `dx`, `A` wins under the first fix and under the current rule, and
`A`'s main line goes on to `rA`, which removes `X`. -/
theorem before : Win1 RDoc.issuer T 0 dA ∧ Win RDoc.issuer T 0 dA ∧ 4 ∈ rA.removed := by
  have hfree : Free T 0 dA := by
    refine ⟨by simp [T], rfl, fun d' hd => ?_⟩
    obtain ⟨h', hf, hne, r, r', hr, hr', hx⟩ := hd
    rcases from0 (T_sub h') hf with rfl | rfl
    · exact hne rfl
    · -- without `dx` nothing below `A` is `X`'s
      have hdx : r ≠ dx := by
        rintro rfl
        rcases hr.mem with h | h
        · simp [dA, dx] at h
        · rcases mem_T.1 h with h | h | h | h | h <;>
            simpa [dA, dB, c1, c2, rA, dx] using congrArg RDoc.id h
      rcases sub_A' (hr.mono T_sub) with rfl | rfl | rfl
      · rcases sub_B' (hr'.mono T_sub) with rfl | rfl | rfl <;> simp [dA, dB, c1, c2] at hx
      · rcases sub_B' (hr'.mono T_sub) with rfl | rfl | rfl <;> simp [rA, dB, c1, c2] at hx
      · exact hdx rfl
  have hclear : Clear T 0 dA :=
    ⟨by simp [T], rfl, fun d' hd => dA_clear'.2.2 d' (hd.mono T_sub)⟩
  exact ⟨⟨hfree, fun d' hc => dA_le T_sub d' hc.1 hc.2.1⟩,
    ⟨hclear, fun d' hc => dA_le T_sub d' hc.1 hc.2.1⟩, by simp [rA]⟩

theorem c2_win1 : Win1 RDoc.issuer T' 2 c2 := by
  have hc2 : ∀ r, Sub T' c2 r → r = c2 := fun r h => by
    have : r ∈ ({c2} : Set (RDoc ℕ ℕ)) := Sub.closed (by simp) (fun r hr r' hr' hf => by
      simp only [Set.mem_singleton_iff] at hr; subst hr
      rcases mem_T'.1 hr' with rfl | rfl | rfl | rfl | rfl | rfl <;>
        exact absurd hf (by simp [dA, dB, c1, c2, rA, dx])) h
    simpa using this
  have hc1 : ∀ r, Sub T' c1 r → r = c1 := fun r h => by
    have : r ∈ ({c1} : Set (RDoc ℕ ℕ)) := Sub.closed (by simp) (fun r hr r' hr' hf => by
      simp only [Set.mem_singleton_iff] at hr; subst hr
      rcases mem_T'.1 hr' with rfl | rfl | rfl | rfl | rfl | rfl <;>
        exact absurd hf (by simp [dA, dB, c1, c2, rA, dx])) h
    simpa using this
  refine ⟨⟨by simp [T'], rfl, fun d' hd => ?_⟩, fun d' hc => ?_⟩
  · obtain ⟨h', hf, hne, r, r', hr, hr', hx⟩ := hd
    obtain rfl := hc2 r hr
    rcases mem_T'.1 h' with rfl | rfl | rfl | rfl | rfl | rfl
    · simp [dA, c2] at hf
    · simp [dB, c2] at hf
    · obtain rfl := hc1 r' hr'
      simp [c1, c2] at hx
    · exact hne rfl
    · simp [rA, c2] at hf
    · simp [dx, c2] at hf
  · rcases mem_T'.1 hc.1 with rfl | rfl | rfl | rfl | rfl | rfl <;> simp [dA, dB, c1, c2, rA, dx]

/-- **The first fix lets `X` capture.** With `dx` known, `B`'s rekey wins
from epoch `0` and its main line goes on to `c2`, which lists `X`: every
member moves to a key `X` holds. -/
theorem first_fix_captures :
    Win1 RDoc.issuer T' 0 dB ∧ Win1 RDoc.issuer T' 2 c2 ∧ 4 ∈ dB.listed ∧ 4 ∈ c2.listed := by
  refine ⟨⟨⟨by simp [T'], rfl, fun d' hd => ?_⟩, fun d' hc => ?_⟩, c2_win1, by simp [dB],
    by simp [c2]⟩
  · rcases from0 hd.1 hd.2.1 with rfl | rfl
    · exact not_dom_A_B hd
    · exact hd.2.2.1 rfl
  · rcases from0 hc.1 hc.2.1 with rfl | rfl
    · exact absurd (hc.2.2 _ dom_B_A) not_dom_A_B
    · exact le_refl _

/-- **Fixed:** under the current rule `A` still wins: `dx` only taints `A`'s
branch, it bars nothing. -/
theorem after : Win RDoc.issuer T' 0 dA :=
  ⟨dA_clear', fun d' hc => dA_le subset_rfl d' hc.1 hc.2.1⟩

end Cex2

/-! ## The first fix is not enough (2): a removal undone (a reported case)

`1` root, `2` = `A`, `3` = `B`, `4` = `X`, `5` = `Y`. From epoch `0`: `A`
removes `Y` (`a`, id 1) and `B`, not knowing, removes `X` (`b`, id 2); `A`
wins. `X`, listed by `a`, follows it and issues any rekey from epoch 1
(`x1`, here removing a non-member `6`); `X` may be honest. -/

namespace Cex3

def a : RDoc ℕ ℕ := ⟨1, 0, 2, {1, 2, 3, 4}, {5}⟩
def b : RDoc ℕ ℕ := ⟨2, 0, 3, {1, 2, 3, 5}, {4}⟩
def x1 : RDoc ℕ ℕ := ⟨3, 1, 4, {1, 2, 3, 4}, {6}⟩
def T' : Set (RDoc ℕ ℕ) := {a, b, x1}

theorem mem_T' {d : RDoc ℕ ℕ} : d ∈ T' ↔ d = a ∨ d = b ∨ d = x1 := by simp [T']

theorem sub_a {r : RDoc ℕ ℕ} (h : Sub T' a r) : r = a ∨ r = x1 := by
  have : r ∈ ({a, x1} : Set (RDoc ℕ ℕ)) := Sub.closed (by simp) (fun r hr r' hr' hf => by
    simp only [Set.mem_insert_iff, Set.mem_singleton_iff] at hr ⊢
    rcases hr with rfl | rfl <;> rcases mem_T'.1 hr' with rfl | rfl | rfl <;>
      (revert hf; simp [a, b, x1])) h
  simpa using this

theorem sub_b {r : RDoc ℕ ℕ} (h : Sub T' b r) : r = b := by
  have : r ∈ ({b} : Set (RDoc ℕ ℕ)) := Sub.closed (by simp) (fun r hr r' hr' hf => by
    simp only [Set.mem_singleton_iff] at hr; subst hr
    rcases mem_T'.1 hr' with rfl | rfl | rfl <;> exact absurd hf (by simp [a, b, x1])) h
  simpa using this

theorem from0 {d : RDoc ℕ ℕ} (h : d ∈ T') (hf : d.frm = 0) : d = a ∨ d = b := by
  rcases mem_T'.1 h with rfl | rfl | rfl <;> simp_all [x1]

theorem a_ne_b : a ≠ b := fun h => by simpa [a, b] using congrArg RDoc.id h

theorem not_dom_a_b : ¬ Dom T' a b := by
  rintro ⟨-, -, -, r, r', hr, hr', hx⟩
  obtain rfl := sub_b hr
  rcases sub_a hr' with rfl | rfl <;> simp [a, b, x1] at hx

theorem dom_b_a : Dom T' b a :=
  ⟨by simp [T'], rfl, Ne.symm a_ne_b, x1, b, Sub.step Sub.refl (by simp [T']) rfl, Sub.refl,
    by simp [x1, b]⟩

theorem b_free : Free T' 0 b := by
  refine ⟨by simp [T'], rfl, fun d' hd => ?_⟩
  rcases from0 hd.1 hd.2.1 with rfl | rfl
  · exact not_dom_a_b hd
  · exact hd.2.2.1 rfl

/-- **The earlier rules switch to `b`** without a question, and `b` lists `Y`,
whom `a` removed. -/
theorem earlier_rules_switch :
    Win234 RDoc.issuer T' 0 b ∧ Win1 RDoc.issuer T' 0 b ∧ 5 ∈ b.listed ∧ 5 ∈ a.removed := by
  refine ⟨⟨b_free, fun d' hf => ?_⟩, ⟨b_free, fun d' hc => ?_⟩, by simp [b], by simp [a]⟩
  · rcases from0 hf.1 hf.2.1 with rfl | rfl
    · exact absurd dom_b_a (hf.2.2 _)
    · exact le_refl _
  · rcases from0 hc.1 hc.2.1 with rfl | rfl
    · exact absurd (hc.2.2 _ dom_b_a) not_dom_a_b
    · exact le_refl _

/-- **Fixed:** under the current rule `a` still wins. -/
theorem new_rule_keeps_a : Win RDoc.issuer T' 0 a := by
  refine ⟨⟨by simp [T'], rfl, fun d' hd => ?_⟩, fun d' hc => ?_⟩
  · obtain ⟨h', hf, hne, r', hr', hx⟩ := hd
    rcases from0 h' hf with rfl | rfl
    · exact hne rfl
    · obtain rfl := sub_b hr'
      simp [a, b] at hx
  · rcases from0 hc.1 hc.2.1 with rfl | rfl <;> simp [a, b]

end Cex3

end SyncModel.Dominance
