import Mathlib.Data.List.Basic
import Mathlib.Logic.Function.Basic
import Mathlib.Tactic.Linarith

/-!
# Key epochs: the password bundle and the forward links (K1, K2 at epoch ≥ 1)

`Keys.lean` models a bundle as the one data key wrapped for one password,
which is epoch 0. With epochs (R1/R2, `core/src/member/keychain.rs`,
`src/member.rs` `open_with_password`, `follow`, `Session::change_password`):

- every epoch `e` has a key `DK e`; epochs form a tree (`parent`, the
  genesis epoch has none); a device's **path** (`keyring.json`) is the chain
  from the genesis epoch to its current epoch;
- the **bundle** (`keys.json`, and the library record's `keys` field) wraps,
  for one password, the ring of keys of the path up to its **base** epoch
  (the epoch where the password was last set: a rekey cannot re-wrap, nobody
  has the password at hand);
- a **forward link** `link.<id>` is `seal(DK (parent e), DK e)`, written by
  the issuer of `e` (or sealed by a follower from the keys it unwrapped);
- `unlock_plan` + `open_with_password`: find the base on the path (first
  position), open the bundle with the password, then open the links of the
  path after the base in order, each with the last key so far.

Sealing is symbolic: a link carries the key it is sealed under and its content
(`openLink` opens only with that key); a bundle opens only with its password.

Results:
- `unlock_ok` (**K1 at every epoch**): on a well-formed folder (`Good`: path a
  chain, links honest and present, bundle base on the path with the ring of
  the path up to it) the bundle's password gives exactly the keys of the whole
  path; `unlock_wrong`: any other password gives nothing; `unlock_sound`:
  whenever unlocking gives a ring (even with links missing elsewhere) it is
  the right one.
- `chain_unique`, `honest_wf`: a bundle written by any honest device on any
  branch (`Honest`) is well-formed on every path that contains its base: the
  chain to an epoch is unique.
- Transitions keep `Good`: `issue_good` (rekey by this device),
  `follow_child_good` (following a rekey of my epoch), `chpw_good`
  (`change_password`: base = current epoch, ring = whole path),
  `adopt_good` (`adopt_bundle` with an honest bundle whose base is on the path:
  what the replay rule lets through, `replay_kept_wf`), `follow_good`.
- `off_path_locked` (**counterexample to K1 in a window, old rule** `unlock`):
  after following another branch, a bundle whose base is on the abandoned
  branch opens with no password until `adopt_bundle` replaces it
  (`docs/VERIFY_FINDINGS.md` K1; `Ex.after_follow`).
- The fix (`unlockK` = `unlock_plan` with `start`: a base off the path starts
  at epoch 0, whose key every honest bundle's ring begins with, `OneRoot`):
  `unlockK_ok` (any honest bundle opens any chain path with its links
  present), `unlockK_wrong`, `unlockK_sound`, `follow_opens` (no window after
  a follow), `follow_crash_safe` (every (path, links) pair a cut follow can
  leave on disk opens), `Ex.after_follow_fixed`.
-/

set_option linter.unusedSectionVars false

namespace SyncModel.KeyEpochs

variable {Ep Kk P : Type} [DecidableEq Ep] [DecidableEq Kk] [DecidableEq P]

/-- A forward link: sealed under `under`, holding `key`. -/
structure Link (Kk : Type) where
  under : Kk
  key : Kk

/-- The password bundle: base epoch and the wrapped ring. -/
structure Bundle (Ep Kk P : Type) where
  pw : P
  base : Ep
  ring : List Kk

/-- `open_link`: only with the key it is sealed under. -/
def openLink (k : Kk) (l : Link Kk) : Option Kk := if l.under = k then some l.key else none

/-- The path up to and including the first occurrence of `b`, and the rest. -/
def split (b : Ep) : List Ep → Option (List Ep × List Ep)
  | [] => none
  | e :: es => if e = b then some ([e], es) else (split b es).map (fun q => (e :: q.1, q.2))

/-- Open the links of `es` in order, each with the last key so far. -/
def walk (links : Ep → Option (Link Kk)) : List Kk → List Ep → Option (List Kk)
  | ring, [] => some ring
  | ring, e :: es =>
    match links e with
    | none => none
    | some l =>
      match ring.getLast? with
      | none => none
      | some k =>
        match openLink k l with
        | none => none
        | some k' => walk links (ring ++ [k']) es

