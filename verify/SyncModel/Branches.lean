import Mathlib.Data.Set.Basic
import Mathlib.Data.List.Basic
import Mathlib.Tactic

/-!
# Branches of epochs, late followers and membership (R4, R5, R6)

`core/src/member/mod.rs`: `Tree`, `choose`, `decide`, `intent_left`,
`anchored`, `chain_ok`. Documents are given as a set `T` of rekeys (each opens
epoch `id` from `frm`, by `issuer`, listing `listed`, removing `removed`);
`key d` orders rekeys by issuer seniority, then document id (`issuer_rank`,
then `id()`), and is injective on the documents (ids are hashes).

- `Pick T e m d`: among the rekeys from `e` that list `m`, `d` has the least
  key (`choose`'s step). `Win T e d`: least key among all rekeys from `e`
  (`Tree::winner`). `Walk T m e f`: `choose` from `e` ends in `f`.
- **R4.** `walk_det`: the choice depends only on the set of known documents
  (two devices that know the same documents decide the same).
  `follows_main`: a member listed by every winner along the main line ends at
  the main line's last epoch; so all such members end in one epoch of one
  branch (`same_epoch`), where their replicas converge (`Epochs.never_screened`
  + the store's `sync_both_ways`/`Chain.converge`). `mutual_split`: two
  members who removed each other from one epoch split by seniority: the
  senior issuer's rekey is the main line's, everyone it lists follows it, the
  junior stays on its own branch. `reissue_voids` / `intent_cases`: a removal
  intent is either void (no target is a member any more) or re-issued, and
  then void on the issuer's new epoch. Q6: `Lost` (`lost_on_path`) judges
  the epochs before the walk's entry: `admitted_junior_lost` (an admission
  into a branch that lost does not undo the winner's removal: the junior of
  a mutual removal stays outvoted), `main_not_lost` (a re-pairing on the main
  line is not affected).
- **R5.** `late_follower`: a device asleep in epoch `o` that meets, in room
  `o`, a member lingering there and knowing the documents of its path, gets
  (one document exchange per hop) every document from the epochs on that
  path and their keys, and then chooses the same end epoch.
- **R6.** `anchored_intro`, `removed_not_member`, `no_puppet`: with
  signatures unforgeable (a card's certificate is signed by its predecessor's
  key only if that device introduced it in that epoch, or is hostile), a
  chain anchored in epoch `e` consists of an anchor's recorded chain followed
  by devices each introduced in `e` by the previous one; a device that is
  neither an anchor of `e` nor was introduced in `e` cannot be a member of
  `e` and cannot introduce anyone into it.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Branches

structure RDoc (M E : Type) where
  id : E
  frm : E
  issuer : M
  listed : Set M
  removed : Set M

variable {M E : Type} (key : RDoc M E → Nat)

/-- `choose`'s step: the most senior rekey from `e` that lists `m`. -/
def Pick (T : Set (RDoc M E)) (e : E) (m : M) (d : RDoc M E) : Prop :=
  d ∈ T ∧ d.frm = e ∧ m ∈ d.listed ∧ ∀ d' ∈ T, d'.frm = e → m ∈ d'.listed → key d ≤ key d'

/-- `Tree::winner`: the most senior rekey from `e`. -/
def Win (T : Set (RDoc M E)) (e : E) (d : RDoc M E) : Prop :=
  d ∈ T ∧ d.frm = e ∧ ∀ d' ∈ T, d'.frm = e → key d ≤ key d'

/-- `choose` from `e` ends in `f` (`stop = current` or `removed`/`waiting`). -/
inductive Walk (T : Set (RDoc M E)) (m : M) : E → E → Prop
  | stop {e : E} : (∀ d ∈ T, d.frm = e → m ∉ d.listed) → Walk T m e e
  | next {e f : E} {d : RDoc M E} : Pick key T e m d → Walk T m d.id f → Walk T m e f

/-- The main line from `e`: always the winner. -/
inductive Main (T : Set (RDoc M E)) : E → E → Prop
  | stop {e : E} : (∀ d ∈ T, d.frm ≠ e) → Main T e e
  | next {e f : E} {d : RDoc M E} : Win key T e d → Main T d.id f → Main T e f

variable {key}

theorem pick_unique {T : Set (RDoc M E)} (hk : ∀ d ∈ T, ∀ d' ∈ T, key d = key d' → d = d')
    {e : E} {m : M} {d d' : RDoc M E} (h : Pick key T e m d) (h' : Pick key T e m d') : d = d' :=
  hk d h.1 d' h'.1 (le_antisymm (h.2.2.2 d' h'.1 h'.2.1 h'.2.2.1) (h'.2.2.2 d h.1 h.2.1 h.2.2.1))

/-- **R4: the choice is a function of the known documents.** -/
theorem walk_det {T : Set (RDoc M E)} (hk : ∀ d ∈ T, ∀ d' ∈ T, key d = key d' → d = d')
    {m : M} {e f f' : E} (h : Walk key T m e f) (h' : Walk key T m e f') : f = f' := by
  induction h generalizing f' with
  | stop hn =>
    cases h' with
    | stop _ => rfl
    | next hp _ => exact absurd hp.2.2.1 (hn _ hp.1 hp.2.1)
  | next hp _ ih =>
    cases h' with
    | stop hn => exact absurd hp.2.2.1 (hn _ hp.1 hp.2.1)
    | next hp' hw' => rw [pick_unique hk hp hp'] at ih; exact ih hw'

/-- A winner that lists `m` is `m`'s pick. -/
theorem win_pick {T : Set (RDoc M E)} {e : E} {m : M} {d : RDoc M E} (h : Win key T e d)
    (hm : m ∈ d.listed) : Pick key T e m d :=
  ⟨h.1, h.2.1, hm, fun d' hd' hf _ => h.2.2 d' hd' hf⟩

/-- **R4: members on the main line end at its last epoch.** A member listed by
every winner of the main line from `e` to `f` follows it to `f`. -/
theorem follows_main {T : Set (RDoc M E)} {m : M} {e f : E} (h : Main key T e f)
    (hl : ∀ e' d, Win key T e' d → m ∈ d.listed) : Walk key T m e f := by
  induction h with
  | stop hn => exact Walk.stop (fun d hd hf => absurd hf (hn d hd))
  | next hw _ ih => exact Walk.next (win_pick hw (hl _ _ hw)) ih

theorem same_epoch {T : Set (RDoc M E)} (hk : ∀ d ∈ T, ∀ d' ∈ T, key d = key d' → d = d')
    {a b : M} {e f fa fb : E} (h : Main key T e f)
    (ha : ∀ e' d, Win key T e' d → a ∈ d.listed) (hb : ∀ e' d, Win key T e' d → b ∈ d.listed)
    (hwa : Walk key T a e fa) (hwb : Walk key T b e fb) : fa = f ∧ fb = f :=
  ⟨walk_det hk hwa (follows_main h ha), walk_det hk hwb (follows_main h hb)⟩

/-- **R4: mutual removal splits by seniority.** From epoch `e`, `a` issued `da`
removing `b`, `b` issued `db` removing `a`, `a` is more senior (`key da <
key db`) and `da` is the winner. Then `a` and every member `da` lists take
`da`; `b` (listed only by `db` among the rekeys that list it, here: `db` is
its pick) takes `db`. -/
theorem mutual_split {T : Set (RDoc M E)} {e : E} {a b : M} {da db : RDoc M E}
    (hwin : Win key T e da) (hda : a ∈ da.listed ∧ b ∈ da.removed)
    (hdisj : Disjoint da.listed da.removed) (hdb : Pick key T e b db) :
    Pick key T e a da ∧ (∀ c ∈ da.listed, Pick key T e c da) ∧ b ∉ da.listed ∧ Pick key T e b db :=
  ⟨win_pick hwin hda.1, fun c hc => win_pick hwin hc,
    fun h => Set.disjoint_left.1 hdisj h hda.2, hdb⟩

/-- `intent_left`: the targets still members of the epoch I am in. -/
def intentLeft (targets members : Set M) : Set M := targets ∩ members

/-- Re-issuing the intent from my epoch removes what is left; on the new
epoch (members ⊆ the old ones, not the removed) nothing is left. -/
theorem reissue_voids {targets members listed removed : Set M}
    (hrem : intentLeft targets members ⊆ removed) (hlist : listed ⊆ members)
    (hdisj : Disjoint listed removed) : intentLeft targets listed = ∅ := by
  ext x
  simp only [intentLeft, Set.mem_inter_iff, Set.mem_empty_iff_false, iff_false, not_and]
  intro ht hl
  exact Set.disjoint_left.1 hdisj hl (hrem ⟨ht, hlist hl⟩)

/-- **R4: pending intents are re-issued or void.** On whichever epoch a device
ends (moved to a more senior branch or not), its intent is either void there,
or the device re-issues it (`after_settle`), after which it is void. -/
theorem intent_cases (targets members : Set M) :
    intentLeft targets members = ∅ ∨
      ∀ listed removed, intentLeft targets members ⊆ removed → listed ⊆ members →
        Disjoint listed removed → intentLeft targets listed = ∅ := by
  by_cases h : intentLeft targets members = ∅
  · exact Or.inl h
  · exact Or.inr fun _ _ h1 h2 h3 => reissue_voids h1 h2 h3

/-! ## Q6: the epochs before the walk's entry

`choose` walks from the epoch of the device's last certificate (its entry):
an admission into a later epoch, possibly on a branch that lost. The epochs on
the path to the entry are not walked, so the walk alone would miss a removal
by the winner there. `choose` judges them too (`lost_on_path`): `Lost T m l`
holds of the rekeys `l` on the path, and then `m` is `outvoted`. -/

/-- `lost_on_path`: some rekey `d` on the path is not the winner from its
epoch `d.frm`, and that winner removes `m`. -/
def Lost (key : RDoc M E → Nat) (T : Set (RDoc M E)) (m : M) (l : List (RDoc M E)) : Prop :=
  ∃ d ∈ l, ∃ w, Win key T d.frm w ∧ w ≠ d ∧ m ∈ w.removed

/-- **Q6: an admission on a losing branch does not undo a mutual removal.**
The senior issuer's `da` wins from `e` and removes `b`; if `b`'s path to its
entry goes on from `e` through any other rekey `d` (a sibling branch `b` was
admitted into, before or after the removal), `b` is outvoted there, wherever
its entry lies below `d`. With `mutual_split` (the walk from `e` itself), the
junior is on the main line by no entry. -/
theorem admitted_junior_lost {T : Set (RDoc M E)} {e : E} {b : M} {da d : RDoc M E}
    {l : List (RDoc M E)} (hwin : Win key T e da) (hb : b ∈ da.removed) (hd : d ∈ l)
    (hfrm : d.frm = e) (hne : d ≠ da) : Lost key T b l :=
  ⟨d, hd, da, by rw [hfrm]; exact hwin, fun h => hne h.symm, hb⟩

/-- **Q6: a re-pairing on the main line is not affected.** A path of winners
(an admission into an epoch of the main line) is never `Lost`. -/
theorem main_not_lost {T : Set (RDoc M E)} (hk : ∀ d ∈ T, ∀ d' ∈ T, key d = key d' → d = d')
    {m : M} {l : List (RDoc M E)} (hl : ∀ d ∈ l, Win key T d.frm d) : ¬ Lost key T m l := by
  rintro ⟨d, hd, w, hw, hne, -⟩
  have h := hl d hd
  exact hne (hk w hw.1 d h.1 (le_antisymm (hw.2.2 d h.1 h.2.1) (h.2.2 w hw.1 hw.2.1)))

/-! ## R5: the late follower -/

/-- The epochs of a walk, in order (`Path T m [e₀, …, eₙ]`: picks e₀ → … → eₙ, stop). -/
inductive Path (key : RDoc M E → Nat) (T : Set (RDoc M E)) (m : M) : List E → Prop
  | stop {e : E} : (∀ d ∈ T, d.frm = e → m ∉ d.listed) → Path key T m [e]
  | next {e : E} {d : RDoc M E} {l : List E} : Pick key T e m d → Path key T m (d.id :: l) →
      Path key T m (e :: d.id :: l)

theorem Path.walk {T : Set (RDoc M E)} {m : M} {l : List E} (h : Path key T m l) :
    ∃ e f, l.head? = some e ∧ l.getLast? = some f ∧ Walk key T m e f := by
  induction h with
  | @stop e hn => exact ⟨e, e, rfl, rfl, Walk.stop hn⟩
  | @next e d l hp _ ih =>
    obtain ⟨e', f, he, hf, hw⟩ := ih
    simp only [List.head?_cons, Option.some.injEq] at he; subst he
    exact ⟨e, f, rfl, by simpa using hf, Walk.next hp hw⟩

/-- One exchange in room `o`: the late device takes every document of `T` (the
lingering member's) whose `from` key it holds, and opens the wraps meant for it. -/
def gossip (T : Set (RDoc M E)) (z : M) (st : Set E × Set (RDoc M E)) : Set E × Set (RDoc M E) :=
  (st.1 ∪ {e | ∃ d ∈ T, d.frm ∈ st.1 ∧ z ∈ d.listed ∧ d.id = e}, st.2 ∪ {d ∈ T | d.frm ∈ st.1})

theorem gossip_mono (T : Set (RDoc M E)) (z : M) (st : Set E × Set (RDoc M E)) :
    st.1 ⊆ (gossip T z st).1 ∧ st.2 ⊆ (gossip T z st).2 :=
  ⟨Set.subset_union_left, Set.subset_union_left⟩

theorem iter_mono (T : Set (RDoc M E)) (z : M) (n : Nat) (st : Set E × Set (RDoc M E)) :
    st.1 ⊆ ((gossip T z)^[n] st).1 ∧ st.2 ⊆ ((gossip T z)^[n] st).2 := by
  induction n generalizing st with
  | zero => exact ⟨le_refl _, le_refl _⟩
  | succ n ih =>
    rw [Function.iterate_succ_apply]
    obtain ⟨h1, h2⟩ := gossip_mono T z st
    exact ⟨h1.trans (ih _).1, h2.trans (ih _).2⟩

/-- A smaller document set holding every document of `T` from the path's
epochs gives the same path. -/
theorem path_mono {T T' : Set (RDoc M E)} {m : M} {l : List E} (h : Path key T m l)
    (hsub : T' ⊆ T) (hon : ∀ e ∈ l, ∀ d ∈ T, d.frm = e → d ∈ T') : Path key T' m l := by
  induction h with
  | @stop e hn => exact Path.stop (fun d hd hf => hn d (hsub hd) hf)
  | @next e d l hp _ ih =>
    have hd : d ∈ T' := hon e (List.mem_cons_self ..) d hp.1 hp.2.1
    refine Path.next ⟨hd, hp.2.1, hp.2.2.1, fun d' hd' hf hm => hp.2.2.2 d' (hsub hd') hf hm⟩ ?_
    exact ih (fun e' he' => hon e' (List.mem_cons_of_mem _ he'))

/-- After `|l|` exchanges along a path `e₀ … eₙ` of `z`'s picks, starting with
the key of `e₀`, `z` holds every document of `T` from `e₀ … eₙ`. -/
theorem gossip_path {T : Set (RDoc M E)} {z : M} {l : List E} (hp : Path key T z l) :
    ∀ st : Set E × Set (RDoc M E), (∀ e0, l.head? = some e0 → e0 ∈ st.1) →
      ∀ e ∈ l, ∀ d ∈ T, d.frm = e → d ∈ ((gossip T z)^[l.length] st).2 := by
  induction hp with
  | @stop e hn =>
    intro st hst e' he' d hd hf
    simp only [List.mem_singleton] at he'; subst he'
    have := hst e' rfl
    simp only [List.length_singleton, Function.iterate_one, gossip]
    exact Or.inr ⟨hd, hf ▸ this⟩
  | @next e d l hpk _ ih =>
    intro st hst e' he' d' hd' hf
    have hst' := hst e rfl
    simp only [List.length_cons]
    rw [Function.iterate_succ_apply]
    have hkey : d.id ∈ (gossip T z st).1 := Or.inr ⟨d, hpk.1, hpk.2.1 ▸ hst', hpk.2.2.1, rfl⟩
    rcases List.mem_cons.1 he' with rfl | he''
    · have : d' ∈ (gossip T z st).2 := Or.inr ⟨hd', hf ▸ hst'⟩
      exact (iter_mono T z _ _).2 this
    · exact ih (gossip T z st) (fun e0 h => by simp at h; exact h ▸ hkey) e' he'' d' hd' hf

/-- **R5.** A device `z` asleep in epoch `o` holds `o`'s key and meets, in room
`o`, a member that lingers there and knows the documents `T` (the member's).
If `z`'s choice in `T` from `o` is the path `o = e₀ → … → eₙ` (it is listed —
or, in the code, admitted — at each hop), then after `n + 1` document
exchanges in that room `z` knows a set of documents in which it makes the
same choice: it follows to `eₙ` on its own, carrying its log (R3). The room
must still be open: the member lingers in `o` (3 epochs, 180 days in the code). -/
theorem late_follower {T : Set (RDoc M E)} {z : M} {l : List E} (hp : Path key T z l)
    {o : E} (ho : l.head? = some o) (D0 : Set (RDoc M E)) (hD0 : D0 ⊆ T) :
    ((gossip T z)^[l.length] ({o}, D0)).2 ⊆ T ∧ Path key ((gossip T z)^[l.length] ({o}, D0)).2 z l := by
  have hsub : ∀ n (s : Set E × Set (RDoc M E)), s.2 ⊆ T → ((gossip T z)^[n] s).2 ⊆ T := by
    intro n
    induction n with
    | zero => intro s h; exact h
    | succ n ih =>
      intro s h
      rw [Function.iterate_succ_apply]
      exact ih _ (Set.union_subset h (fun d hd => hd.1))
  have hT := hsub l.length ({o}, D0) hD0
  refine ⟨hT, path_mono hp hT ?_⟩
  exact gossip_path hp ({o}, D0) (fun e0 h => by rw [ho] at h; cases h; rfl)

/-! ## R6: membership needs a certificate chain -/

/-- A card: the device it names, who certified it, in which epoch. -/
structure Card (M E : Type) where
  dev : M
  by_ : M
  ep : E

variable {M E : Type}

/-- `chain_ok`: every card after the first is certified by the previous card's
device, and that signature verified (`sig s c`: `s`'s key signed `c`). -/
def ChainOk (sig : M → Card M E → Prop) : List (Card M E) → Prop
  | [] => False
  | [_] => True
  | a :: b :: l => b.by_ = a.dev ∧ sig a.dev b ∧ ChainOk sig (b :: l)

/-- `anchored`: a prefix of the chain is the recorded chain of an anchor of
`e` (`rec x = some c`: anchor `x` is recorded with chain `c`), and every card
after it was certified in `e`. -/
def Anchored (rec : M → Option (List (Card M E))) (e : E) (ch : List (Card M E)) : Prop :=
  ∃ pre post : List (Card M E), ch = pre ++ post ∧ (∃ a, pre.getLast? = some a ∧ rec a.dev = some pre) ∧
    ∀ c ∈ post, c.ep = e

/-- Unforgeability (H2): a verified certificate of card `c` by device `s` means
`s` introduced `c` in `c.ep`, or `s` is hostile. -/
def Unforgeable (sig : M → Card M E → Prop) (intro : M → Card M E → Prop) (bad : Set M) : Prop :=
  ∀ s c, sig s c → intro s c ∨ s ∈ bad

theorem chainOk_tail {sig : M → Card M E → Prop} {a : Card M E} {l : List (Card M E)}
    (h : ChainOk sig (a :: l)) (hl : l ≠ []) : ChainOk sig l := by
  cases l with
  | nil => exact absurd rfl hl
  | cons b l => exact h.2.2

/-- Every card of a sound chain after the first is certified by the device
of the card before it. -/
theorem chainOk_link {sig : M → Card M E → Prop} :
    ∀ (l : List (Card M E)), ChainOk sig l → ∀ (p q : List (Card M E)) (a b : Card M E),
      l = p ++ a :: b :: q → b.by_ = a.dev ∧ sig a.dev b
  | [], h, _, _, _, _, _ => h.elim
  | [_], _, p, q, a, b, he => by
    cases p with
    | nil => simp at he
    | cons x p => simp at he
  | x :: y :: l, h, p, q, a, b, he => by
    cases p with
    | nil =>
      simp only [List.nil_append, List.cons.injEq] at he
      obtain ⟨rfl, rfl, rfl⟩ := he
      exact ⟨h.1, h.2.1⟩
    | cons z p =>
      simp only [List.cons_append, List.cons.injEq] at he
      exact chainOk_link (y :: l) h.2.2 p q a b (he.2 ▸ rfl)

/-- **R6.** In a sound chain anchored in `e`, every card after the anchor's
recorded chain was certified in `e` by the device just before it, which (by
unforgeability) introduced it — or is hostile. -/
theorem anchored_intro {sig : M → Card M E → Prop} {intro : M → Card M E → Prop} {bad : Set M}
    (hu : Unforgeable sig intro bad) {rec : M → Option (List (Card M E))} {e : E}
    {ch : List (Card M E)} (hok : ChainOk sig ch) (han : Anchored rec e ch)
    {p q : List (Card M E)} {a b : Card M E} (he : ch = p ++ a :: b :: q)
    (hpost : ∃ pre post, ch = pre ++ post ∧ (∃ x, pre.getLast? = some x ∧ rec x.dev = some pre) ∧
      (∀ c ∈ post, c.ep = e) ∧ b ∈ post) :
    b.ep = e ∧ b.by_ = a.dev ∧ (intro a.dev b ∨ a.dev ∈ bad) := by
  obtain ⟨hby, hsig⟩ := chainOk_link ch hok p q a b he
  obtain ⟨_, post, _, _, hep, hb⟩ := hpost
  exact ⟨hep b hb, hby, hu _ _ hsig⟩

/-- **R6: a device is a member of `e` only as an anchor or introduced in `e`.**
The last card of a chain anchored in `e` is an anchor's (it ends the recorded
prefix) or was certified in `e`. So a removed device — not an anchor of the
new epoch (the rekey did not list it) and with its own card certified in an
earlier epoch — is not a member of the new epoch. -/
theorem removed_not_member {rec : M → Option (List (Card M E))} {e : E} {ch : List (Card M E)}
    {x : Card M E} (han : Anchored rec e ch) (hlast : ch.getLast? = some x)
    (hnot : rec x.dev = none) (hep : x.ep ≠ e) : False := by
  obtain ⟨pre, post, rfl, ⟨a, ha, hra⟩, hpost⟩ := han
  cases post using List.reverseRecOn with
  | nil =>
    simp only [List.append_nil] at hlast
    rw [hlast] at ha; cases ha; rw [hnot] at hra; cases hra
  | append_singleton post y _ =>
    rw [← List.append_assoc, List.getLast?_append_of_ne_nil _ (by simp)] at hlast
    simp only [List.getLast?_singleton, Option.some.injEq] at hlast
    subst hlast
    exact hep (hpost y (by simp))

/-- **R6: no puppets.** In a sound chain anchored in `e`, a card certified by
device `s` comes right after `s`'s own card; so if `s` is not an anchor of
`e` and its card was certified in an earlier epoch, no card it certified is
in the chain after the anchor prefix (it would have to follow `s`'s card,
which is neither the anchor's last nor certified in `e`). -/
theorem no_puppet {sig : M → Card M E → Prop} {rec : M → Option (List (Card M E))} {e : E}
    {ch : List (Card M E)} (hok : ChainOk sig ch)
    {pre post : List (Card M E)} (hch : ch = pre ++ post) (hpost : ∀ c ∈ post, c.ep = e)
    {p q : List (Card M E)} {a b : Card M E} (he : ch = p ++ a :: b :: q)
    (hb : pre.length ≤ p.length + 1)
    (hsa : a.ep ≠ e) (hprelast : pre.getLast? ≠ some a) : False := by
  -- `a` is right before `b`; `b` is after the prefix, so `a` is in `post` or is the prefix's last.
  have hpl : p.length + 1 < ch.length := by rw [he]; simp
  by_cases hin : pre.length ≤ p.length
  · -- `a` sits in `post`
    have : a ∈ post := by
      have h1 : ch[p.length]? = some a := by rw [he]; simp
      have h2 : ch[p.length]? = post[p.length - pre.length]? := by
        rw [hch, List.getElem?_append_right hin]
      rw [h2] at h1
      exact List.mem_of_getElem? h1
    exact hsa (hpost a this)
  · -- `a` is the prefix's last card
    have hlen' : pre.length = p.length + 1 := by omega
    apply hprelast
    have h1 : ch[p.length]? = some a := by rw [he]; simp
    rw [hch, List.getElem?_append_left (by omega)] at h1
    rw [List.getLast?_eq_getElem?, show pre.length - 1 = p.length by omega, h1]

end SyncModel.Branches
