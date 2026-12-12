import SyncModel.Epochs

/-!
# Epoch labels as epoch identities (VERIFY_FINDINGS G4)

`Epochs.lean` models the code before G4: a write's label (`World.lab`, a
version's `e`, a tomb's id tag) is an epoch *number*, so the guard cannot
tell two sibling epochs with the same number apart, and `r2_guard` needs
(HB) "forwarded replicas come from an epoch on the receiver's path";
`Epochs.Cex.sibling` is a reachable run without it.

A label is `(e, ef)` (G4): the number and the fingerprint of the epoch
id (`core/src/store.rs` `epoch_fp`, `Version.ef`, ids `<base>0<n>_<fp>`), and
the guard takes a label only if it is the receiver's current epoch, or an
epoch of the receiver's own path whose closing cut covers the dot
(`Replica::label_admissible`). Reading the fingerprint as the epoch id (it
is 80 bits of a hash of the rekey; a member grinding a sibling rekey onto
another epoch's fingerprint needs about 2^80 tries: the model assumes none
collide), the label is a function `L : W → E`, and:

- `IAdm`: the guard on ids, `L w = f`, or `L w` is the `frm` of a rekey on
  `f`'s path whose cut covers the dot (no `lax0` case: epoch 0 screens tags,
  G1).
- `IStep`: `Epochs.Step` with honest commits labelled `L w = ep m`, the
  guard `IAdm` on sync and forward, and forwarding from **any** replica a
  member left behind, whatever epoch the sender is in now (no rule `fwd`:
  sibling branches included).

Every `IStep` is an `Epochs.Step` (with any forwarding allowed) as long as
`lab = num ∘ L` (`IStep.step`), so `Amb` and the non-forwarding cases of
`Inv2` carry over. Results:

- `r2_guard`: **R2 with forwarding from anywhere**, without (HB) and
  without (HL); only (HC) "no write made after the rekey has a dot under its
  cut" stays (the code closes it with the "settled" rule, G3, which this
  model does not have).
- `never_screened`: honest members of one epoch take everything each other
  holds (`IHAdm`), so `Screened` between them never happens.
- `Cex.sibling_refused`: the run of `Epochs.Cex.sibling` is reachable here
  too up to the forward, and the forward is not a step: the merged write's
  label is the sibling epoch, on no path of the receiver.
- `Cex.dot_under_cut_id`: (HC) is still needed (the run of
  `Epochs.Cex.dot_under_cut` is a run of this model).
-/

set_option linter.unusedSectionVars false
set_option linter.unusedVariables false

namespace SyncModel.EpochIds

open SyncModel.Epochs

section Defs
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E] (Ω : World M W E D P) (L : W → E)

/-- The guard on epoch ids (`Replica::label_admissible`): the current epoch,
or an epoch of `f`'s path whose closing cut (on that path) covers the dot. -/
def IAdm (s : Sys M W E D P) (f : E) (w : W) : Prop :=
  L w = f ∨ ∃ c d, Under s.doc c f ∧ s.doc c = some d ∧ d.frm = L w ∧ Ω.dot w ∈ d.cut