/-- `open_with_password` **without the K1 fix**: bundle, then `unlock_plan`'s
links; a base that is not on the path opens nothing. -/
def unlock (pw : P) (b : Bundle Ep Kk P) (path : List Ep) (links : Ep → Option (Link Kk)) :
    Option (List Kk) :=
  match split b.base path with
  | none => none
  | some (_, suf) => if pw = b.pw then walk links b.ring suf else none

/-- `open_with_password` **with the K1 fix** (`unlock_plan`'s `start`): a base
on the path as before; a base that is not on it (a password set on a branch
the device has left) keeps the ring's first key (epoch 0's, which every path
shares) and opens the links of the whole path. (A path of one epoch, a
keyring without later epochs, the code returns the ring as it is.) -/
def unlockK (pw : P) (b : Bundle Ep Kk P) (path : List Ep) (links : Ep → Option (Link Kk)) :
    Option (List Kk) :=
  if pw = b.pw then
    match split b.base path with
    | some (_, suf) => walk links b.ring suf
    | none =>
      match path with
      | [] => none
      | _ :: suf => walk links (b.ring.take 1) suf
  else none

/-! ## Chains of epochs -/

variable (parent : Ep → Option Ep) (DK : Ep → Kk)

/-- A path: from the genesis epoch, each next epoch a child of the last. -/
inductive Chain : List Ep → Prop
  | root {g : Ep} : parent g = none → Chain [g]
  | snoc {l : List Ep} {e : Ep} (h : l ≠ []) : Chain l → parent e = some (l.getLast h) →
      Chain (l ++ [e])

/-- Every link is the one the issuer writes: `seal(DK (parent e), DK e)`. -/
def LinksOk (links : Ep → Option (Link Kk)) : Prop :=
  ∀ e l, links e = some l → ∃ p, parent e = some p ∧ l = ⟨DK p, DK e⟩

/-- The keyring has a link for every epoch of the path after the first. -/
def Present (links : Ep → Option (Link Kk)) (path : List Ep) : Prop :=
  ∀ e ∈ path.tail, ∃ l, links e = some l

/-- The bundle fits the path: its base is on it and it wraps the ring up to it. -/
def WF (b : Bundle Ep Kk P) (path : List Ep) : Prop :=
  ∃ pre suf, split b.base path = some (pre, suf) ∧ b.ring = pre.map DK

/-- A well-formed library folder at some epoch. -/
structure Good (path : List Ep) (links : Ep → Option (Link Kk)) (b : Bundle Ep Kk P) : Prop where
  chain : Chain parent path
  lok : LinksOk parent DK links
  present : Present links path
  wf : WF DK b path

/-- A bundle some honest device wrote: the ring of its own path up to the base. -/
def Honest (b : Bundle Ep Kk P) : Prop :=
  ∃ path pre suf, Chain parent path ∧ split b.base path = some (pre, suf) ∧ b.ring = pre.map DK

/-- One genesis epoch (`EpochId::genesis`): the only epoch without a parent. -/
def OneRoot : Prop := ∀ g g', parent g = none → parent g' = none → g = g'

variable {parent DK}

/-! ## `split` -/

theorem split_eq {b : Ep} : ∀ {l pre suf}, split b l = some (pre, suf) →
    l = pre ++ suf ∧ pre ≠ [] ∧ pre.getLast? = some b
  | [], _, _, h => by simp [split] at h
  | e :: es, pre, suf, h => by
    unfold split at h
    split at h
    · simp only [Option.some.injEq, Prod.mk.injEq] at h
      obtain ⟨rfl, rfl⟩ := h
      simp_all
    · cases hs : split b es with
      | none => rw [hs] at h; simp at h
      | some q =>
        rw [hs] at h
        simp only [Option.map_some, Option.some.injEq, Prod.mk.injEq] at h
        obtain ⟨rfl, rfl⟩ := h
        obtain ⟨h1, h2, h3⟩ := split_eq hs
        refine ⟨by simp [h1], by simp, ?_⟩
        rw [List.getLast?_cons, h3]
        simp

theorem split_isSome {b : Ep} : ∀ {l : List Ep}, b ∈ l → ∃ pre suf, split b l = some (pre, suf)
  | [], h => by simp at h
  | e :: es, h => by
    unfold split
    by_cases he : e = b
    · simp [he]
    · rcases List.mem_cons.1 h with h | h
      · exact absurd h.symm he
      · obtain ⟨pre, suf, hs⟩ := split_isSome h
        exact ⟨e :: pre, suf, by simp [he, hs]⟩

theorem split_none {b : Ep} : ∀ {l : List Ep}, b ∉ l → split b l = none
  | [], _ => rfl
  | e :: es, h => by
    unfold split
    have he : e ≠ b := fun he => h (he ▸ List.mem_cons_self ..)
    simp [he, split_none (fun hb => h (List.mem_cons_of_mem _ hb))]

theorem split_cons (b e : Ep) (es : List Ep) :
    split b (e :: es) = if e = b then some ([e], es) else (split b es).map (fun q => (e :: q.1, q.2)) :=
  rfl

theorem split_append {b : Ep} : ∀ {l : List Ep} (m : List Ep) {pre suf},
    split b l = some (pre, suf) → split b (l ++ m) = some (pre, suf ++ m)
  | [], _, _, _, h => by simp [split] at h
  | e :: es, m, pre, suf, h => by
    rw [split_cons] at h
    rw [List.cons_append, split_cons]
    by_cases he : e = b
    · simp only [he, ite_true, Option.some.injEq, Prod.mk.injEq] at h ⊢
      obtain ⟨rfl, rfl⟩ := h
      simp
    · simp only [he, ite_false] at h ⊢
      cases hs : split b es with
      | none => rw [hs] at h; simp at h
      | some q =>
        rw [hs] at h
        simp only [Option.map_some, Option.some.injEq, Prod.mk.injEq] at h
        obtain ⟨rfl, rfl⟩ := h
        rw [split_append m hs]
        simp

/-- Before the first `b`, `split` only collects. -/
theorem split_skip {b : Ep} (m : List Ep) : ∀ {l : List Ep}, b ∉ l →
    split b (l ++ m) = (split b m).map (fun q => (l ++ q.1, q.2))
  | [], _ => by simp
  | e :: es, h => by
    have he : e ≠ b := fun he => h (he ▸ List.mem_cons_self ..)
    rw [List.cons_append, split_cons, if_neg he,
      split_skip m (fun hb => h (List.mem_cons_of_mem _ hb)), Option.map_map]
    rfl

/-! ## Chains -/

theorem Chain.ne_nil {l : List Ep} (h : Chain parent l) : l ≠ [] := by
  cases h <;> simp