/-- `Epochs.Step` with labels that are epoch ids: commits are labelled with
the writer's epoch, the guard is `IAdm`, and a member may forward any
replica it left behind, from its own path or from another branch, to a device
in any epoch. -/
inductive IStep : Sys M W E D P → Sys M W E D P → Prop
  | commit {s : Sys M W E D P} {m : M} {w : W} :
      m ∉ Ω.bad → Mem Ω s (s.ep m) m → Ω.wauth w = m → Ω.wtime w = s.clock →
      L w = s.ep m → Ω.dot w ∉ s.vec m →
      Ω.pairs w ⊆ heldP Ω s m ∪ s.log m ∪ newP Ω s m ∪ carryP Ω s m → IStep s (mk Ω s m w)
  | bmake {s : Sys M W E D P} {m : M} {w : W} :
      m ∈ Ω.bad → Mem Ω s (s.ep m) m → Ω.wauth w = m → Ω.wtime w = s.clock →
      Ω.pairs w ⊆ heldP Ω s m ∪ newP Ω s m → IStep s (mk Ω s m w)
  | sync {s : Sys M W E D P} {a b : M} {f : E} {S : Set W} {Vs : Set D} :
      Room Ω s f a → Room Ω s f b → S ⊆ s.rep b →
      (a ∉ Ω.bad → ∀ w ∈ S, IAdm Ω L s f w) → IStep s (recv Ω s a S Vs)
  | issue {s : Sys M W E D P} {i : M} {e : E} {L' R : Set M} :
      i ∉ Ω.bad → s.doc e = none → e ≠ Ω.g → Ω.num e = Ω.num (s.ep i) + 1 →
      i ∈ L' → (∀ x ∈ L', Mem Ω s (s.ep i) x) → (∀ x ∈ R, Mem Ω s (s.ep i) x) → Disjoint L' R →
      (∀ d, s.doc (s.ep i) = some d → d.cut ⊆ s.vec i) → IStep s (issueS s i e L' R)
  | follow {s : Sys M W E D P} {m : M} {f : E} {d : Doc M W E D} :
      s.doc f = some d → Mem Ω s f m → IStep s (followS s m f)
  | admit {s : Sys M W E D P} {i p : M} {d : Doc M W E D} :
      i ∉ Ω.bad → Mem Ω s (s.ep i) i → s.doc (s.ep i) = some d → Mem Ω s d.frm p →
      p ∉ d.removed → IStep s (admitS s (s.ep i) p)
  | pair {s : Sys M W E D P} {i p : M} :
      i ∉ Ω.bad → p ∉ Ω.bad → Mem Ω s (s.ep i) i → (∀ f, ¬ Mem Ω s f p) →
      IStep s (pairS s i p)
  | forward {s : Sys M W E D P} {x y : M} {o : E} {S : Set W} {Vs : Set D} :
      x ∉ Ω.bad → y ∉ Ω.bad → S ⊆ {w | (o, w) ∈ s.old x} →
      (∀ w ∈ S, IAdm Ω L s (s.ep y) w) → IStep s (recv Ω s y S Vs)

inductive IReach : Sys M W E D P → Prop
  | init : IReach (init Ω)
  | step {s s' : Sys M W E D P} : IReach s → IStep Ω L s s' → IReach s'

/-- Every write an honest replica holds passes the id guard of its epoch. -/
def IHAdm (s : Sys M W E D P) : Prop :=
  ∀ m, m ∉ Ω.bad → ∀ w ∈ s.rep m, IAdm Ω L s (s.ep m) w

/-- Every write a replica an honest member left behind holds is labelled with
an epoch of that replica's path. -/
def OldLab (s : Sys M W E D P) : Prop :=
  ∀ m, m ∉ Ω.bad → ∀ o w, (o, w) ∈ s.old m → Under s.doc (L w) o

end Defs

/-! ## The id guard refines the number guard -/

section Refine
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E] {Ω : World M W E D P} {L : W → E}

theorem IAdm.mono {s s' : Sys M W E D P} (hdoc : ∀ f d, s.doc f = some d → s'.doc f = some d)
    {f : E} {w : W} (h : IAdm Ω L s f w) : IAdm Ω L s' f w := by
  rcases h with h | ⟨c, d, hc, hd, hn, hw⟩
  · exact Or.inl h
  · exact Or.inr ⟨c, d, Under.mono hdoc hc, hdoc _ _ hd, hn, hw⟩

/-- The label of an admitted write is an epoch of the receiver's path. -/
theorem IAdm.under {s : Sys M W E D P} {f : E} {w : W} (h : IAdm Ω L s f w) : Under s.doc (L w) f := by
  rcases h with h | ⟨c, d, hc, hd, hn, _⟩
  · exact h ▸ Under.refl
  · exact Under.trans (hn ▸ Under.step hd Under.refl) hc

/-- With labels whose numbers are the epochs' numbers, the id guard admits
only what the number guard admits. -/
theorem IAdm.adm (hL : ∀ w, Ω.lab w = Ω.num (L w)) {s : Sys M W E D P} (ha : Amb Ω s) {f : E}
    {w : W} (h : IAdm Ω L s f w) : Adm Ω s f w := by
  rcases h with h | ⟨c, d, hc, hd, hn, hw⟩
  · exact Or.inr (Or.inl (by rw [hL, h]))
  · refine Or.inr (Or.inr ⟨?_, c, d, hc, hd, by rw [hL, hn], hw⟩)
    have h1 := ha.num_ok c d hd
    have h2 := Under.num_le Ω ha.num_ok hc
    rw [hL, ← hn]; omega

theorem IStep.step (hL : ∀ w, Ω.lab w = Ω.num (L w)) {s s' : Sys M W E D P} (ha : Amb Ω s)
    (h : IStep Ω L s s') : Step Ω (fun _ _ _ => True) s s' := by
  cases h with
  | commit hb hm hwa hwt hlab hdot hpairs => exact Step.commit hb hm hwa hwt (by rw [hL, hlab]) hdot hpairs
  | bmake hb hm hwa hwt hpairs => exact Step.bmake hb hm hwa hwt hpairs
  | sync hra hrb hS hg => exact Step.sync hra hrb hS (fun hb w hw => (hg hb w hw).adm hL ha)
  | issue hb hn heg hnum hiL hL' hR hdisj hset => exact Step.issue hb hn heg hnum hiL hL' hR hdisj hset
  | follow hd hm => exact Step.follow hd hm
  | admit hb hii hd hp hpr => exact Step.admit hb hii hd hp hpr
  | pair hb hpb hii hnot => exact Step.pair hb hpb hii hnot
  | forward hx hy hS hg => exact Step.forward hx hy hS trivial (fun w hw => (hg w hw).adm hL ha)

/-- Every non-forwarding `IStep` is an `Epochs.Step` with no forwarding at all. -/
theorem IStep.step0 (hL : ∀ w, Ω.lab w = Ω.num (L w)) {s s' : Sys M W E D P} (ha : Amb Ω s)
    (h : IStep Ω L s s') :
    Step Ω (fun _ _ _ => False) s s' ∨
      ∃ x y o S Vs, x ∉ Ω.bad ∧ y ∉ Ω.bad ∧ S ⊆ {w | (o, w) ∈ s.old x} ∧
        (∀ w ∈ S, IAdm Ω L s (s.ep y) w) ∧ s' = recv Ω s y S Vs := by
  cases h with
  | commit hb hm hwa hwt hlab hdot hpairs => exact Or.inl (Step.commit hb hm hwa hwt (by rw [hL, hlab]) hdot hpairs)
  | bmake hb hm hwa hwt hpairs => exact Or.inl (Step.bmake hb hm hwa hwt hpairs)
  | sync hra hrb hS hg => exact Or.inl (Step.sync hra hrb hS (fun hb w hw => (hg hb w hw).adm hL ha))
  | issue hb hn heg hnum hiL hL' hR hdisj hset => exact Or.inl (Step.issue hb hn heg hnum hiL hL' hR hdisj hset)
  | follow hd hm => exact Or.inl (Step.follow hd hm)
  | admit hb hii hd hp hpr => exact Or.inl (Step.admit hb hii hd hp hpr)
  | pair hb hpb hii hnot => exact Or.inl (Step.pair hb hpb hii hnot)
  | @forward x y o S Vs hx hy hS hg => exact Or.inr ⟨x, y, o, S, Vs, hx, hy, hS, hg, rfl⟩

theorem IReach.reach (hL : ∀ w, Ω.lab w = Ω.num (L w)) {s : Sys M W E D P} (h : IReach Ω L s) :
    Reach Ω (fun _ _ _ => True) s := by
  induction h with
  | init => exact Reach.init
  | step _ hst ih => exact Reach.step ih (hst.step hL ih.amb)

theorem IReach.amb (hL : ∀ w, Ω.lab w = Ω.num (L w)) {s : Sys M W E D P} (h : IReach Ω L s) :
    Amb Ω s :=
  (h.reach hL).amb

end Refine

/-! ## Labels stay on the path; honest members of one epoch never screen each other -/

section Labels
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E] {Ω : World M W E D P} {L : W → E}

theorem IStep.labels (hL : ∀ w, Ω.lab w = Ω.num (L w)) {s s' : Sys M W E D P} (ha : Amb Ω s)
    (hst : IStep Ω L s s') (hi : IHAdm Ω L s) (ho : OldLab Ω L s) : IHAdm Ω L s' ∧ OldLab Ω L s' := by
  have hdoc := (hst.step hL ha).doc_mono ha
  have holdm : ∀ m, m ∉ Ω.bad → ∀ o w, (o, w) ∈ s.old m → Under s'.doc (L w) o :=
    fun m hm o w h => Under.mono hdoc (ho m hm o w h)
  cases hst with
  | @commit m w hb hm hwa hwt hlab hdot hpairs =>
    refine ⟨?_, holdm⟩
    intro x hx w' hw'
    by_cases hxm : x = m
    · subst hxm
      simp only [mk, Function.update_self, Set.mem_insert_iff] at hw'
      rcases hw' with rfl | hw'
      · exact Or.inl hlab
      · exact IAdm.mono hdoc (hi x hx w' hw')
    · simp only [mk, Function.update_of_ne hxm] at hw'; exact IAdm.mono hdoc (hi x hx w' hw')
  | @bmake m w hb =>
    refine ⟨?_, holdm⟩
    intro x hx w' hw'
    by_cases hxm : x = m
    · subst hxm; exact absurd hb hx
    · simp only [mk, Function.update_of_ne hxm] at hw'; exact IAdm.mono hdoc (hi x hx w' hw')
  | @sync a b f S Vs hra hrb hS hguard =>
    refine ⟨?_, holdm⟩
    intro x hx w' hw'
    by_cases hxa : x = a
    · subst hxa
      simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw'
      rcases hw' with hw' | ⟨hw', _⟩
      · exact hi x hx w' hw'
      · have hf : f = s.ep x := hra.1.resolve_right hx
        exact hf ▸ hguard hx w' hw'
    · simp only [recv, Function.update_of_ne hxa] at hw'; exact hi x hx w' hw'
  | @forward x y o S Vs hx hy hS hguard =>
    refine ⟨?_, holdm⟩
    intro z hz w' hw'
    by_cases hzy : z = y
    · subst hzy
      simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw'
      rcases hw' with hw' | ⟨hw', _⟩
      · exact hi z hz w' hw'
      · exact hguard w' hw'
    · simp only [recv, Function.update_of_ne hzy] at hw'; exact hi z hz w' hw'
  | @issue i e L' R hb hn heg hnum hiL hL'' hR hdisj hset =>
    refine ⟨?_, holdm⟩
    intro x hx w' hw'
    by_cases hxi : x = i
    · subst hxi
      simp only [issueS, Function.update_self]
      have hnew : (issueS s x e L' R).doc e = some ⟨s.ep x, x, L', R, s.vec x, s.rep x, s.rep, s.clock⟩ := by
        simp [issueS]
      rcases hi x hx w' hw' with h | ⟨c, dc, hc, hdc, hcn, hcd⟩
      · exact Or.inr ⟨e, _, Under.refl, hnew, h.symm, ha.rep_vec x w' hw'⟩
      · exact Or.inr ⟨c, dc, Under.step hnew (Under.mono hdoc hc), hdoc _ _ hdc, hcn, hcd⟩
    · simp only [issueS, Function.update_of_ne hxi]
      exact IAdm.mono hdoc (hi x hx w' hw')
  | @follow m f d hd hmf =>
    refine ⟨?_, ?_⟩
    · intro x hx w' hw'
      by_cases hxm : x = m
      · subst hxm; simp [followS] at hw'
      · simp only [followS, Function.update_of_ne hxm] at hw' ⊢; exact hi x hx w' hw'
    · intro x hx o w' h
      by_cases hxm : x = m
      · subst hxm
        simp only [followS, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at h
        rcases h with h | ⟨h1, h2⟩
        · exact holdm x hx o w' h
        · subst h1; exact Under.mono hdoc (hi x hx w' h2).under
      · simp only [followS, Function.update_of_ne hxm] at h; exact holdm x hx o w' h
  | @admit i p d =>
    exact ⟨fun x hx w' hw' => IAdm.mono hdoc (hi x hx w' hw'), holdm⟩
  | @pair i p hb hpb hii hnot =>
    refine ⟨?_, holdm⟩
    intro x hx w' hw'
    by_cases hxp : x = p
    · subst hxp; simp [pairS] at hw'
    · simp only [pairS, Function.update_of_ne hxp] at hw' ⊢; exact IAdm.mono hdoc (hi x hx w' hw')

theorem IReach.labels (hL : ∀ w, Ω.lab w = Ω.num (L w)) {s : Sys M W E D P} (hr : IReach Ω L s) :
    IHAdm Ω L s ∧ OldLab Ω L s := by
  induction hr with
  | init =>
    exact ⟨fun _ _ w hw => absurd hw (Set.notMem_empty _), fun _ _ _ _ h => absurd h (Set.notMem_empty _)⟩
  | step hr hst ih => exact hst.labels hL (hr.amb hL) ih.1 ih.2

/-- **No screening within an epoch, with epoch ids.** Two honest devices in
the same epoch take everything each other holds: `Screened` between them never happens. -/
theorem never_screened (hL : ∀ w, Ω.lab w = Ω.num (L w)) {s : Sys M W E D P} (hr : IReach Ω L s)
    {a b : M} (hb : b ∉ Ω.bad) (hab : s.ep a = s.ep b) : ∀ w ∈ s.rep b, IAdm Ω L s (s.ep a) w := by
  intro w hw; rw [hab]; exact (hr.labels hL).1 b hb w hw

end Labels

/-! ## R2 with forwarding from any branch -/

section R2
variable {M W E D P : Type} [DecidableEq M] [DecidableEq E] {Ω : World M W E D P} {L : W → E}
  {e' : E} {d0 : Doc M W E D}

/-- The forward step keeps `Inv2` with no rule about where the forwarded
replica comes from: what the id guard admits from outside `e'`'s subtree
has its dot under `d0`'s cut, so by (HC) it was made before the rekey. -/
theorem forward_inv2 (hC : ∀ w, d0.time ≤ Ω.wtime w → Ω.dot w ∉ d0.cut)
    {s : Sys M W E D P} (ha : Amb Ω s) (ho : OldLab Ω L s) (hd0 : s.doc e' = some d0)
    {Pre : P → Prop} (hpre : ∀ p, Ω.ptime p < d0.time → Pre p)
    (hi : Inv2 Ω e' d0 True Pre s) {x y : M} {o : E} {S : Set W} {Vs : Set D}
    (hx : x ∉ Ω.bad) (hS : S ⊆ {w | (o, w) ∈ s.old x}) (hguard : ∀ w ∈ S, IAdm Ω L s (s.ep y) w) :
    Inv2 Ω e' d0 True Pre (recv Ω s y S Vs) := by
  refine ⟨?_, hi.good_old, hi.out_mem⟩
  intro z hz w' hw'
  by_cases hzy : z = y
  · subst hzy
    simp only [recv, Function.update_self, Set.mem_union, Set.mem_ofPred_eq] at hw'
    rcases hw' with hw' | ⟨hw', _⟩
    · exact hi.good z hz w' hw'
    · have hold : (o, w') ∈ s.old x := hS hw'
      by_cases hdo : Under s.doc e' o
      · exact hi.good_old x o w' hold hdo
      · have hlo : Under s.doc (L w') o := ho x hx o w' hold
        have hcut : Ω.dot w' ∈ d0.cut := by
          rcases hguard w' hw' with h | ⟨c, dc, hc, hdc, hcn, hcd⟩
          · exact absurd (Under.trans hz (h ▸ hlo)) hdo
          · by_cases hce : c = e'
            · subst hce; rw [hd0] at hdc; cases hdc; exact hcd
            · rcases Under.total hc hz with hce' | hec
              · exact ha.cut_mono e' d0 hd0 c dc (Under.back hce' hce hd0) hdc hcd
              · exact absurd (Under.trans (hcn ▸ Under.back hec (Ne.symm hce) hdc) hlo) hdo
        have htime : Ω.wtime w' < d0.time := by
          by_contra hle; exact hC w' (not_lt.1 hle) hcut
        right; right
        exact ⟨trivial, hcut, htime, fun p hp _ => hpre p (lt_of_le_of_lt (Ω.pairs_time w' p hp) htime)⟩
  · simp only [recv, Function.update_of_ne hzy] at hw'; exact hi.good z hz w' hw'

theorem IReach.inv2 (hL : ∀ w, Ω.lab w = Ω.num (L w)) (h0 : ¬ Ω.lax0) (hbad : Ω.bad ⊆ d0.removed)
    (hC : ∀ w, d0.time ≤ Ω.wtime w → Ω.dot w ∉ d0.cut) {s : Sys M W E D P} (hr : IReach Ω L s)
    (hd0 : s.doc e' = some d0) :
    Inv2 Ω e' d0 True (fun p => BaseP Ω d0 p ∨ Ω.ptime p < d0.time) s := by
  -- The hypotheses of `Epochs.Step.inv2` for steps that do not forward.
  have H : Hyp Ω (fun _ _ _ => False) d0 True (fun p => BaseP Ω d0 p ∨ Ω.ptime p < d0.time) :=
    ⟨hbad, fun w hw p hp => Or.inl ⟨w, hw, hp⟩, fun _ _ _ h => h.elim, fun p hp => Or.inr hp,
      fun _ hl => absurd hl h0, fun _ => hC⟩
  induction hr with
  | init => cases hd0
  | @step s s' hr hst ih =>
    have ha := hr.amb hL
    have ho := (hr.labels hL).2
    have hdoc := (hst.step hL ha).doc_mono ha
    cases h : s.doc e' with
    | none => exact (hst.step hL ha).inv2_new ha h hd0
    | some d1 =>
      have : d1 = d0 := by
        have := hdoc e' d1 h; rw [hd0] at this; cases this; rfl
      subst this
      rcases hst.step0 hL ha with h0' | ⟨x, y, o, S, Vs, hx, hy, hS, hg, rfl⟩
      · exact h0'.inv2 H ha h (ih h)
      · exact forward_inv2 hC ha ho h (fun p hp => Or.inr hp) (ih h) hx hS hg

/-- **R2 with forwarding, labels as epoch ids** (G4 fixed). Let rekey `d0`
open `e'` and remove every hostile device. A member may forward any replica
it left behind — from its own path or from a sibling branch it moved away
from — and the id guard decides. Then no write made after the cut (`Post`)
is in any replica of `e'` or a later epoch of its branch, and every field
pair a removed device authored there is a base pair or older than the
rekey. Compared with `Epochs.r2_guard`: (HB) is gone (no rule restricts
where forwarded replicas come from), (HL) is gone (epoch 0 screens tags,
`¬ lax0`, as the code does (G1)); only (HC) remains. -/
theorem r2_guard (hL : ∀ w, Ω.lab w = Ω.num (L w)) (h0 : ¬ Ω.lax0) {s : Sys M W E D P}
    (hr : IReach Ω L s) (hd0 : s.doc e' = some d0) (hbad : Ω.bad ⊆ d0.removed)
    (hC : ∀ w, d0.time ≤ Ω.wtime w → Ω.dot w ∉ d0.cut) {m : M}
    (hm : Under s.doc e' (s.ep m)) {w : W} (hw : w ∈ s.rep m) :
    ¬ Post Ω d0 w ∧
      ∀ p ∈ Ω.pairs w, Ω.pauth p ∈ d0.removed → BaseP Ω d0 p ∨ Ω.ptime p < d0.time := by
  have hg := (hr.inv2 hL h0 hbad hC hd0).good m hm w hw
  have hb := (hr.amb hL).doc_base e' d0 hd0
  refine ⟨?_, ?_⟩
  · rintro ⟨hx, hpost⟩
    rcases hg with h | ⟨h, _⟩ | ⟨_, hc, ht, _⟩
    · rcases hpost with h' | h'
      · exact absurd (hb w h).1 (not_lt.2 h')
      · exact h' (hb w h).2
    · exact h hx
    · rcases hpost with h' | h'
      · exact absurd ht (not_lt.2 h')
      · exact h' hc
  · intro p hp hpx
    rcases hg with h | ⟨_, h⟩ | ⟨_, _, _, h⟩
    · exact Or.inl ⟨w, h, hp⟩
    · exact h p hp hpx
    · exact h p hp hpx

end R2

/-! ## The counterexamples, with labels as epoch ids -/

namespace Cex

open SyncModel.Epochs.Cex

/-- `Epochs.Cex.sibling`'s labels as epoch ids: write 3 is device 3's write in
its own epoch 2 (the sibling, numbered 1); write 2 is device 2's in epoch 0. -/
def LB (w : ℕ) : ℕ := if w = 3 then 2 else 0

theorem lb_num : ∀ w, wB.lab w = wB.num (LB w) := by
  intro w; by_cases h : w = 3 <;> simp [wB, LB, num1, h]

/-- The run of `Epochs.Cex.sibling` up to the forward is a run here too: the
sibling rekey, device 3's write merging device 2's post-cut field, device 3's
move to device 0's branch with its old replica kept aside. -/
theorem sibling_reach : IReach wB LB b6 := by
  have hd : b1.doc 1 = some (rk {0, 3} ∅ ∅ (fun _ => ∅) 0) := by simp [b1, issueS, init, rk, wB]
  have hd5 : b5.doc 1 = some (rk {0, 3} ∅ ∅ (fun _ => ∅) 0) := by
    simpa [b5, mk, b4, issueS, b3, b2, recv] using hd
  refine IReach.step (s := b5) (IReach.step (s := b4) (IReach.step (s := b3) (IReach.step (s := b2) (IReach.step (s := b1) (IReach.step
    IReach.init ?_) ?_) ?_) ?_) ?_) ?_
  · exact IStep.issue (by simp [wB]) rfl (by simp [wB]) (by simp [wB, num1, init]) (by simp)
      (by intro x hx; left; simp [init, wB] at hx ⊢; omega)
      (by intro x hx; left; simp [init, wB] at hx ⊢; omega)
      (Set.disjoint_left.2 (by simp)) (by intro d hd; simp [init, wB] at hd)
  · exact IStep.commit (by simp [wB]) (Or.inl ⟨by simp [b1, issueS, init, wB], by simp [wB]⟩)
      (by simp [wB]) (by simp [wB, b1, issueS, init]) (by simp [LB, b1, issueS, init, wB])
      (by simp [b1, issueS, init]) (by intro p hp; left; right; simp [wB, newP, b1, issueS, init] at hp ⊢)
  · refine IStep.sync (f := 0) (a := 3) (b := 2) ⟨Or.inl (by simp [b2, mk, b1, issueS, init, wB]), Or.inl ⟨rfl, by simp [wB]⟩⟩
      ⟨Or.inl (by simp [b2, mk, b1, issueS, init, wB]), Or.inl ⟨rfl, by simp [wB]⟩⟩
      (by simp [b2, mk]) (fun _ w hw => ?_)
    simp at hw; subst hw; left; simp [LB]
  · exact IStep.issue (by simp [wB]) (by simp [b3, recv, b2, mk, b1, issueS, init])
      (by simp [wB]) (by simp [wB, num1, b3, recv, b2, mk, b1, issueS, init]) (by simp)
      (by intro x hx; simp at hx; subst hx; left; simp [b3, recv, b2, mk, b1, issueS, init, wB])
      (by intro x hx; simp at hx) (Set.disjoint_left.2 (by simp))
      (by intro d hd; simp [b3, recv, b2, mk, b1, issueS, init, wB] at hd)
  · exact IStep.commit (m := 3) (w := 3) (by simp [wB])
      (Or.inr (Or.inl ⟨⟨b3.ep 3, 3, {3}, ∅, b3.vec 3, b3.rep 3, b3.rep, b3.clock⟩, by simp [b4, issueS], by simp⟩))
      (by simp [wB]) (by simp [wB, b4, issueS, b3, recv, b2, mk, b1, init])
      (by simp [LB, b4, issueS])
      (by simp [wB, b4, issueS, b3, recv, b2, mk, b1, init])
      (by intro p hp; left; left; left; refine ⟨2, ?_, by simpa [wB] using hp⟩
          simp [b4, issueS, b3, recv, b2, mk, b1, init, wB])
  · exact IStep.follow (d := rk {0, 3} ∅ ∅ (fun _ => ∅) 0) (by simpa [b5, mk, b4, issueS, b3, b2, recv] using hd)
      (Or.inr (Or.inl ⟨_, hd5, by simp [rk]⟩))

/-- **`Epochs.Cex.sibling` is not a run any more.** In the reachable state
`b6` (device 3 in device 0's epoch 1, its sibling replica kept aside), the
merged write 3 — labelled with the sibling epoch 2 — does not pass the id
guard of epoch 1: epoch 2 is on no path to epoch 1. So no forward that
carries it is a step (`IStep.forward` needs the guard for every write sent);
what remains of the counterexample is nothing, and `r2_guard` above shows
no other run does better. -/
theorem sibling_refused :
    IReach wB LB b6 ∧ b6.ep 3 = 1 ∧ (2, 3) ∈ b6.old 3 ∧ 1 ∈ wB.pairs 3 ∧
      wB.pauth 1 ∈ (rk {0, 3} ∅ ∅ (fun _ => ∅) 0).removed ∧ ¬ IAdm wB LB b6 (b6.ep 3) 3 := by
  refine ⟨sibling_reach, by simp [b6, followS], ?_, by simp [wB], by simp [wB, rk], ?_⟩
  · simp [b6, followS, b5, mk, b4, issueS]
  · have hep : b6.ep 3 = 1 := by simp [b6, followS]
    have h0 : b6.doc 0 = none := by simp [b6, followS, b5, mk, b4, issueS, b3, recv, b2, b1, init]
    have h1 : b6.doc 1 = some (rk {0, 3} ∅ ∅ (fun _ => ∅) 0) := by
      simp [b6, followS, b5, mk, b4, issueS, b3, recv, b2, b1, init, rk, wB]
    rw [hep]
    rintro (h | ⟨c, dc, hc, hdc, hcn, _⟩)
    · simp [LB] at h
    · -- the path to epoch 1 is {1, 0}; epoch 1 opens from 0, epoch 0 has no rekey
      cases hc with
      | refl => rw [h1] at hdc; cases hdc; simp [rk, LB] at hcn
      | step hd' hc' =>
        rw [h1] at hd'; cases hd'
        cases hc' with
        | refl => change b6.doc 0 = some _ at hdc; rw [h0] at hdc; cases hdc
        | step hd'' _ => change b6.doc 0 = some _ at hd''; rw [h0] at hd''; cases hd''

/-- (HC) is still needed: the run of `Epochs.Cex.dot_under_cut` (a forged
write under a dot the cut covers, made after the rekey, forwarded before the
base arrives) is a run of this model, with the epoch-0 label. The code
closes it by the "settled" rule (VERIFY_FINDINGS G3), not by labels. -/
def LC (_ : ℕ) : ℕ := 0

theorem dot_under_cut_id :
    IReach wC LC c6 ∧ (∀ w, wC.lab w = wC.num (LC w)) ∧ c6.doc 1 = some (rk {0, 1} {20} {4} c1.rep 1) ∧
    wC.bad ⊆ (rk {0, 1} {20} {4} c1.rep 1).removed ∧ ¬ wC.lax0 ∧ c6.ep 1 = 1 ∧ 5 ∈ c6.rep 1 ∧
    Post wC (rk {0, 1} {20} {4} c1.rep 1) 5 := by
  have hd : c2.doc 1 = some (rk {0, 1} {20} {4} c1.rep 1) := by
    simp [c2, issueS, c1, mk, init, rk, wC]
  have hd4 : c4.doc 1 = some (rk {0, 1} {20} {4} c1.rep 1) := by simpa [c4, recv, c3, mk] using hd
  refine ⟨?_, fun w => by simp [wC, LC, num1], by simpa [c6, c5, recv, followS] using hd4,
    by simp [wC, rk], fun h => h, by simp [c6, recv, c5, followS], by simp [c6, recv, c5, followS],
    by simp [Post, wC, rk]⟩
  refine IReach.step (s := c5) (IReach.step (s := c4) (IReach.step (s := c3) (IReach.step (s := c2) (IReach.step (s := c1) (IReach.step
    IReach.init ?_) ?_) ?_) ?_) ?_) ?_
  · exact IStep.commit (by simp [wC]) (Or.inl ⟨rfl, by simp [wC]⟩) (by simp [wC])
      (by simp [wC, init]) (by simp [LC, init, wC]) (by simp [init])
      (by intro p hp; simp [wC] at hp)
  · exact IStep.issue (by simp [wC]) (by simp [c1, mk, init]) (by simp [wC])
      (by simp [wC, num1, c1, mk, init]) (by simp)
      (by intro x hx; left; simp [c1, mk, init, wC] at hx ⊢; omega)
      (by intro x hx; left; simp [c1, mk, init, wC] at hx ⊢; omega)
      (Set.disjoint_left.2 (by simp)) (by intro d hd; simp [c1, mk, init, wC] at hd)
  · exact IStep.bmake (by simp [wC]) (Or.inl ⟨by simp [c2, issueS, c1, mk, init, wC], by simp [wC]⟩)
      (by simp [wC]) (by simp [wC, c2, issueS, c1, mk, init]) (by intro p hp; simp [wC] at hp)
  · refine IStep.sync (f := 0) (a := 1) (b := 2) ⟨Or.inl (by simp [c3, mk, c2, issueS, c1, init, wC]), Or.inl ⟨rfl, by simp [wC]⟩⟩
      ⟨Or.inl (by simp [c3, mk, c2, issueS, c1, init, wC]), Or.inl ⟨rfl, by simp [wC]⟩⟩
      (by simp [c3, mk]) (fun _ w hw => ?_)
    simp at hw; subst hw; left; simp [LC]
  · exact IStep.follow (d := rk {0, 1} {20} {4} c1.rep 1) hd4
      (Or.inr (Or.inl ⟨_, hd4, by simp [rk]⟩))
  · refine IStep.forward (x := 1) (o := 0) (by simp [wC]) (by simp [wC]) ?_ ?_
    · intro w hw; simp at hw; subst hw
      simp [c5, followS, c4, recv, c3, mk, c2, issueS, c1, init, wC]
    · intro w hw; simp at hw; subst hw
      right
      refine ⟨1, rk {0, 1} {20} {4} c1.rep 1, ?_, ?_, ?_, ?_⟩
      · simp [c5, followS]; exact Under.refl
      · simpa [c5, followS] using hd4
      · simp [rk, LC]
      · simp [rk, wC]

end Cex

end SyncModel.EpochIds