/-- Consecutive epochs of a chain: the next is a child of the previous. -/
theorem Chain.step {l : List Ep} (h : Chain parent l) :
    ∀ i (hi : i + 1 < l.length), parent l[i + 1] = some l[i] := by
  induction h with
  | root hg => intro i hi; simp at hi
  | @snoc l e hne hc hp ih =>
    intro i hi
    simp only [List.length_append, List.length_singleton] at hi
    rcases Nat.lt_or_ge (i + 1) l.length with hlt | hge
    · rw [List.getElem_append_left hlt, List.getElem_append_left (by omega)]
      exact ih i hlt
    · have hi' : i + 1 = l.length := by omega
      have e1 : (l ++ [e])[i + 1] = e := by
        rw [List.getElem_append_right (by omega)]; simp [hi']
      have e2 : (l ++ [e])[i] = l.getLast hne := by
        rw [List.getElem_append_left (by omega), List.getLast_eq_getElem]
        congr 1; omega
      rw [e1, e2]; exact hp

theorem Chain.head_root {l : List Ep} (h : Chain parent l) (hl : l ≠ []) :
    parent (l.head hl) = none := by
  induction h with
  | root hg => simpa using hg
  | @snoc l e hne hc hp ih =>
    rw [List.head_append_of_ne_nil hne]
    exact ih hne

/-- **The chain to an epoch is unique.** -/
theorem chain_unique {l m : List Ep} (hl : Chain parent l) (hm : Chain parent m)
    (hne : l ≠ []) (hne' : m ≠ []) (h : l.getLast hne = m.getLast hne') : l = m := by
  induction hl generalizing m with
  | @root g hg =>
    cases hm with
    | root _ => simpa using h
    | @snoc m' e hne'' _ hp =>
      simp only [List.getLast_singleton, List.getLast_append_singleton] at h
      subst h; rw [hg] at hp; simp at hp
  | @snoc l e hne0 hc hp ih =>
    cases hm with
    | @root g hg =>
      simp only [List.getLast_singleton, List.getLast_append_singleton] at h
      subst h; rw [hg] at hp; simp at hp
    | @snoc m' e' hne'' hc' hp' =>
      simp only [List.getLast_append_singleton] at h
      subst h
      rw [hp] at hp'
      simp only [Option.some.injEq] at hp'
      rw [ih hc' hne0 hne'' hp']

/-- The part of a chain up to an epoch is a chain. -/
theorem Chain.prefix {l : List Ep} (hl : Chain parent l) {b : Ep} {pre suf : List Ep}
    (hs : split b l = some (pre, suf)) : Chain parent pre := by
  induction hl generalizing pre suf with
  | @root g hg =>
    rw [split_cons] at hs
    by_cases hgb : g = b
    · simp only [hgb, ite_true, Option.some.injEq, Prod.mk.injEq] at hs
      obtain ⟨rfl, rfl⟩ := hs
      exact Chain.root (hgb ▸ hg)
    · simp [hgb, split] at hs
  | @snoc l e hne hc hp ih =>
    by_cases hb : b ∈ l
    · obtain ⟨pre', suf', hs'⟩ := split_isSome hb
      rw [split_append [e] hs'] at hs
      simp only [Option.some.injEq, Prod.mk.injEq] at hs
      obtain ⟨rfl, rfl⟩ := hs
      exact ih hs'
    · -- the first `b` is `e`, at the end
      rw [split_skip [e] hb, split_cons] at hs
      by_cases heb : e = b
      · simp only [heb, ite_true, Option.map_some, Option.some.injEq, Prod.mk.injEq] at hs
        obtain ⟨rfl, rfl⟩ := hs
        exact Chain.snoc hne hc (heb ▸ hp)
      · simp [heb, split] at hs

/-- **An honest bundle fits every path through its base.** -/
theorem honest_wf {b : Bundle Ep Kk P} (hb : Honest parent DK b) {path : List Ep}
    (hp : Chain parent path) (hbase : b.base ∈ path) : WF DK b path := by
  obtain ⟨P0, pre, suf, hP, hs, hr⟩ := hb
  obtain ⟨pre', suf', hs'⟩ := split_isSome hbase
  refine ⟨pre', suf', hs', ?_⟩
  obtain ⟨_, hn, hl⟩ := split_eq hs
  obtain ⟨_, hn', hl'⟩ := split_eq hs'
  have : pre = pre' := chain_unique (hP.prefix hs) (hp.prefix hs') hn hn' (by
    rw [List.getLast?_eq_some_getLast hn] at hl
    rw [List.getLast?_eq_some_getLast hn'] at hl'
    simp only [Option.some.injEq] at hl hl'
    rw [hl, hl'])
  rw [hr, this]

/-! ## Unlocking -/

theorem walk_sound {links : Ep → Option (Link Kk)} (hok : LinksOk parent DK links) :
    ∀ (suf pre : List Ep) {r : List Kk}, pre ≠ [] → Chain parent (pre ++ suf) →
      walk links (pre.map DK) suf = some r → r = (pre ++ suf).map DK
  | [], pre, r, _, _, h => by simpa [walk] using h.symm
  | e :: es, pre, r, hne, hc, h => by
    have hpe : parent e = some (pre.getLast hne) := by
      have := hc.step (pre.length - 1) (by simp; have := List.length_pos_of_ne_nil hne; omega)
      have hl : pre.length - 1 + 1 = pre.length := by have := List.length_pos_of_ne_nil hne; omega
      simp only [hl, List.getElem_append_right (Nat.le_refl _), Nat.sub_self,
        List.getElem_cons_zero] at this
      rw [this, List.getElem_append_left (by omega), List.getLast_eq_getElem]
    unfold walk at h
    cases hle : links e with
    | none => rw [hle] at h; simp at h
    | some l =>
      rw [hle] at h
      obtain ⟨p, hp, rfl⟩ := hok e l hle
      rw [hpe] at hp
      simp only [Option.some.injEq] at hp
      subst hp
      simp only [List.getLast?_map, List.getLast?_eq_some_getLast hne, Option.map_some, openLink,
        ite_true] at h
      have hc' : Chain parent ((pre ++ [e]) ++ es) := by simpa using hc
      have := walk_sound hok es (pre ++ [e]) (by simp) hc' (by simpa using h)
      simpa using this

theorem walk_complete {links : Ep → Option (Link Kk)} (hok : LinksOk parent DK links) :
    ∀ (suf pre : List Ep), pre ≠ [] → Chain parent (pre ++ suf) →
      (∀ e ∈ suf, ∃ l, links e = some l) → ∃ r, walk links (pre.map DK) suf = some r
  | [], pre, _, _, _ => ⟨_, rfl⟩
  | e :: es, pre, hne, hc, hpr => by
    have hpe : parent e = some (pre.getLast hne) := by
      have := hc.step (pre.length - 1) (by simp; have := List.length_pos_of_ne_nil hne; omega)
      have hl : pre.length - 1 + 1 = pre.length := by have := List.length_pos_of_ne_nil hne; omega
      simp only [hl, List.getElem_append_right (Nat.le_refl _), Nat.sub_self,
        List.getElem_cons_zero] at this
      rw [this, List.getElem_append_left (by omega), List.getLast_eq_getElem]
    obtain ⟨l, hle⟩ := hpr e (List.mem_cons_self ..)
    obtain ⟨p, hp, rfl⟩ := hok e l hle
    rw [hpe] at hp
    simp only [Option.some.injEq] at hp
    subst hp
    unfold walk
    rw [hle]
    simp only [List.getLast?_map, List.getLast?_eq_some_getLast hne, Option.map_some, openLink, ite_true]
    have hc' : Chain parent ((pre ++ [e]) ++ es) := by simpa using hc
    obtain ⟨r, hr⟩ := walk_complete hok es (pre ++ [e]) (by simp) hc'
      (fun x hx => hpr x (List.mem_cons_of_mem _ hx))
    exact ⟨r, by simpa using hr⟩

/-- **K1 at every epoch.** The bundle's password opens exactly the keys of the
whole path. -/
theorem unlock_ok {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P}
    (h : Good parent DK path links b) : unlock b.pw b path links = some (path.map DK) := by
  obtain ⟨pre, suf, hs, hr⟩ := h.wf
  obtain ⟨hl, hne, _⟩ := split_eq hs
  have hc : Chain parent (pre ++ suf) := hl ▸ h.chain
  have hpr : ∀ e ∈ suf, ∃ l, links e = some l := by
    intro e he
    apply h.present e
    rw [hl]
    obtain ⟨p0, ps, rfl⟩ := List.exists_cons_of_ne_nil hne
    simp [he]
  obtain ⟨r, hw⟩ := walk_complete h.lok suf pre hne hc hpr
  unfold unlock
  rw [hs]
  simp only [ite_true, hr]
  rw [hw, walk_sound h.lok suf pre hne hc hw, ← hl]

/-- Any other password opens nothing. -/
theorem unlock_wrong {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P} {pw : P}
    (hpw : pw ≠ b.pw) : unlock pw b path links = none := by
  unfold unlock
  split <;> simp [hpw]

/-- Whatever unlocking gives is right (links only need to be honest). -/
theorem unlock_sound {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P} {pw : P}
    (hc : Chain parent path) (hok : LinksOk parent DK links) (hwf : WF DK b path) {r : List Kk}
    (h : unlock pw b path links = some r) : r = path.map DK := by
  obtain ⟨pre, suf, hs, hr⟩ := hwf
  obtain ⟨hl, hne, _⟩ := split_eq hs
  unfold unlock at h
  rw [hs] at h
  simp only at h
  split at h
  · rw [hr] at h
    rw [walk_sound hok suf pre hne (hl ▸ hc) h, ← hl]
  · simp at h

/-- **K1 fails in a window.** A bundle whose base is not on the path (set on a
branch this device has left) opens with no password. -/
theorem off_path_locked {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P}
    (hoff : b.base ∉ path) (pw : P) : unlock pw b path links = none := by
  unfold unlock
  rw [split_none hoff]

/-! ## The fixed rule (`unlockK`) -/

/-- With the base on the path, the fixed rule is the old one. -/
theorem unlockK_on {pw : P} {b : Bundle Ep Kk P} {path : List Ep} {links : Ep → Option (Link Kk)}
    {pre suf : List Ep} (hs : split b.base path = some (pre, suf)) :
    unlockK pw b path links = unlock pw b path links := by
  unfold unlockK unlock
  rw [hs]

/-- An honest bundle's ring starts with the genesis epoch's key. -/
theorem honest_take_one (hroot : OneRoot parent) {b : Bundle Ep Kk P} (hb : Honest parent DK b)
    {g : Ep} (hg : parent g = none) : b.ring.take 1 = [DK g] := by
  obtain ⟨P0, pre, suf, hP, hs, hr⟩ := hb
  obtain ⟨_, hne, _⟩ := split_eq hs
  have hpc := hP.prefix hs
  obtain ⟨h, t, rfl⟩ := List.exists_cons_of_ne_nil hne
  have := hpc.head_root hne
  simp only [List.head_cons] at this
  rw [hr, hroot h g this hg]
  simp

/-- The off-path case: from epoch 0 through every link of the path. -/
theorem walk_from_root {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P}
    (hroot : OneRoot parent) (hc : Chain parent path) (hok : LinksOk parent DK links)
    (hb : Honest parent DK b) {r : List Kk}
    (hw : walk links (b.ring.take 1) path.tail = some r) : r = path.map DK := by
  obtain ⟨g, suf, rfl⟩ := List.exists_cons_of_ne_nil hc.ne_nil
  have hg : parent g = none := by simpa using hc.head_root (by simp)
  rw [honest_take_one hroot hb hg] at hw
  have := walk_sound hok suf [g] (by simp) (by simpa using hc) (by simpa using hw)
  simpa using this

/-- Off the path, the fixed rule is the walk from epoch 0. -/
theorem unlockK_off {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P}
    (hne : path ≠ []) (hoff : split b.base path = none) :
    unlockK b.pw b path links = walk links (b.ring.take 1) path.tail := by
  obtain ⟨g, suf, rfl⟩ := List.exists_cons_of_ne_nil hne
  unfold unlockK
  rw [hoff]
  simp

/-- **K1 at every epoch, also after a branch move (fixed rule).** On a path
with every link present, any honest bundle's password opens exactly the keys
of the path, whether its base is on the path or on a branch left behind. -/
theorem unlockK_ok {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P}
    (hroot : OneRoot parent) (hc : Chain parent path) (hok : LinksOk parent DK links)
    (hpr : Present links path) (hb : Honest parent DK b) :
    unlockK b.pw b path links = some (path.map DK) := by
  cases hs : split b.base path with
  | some q =>
    obtain ⟨pre, suf⟩ := q
    obtain ⟨hl, hne, hlast⟩ := split_eq hs
    have hmem : b.base ∈ path := by
      rw [hl]
      exact List.mem_append_left _ (List.mem_of_getLast? hlast)
    rw [unlockK_on hs]
    exact unlock_ok ⟨hc, hok, hpr, honest_wf hb hc hmem⟩
  | none =>
    rw [unlockK_off hc.ne_nil hs]
    obtain ⟨g, suf, rfl⟩ := List.exists_cons_of_ne_nil hc.ne_nil
    have hg : parent g = none := by simpa using hc.head_root (by simp)
    have hpr' : ∀ e ∈ suf, ∃ l, links e = some l := fun e he => hpr e (by simpa using he)
    obtain ⟨r, hw⟩ := walk_complete hok suf [g] (by simp) (by simpa using hc) hpr'
    have hw' : walk links (b.ring.take 1) (g :: suf).tail = some r := by
      rw [honest_take_one hroot hb hg]; simpa using hw
    rw [hw', walk_from_root hroot hc hok hb hw']

/-- Any other password opens nothing (fixed rule). -/
theorem unlockK_wrong {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P} {pw : P}
    (hpw : pw ≠ b.pw) : unlockK pw b path links = none := by
  unfold unlockK
  simp [hpw]

/-- Whatever the fixed rule gives for an honest bundle is right (links only
need to be honest; missing ones give nothing). -/
theorem unlockK_sound {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P} {pw : P}
    (hroot : OneRoot parent) (hc : Chain parent path) (hok : LinksOk parent DK links)
    (hb : Honest parent DK b) {r : List Kk} (h : unlockK pw b path links = some r) :
    r = path.map DK := by
  by_cases hpw : pw = b.pw
  · subst hpw
    cases hs : split b.base path with
    | some q =>
      obtain ⟨pre, suf⟩ := q
      obtain ⟨hl, hne, hlast⟩ := split_eq hs
      have hmem : b.base ∈ path := by
        rw [hl]
        exact List.mem_append_left _ (List.mem_of_getLast? hlast)
      rw [unlockK_on hs] at h
      exact unlock_sound hc hok (honest_wf hb hc hmem) h
    | none =>
      rw [unlockK_off hc.ne_nil hs] at h
      exact walk_from_root hroot hc hok hb h
  · rw [unlockK_wrong hpw] at h
    simp at h

/-! ## The transitions keep a folder well-formed -/

/-- `Rekey` issued by this device: a new child epoch and its link. -/
theorem issue_good {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P}
    (h : Good parent DK path links b) {e : Ep} (hp : parent e = some (path.getLast h.chain.ne_nil)) :
    Good parent DK (path ++ [e])
      (Function.update links e (some ⟨DK (path.getLast h.chain.ne_nil), DK e⟩)) b := by
  refine ⟨Chain.snoc h.chain.ne_nil h.chain hp, ?_, ?_, ?_⟩
  · intro x l hx
    by_cases hxe : x = e
    · subst hxe
      simp only [Function.update_self, Option.some.injEq] at hx
      exact ⟨_, hp, hx.symm⟩
    · rw [Function.update_of_ne hxe] at hx
      exact h.lok x l hx
  · intro x hx
    by_cases hxe : x = e
    · subst hxe; exact ⟨⟨DK (path.getLast h.chain.ne_nil), DK x⟩, by simp⟩
    · rw [Function.update_of_ne hxe]
      apply h.present x
      obtain ⟨p0, ps, hps⟩ := List.exists_cons_of_ne_nil h.chain.ne_nil
      rw [hps] at hx ⊢
      simp only [List.cons_append, List.tail_cons, List.mem_append, List.mem_singleton] at hx
      simpa using hx.resolve_right hxe
  · obtain ⟨pre, suf, hs, hr⟩ := h.wf
    exact ⟨pre, suf ++ [e], split_append [e] hs, hr⟩

/-- `change_password`: the ring of the current epoch under the new password. -/
theorem chpw_good {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P}
    (h : Good parent DK path links b) (p : P) :
    Good parent DK path links ⟨p, path.getLast h.chain.ne_nil, path.map DK⟩ := by
  refine ⟨h.chain, h.lok, h.present, ?_⟩
  obtain ⟨pre, suf, hs⟩ := split_isSome (List.getLast_mem h.chain.ne_nil)
  refine ⟨pre, suf, hs, ?_⟩
  obtain ⟨hl, hne, hlast⟩ := split_eq hs
  have : pre = path := chain_unique (h.chain.prefix hs) h.chain hne h.chain.ne_nil (by
    rw [List.getLast?_eq_some_getLast hne] at hlast
    simpa using hlast)
  rw [this]

/-- `adopt_bundle` with a bundle some honest device wrote, whose base is on my
path (the replay rule passes only those: `replay_kept_wf`). -/
theorem adopt_good {path : List Ep} {links : Ep → Option (Link Kk)} {b b' : Bundle Ep Kk P}
    (h : Good parent DK path links b) (hb : Honest parent DK b') (hbase : b'.base ∈ path) :
    Good parent DK path links b' :=
  ⟨h.chain, h.lok, h.present, honest_wf hb h.chain hbase⟩

/-- The replay rule (`carry.rs`: a `keys` bundle whose base is not on the new
path is not replayed): what it keeps is well-formed on the new path. -/
theorem replay_kept_wf {path : List Ep} {b : Bundle Ep Kk P} (hb : Honest parent DK b)
    (hp : Chain parent path) (hkept : b.base ∈ path) : WF DK b path :=
  honest_wf hb hp hkept

/-- `follow`: a new path with its links (the follower seals the missing ones
from the keys it unwrapped, `seal(ring[i-1], ring[i])`), the bundle kept. It
stays well-formed iff its base is on the new path. -/
theorem follow_good {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P}
    (hc : Chain parent path) (hok : LinksOk parent DK links) (hpr : Present links path)
    (hb : Honest parent DK b) (hbase : b.base ∈ path) : Good parent DK path links b :=
  ⟨hc, hok, hpr, honest_wf hb hc hbase⟩

/-- `follow` **with the K1 fix** (`src/member.rs` `follow`, web
`memberFollow`): the new path with every link of it (the follower seals the
missing ones), the bundle kept. Its password opens the new path, whether the
base is on it or on the branch left behind: no window until `adopt_bundle`. -/
theorem follow_opens (hroot : OneRoot parent) {path : List Ep} {links : Ep → Option (Link Kk)}
    {b : Bundle Ep Kk P} (hc : Chain parent path) (hok : LinksOk parent DK links)
    (hpr : Present links path) (hb : Honest parent DK b) :
    unlockK b.pw b path links = some (path.map DK) :=
  unlockK_ok hroot hc hok hpr hb

/-- **The follow's durable switch, cut anywhere.** The folder holds the old
path with its links, then (one write) the new path with the links grown and
the old path kept as `prev`, then (the store reset, the commit point) `prev`
goes; `KeyRing::settle` keeps the path that ends at the store's epoch. Every
(path, links) pair that can be on disk opens with the kept bundle's password,
and gives that path's keys. -/
theorem follow_crash_safe (hroot : OneRoot parent) {old new : List Ep}
    {links links' : Ep → Option (Link Kk)} {b : Bundle Ep Kk P}
    (hco : Chain parent old) (hcn : Chain parent new)
    (hgrow : ∀ e l, links e = some l → links' e = some l) (hok' : LinksOk parent DK links')
    (hpo : Present links old) (hpn : Present links' new) (hb : Honest parent DK b) :
    unlockK b.pw b old links = some (old.map DK) ∧
    unlockK b.pw b old links' = some (old.map DK) ∧
    unlockK b.pw b new links' = some (new.map DK) := by
  have hok : LinksOk parent DK links := fun e l h => hok' e l (hgrow e l h)
  have hpo' : Present links' old := fun e he => by
    obtain ⟨l, hl⟩ := hpo e he
    exact ⟨l, hgrow e l hl⟩
  exact ⟨unlockK_ok hroot hco hok hpo hb, unlockK_ok hroot hco hok' hpo' hb,
    unlockK_ok hroot hcn hok' hpn hb⟩

/-- Following a rekey of my current epoch keeps the folder well-formed. -/
theorem follow_child_good {path : List Ep} {links : Ep → Option (Link Kk)} {b : Bundle Ep Kk P}
    (h : Good parent DK path links b) {e : Ep} (hp : parent e = some (path.getLast h.chain.ne_nil)) :
    Good parent DK (path ++ [e])
      (Function.update links e (some ⟨DK (path.getLast h.chain.ne_nil), DK e⟩)) b :=
  issue_good h hp

/-- An honest bundle is honest: the bundle `chpw` writes. -/
theorem chpw_honest {path : List Ep} (hc : Chain parent path) (p : P) :
    Honest parent DK (⟨p, path.getLast hc.ne_nil, path.map DK⟩ : Bundle Ep Kk P) := by
  obtain ⟨pre, suf, hs⟩ := split_isSome (List.getLast_mem hc.ne_nil)
  refine ⟨path, pre, suf, hc, hs, ?_⟩
  obtain ⟨_, hne, hlast⟩ := split_eq hs
  have : pre = path := chain_unique (hc.prefix hs) hc hne hc.ne_nil (by
    rw [List.getLast?_eq_some_getLast hne] at hlast
    simpa using hlast)
  rw [this]

/-! ## The window, concretely -/

namespace Ex

/-- Epochs: genesis `0`, two concurrent rekeys `1` and `2` of it. -/
def par : Fin 3 → Option (Fin 3)
  | 0 => none
  | _ => some 0

def dk : Fin 3 → Fin 3 := id

/-- Device B set its password while on branch `[0, 2]`. -/
def bB : Bundle (Fin 3) (Fin 3) Bool := ⟨true, 2, [0, 2]⟩

theorem bB_honest : Honest par dk bB :=
  ⟨[0, 2], [0, 2], [], Chain.snoc (l := [0]) (by simp) (Chain.root rfl) rfl, by decide, rfl⟩

/-- On branch `[0, 2]` the folder opens with B's password. -/
theorem before_follow :
    unlock true bB [0, 2] (fun e => if e = 2 then some ⟨0, 2⟩ else none) = some [0, 2] := by
  decide

/-- **Under the old rule** (`unlock`): B follows the branch `[0, 1]` that
outranked it; until `adopt_bundle`, the folder opens with neither B's password
nor any other (the K1 finding). -/
theorem after_follow (pw : Bool) :
    unlock pw bB [0, 1]
      (fun e => if e = 2 then some ⟨0, 2⟩ else if e = 1 then some ⟨0, 1⟩ else none) = none :=
  off_path_locked (by decide) pw

/-- **Under the fixed rule** (`unlockK`): the same folder opens with B's
password and gives the keys of `[0, 1]`; any other password opens nothing. -/
theorem after_follow_fixed :
    unlockK true bB [0, 1]
      (fun e => if e = 2 then some ⟨0, 2⟩ else if e = 1 then some ⟨0, 1⟩ else none) = some [0, 1] ∧
    unlockK false bB [0, 1]
      (fun e => if e = 2 then some ⟨0, 2⟩ else if e = 1 then some ⟨0, 1⟩ else none) = none := by
  decide

/-- The example's epoch tree has one root. -/
theorem one_root : OneRoot par := by
  unfold OneRoot; decide

end Ex

end SyncModel.KeyEpochs
