import Mathlib.Tactic

/-!
# Files: an archive gets the original (F3)

The requester side of `sync/src/machine.rs` for one original an archive
lacks (a back-fill want: `rescan` / `BlobOffer`), while the peers stay as
they are (who is connected, paths, roles, who holds an intact copy):

- `ready p`: connected, hello done;
- `askable p`: `ask_ok` for a back-fill want (direct path, or the peer
  offered it and is a cache);
- `serves p`: `p` holds an intact copy and its `serve_ok` lets it go out on
  this path (else it answers `BlobNone "tunnel"`, or `"missing"`);
- `canVerify`: the archive's record names the file key and its folder is
  open (else the check says `Unknown`).

The want: `queued` → `dispatch` to an untried askable peer (`flight`) →
`reply`: stored and checked (`done true` verified, `done false` stored
unverified), or `BlobNone` / a copy that did not open (`Bad`): the peer is
`tried`, back to `queued`. No askable untried peer: `noHolder` parks it
(`tried` cleared; `tunnel` if a peer was skipped or refused by policy);
`unpark` (timer, hello, a direct path) queues it again.

- `f3_progress`: while some ready askable peer `h` that serves it is
  untried, every step but a damaged arrival from `h` ends the want or lowers
  a measure (twice the untried askable peers, plus one while queued), and
  some step is enabled. Under fairness (not every arrival from `h` damaged),
  the want ends within `2 |P| + 1` steps from any such state.
- `f3_verified`: it ends verified exactly when the archive can check it.
- `f3_parked`: if it is parked, every ready peer was tried or is not
  askable; with `tunnel` unless no peer was skipped or refused by policy.
  These are the cases the user sees: `Status.parked` ("받을 파일 n개
  (그중 m개는 지금 연결된 기기에 없음)"), and for a back-fill from a cache
  that stays `local_only` there ("이 기기에만 있음") until an archive
  acknowledges it; unverified copies are acknowledged only as unverified.
-/

namespace SyncModel.Blobs.Progress

variable {P : Type} [Fintype P] [DecidableEq P]

inductive At (P : Type) where
  | queued
  | flight (p : P)
  | parked (tunnel : Bool)
  | done (verified : Bool)
  deriving DecidableEq

structure Env (P : Type) where
  ready : P → Bool
  askable : P → Bool
  serves : P → Bool
  /-- Holds a copy (answers other than "missing"). -/
  holds : P → Bool
  canVerify : Bool

structure RSt (P : Type) where
  at_ : At P
  tried : Finset P
  /-- A policy refusal was seen (`w.tunnel`). -/
  tun : Bool

/-- The peers still to ask. -/
def untried (E : Env P) (s : RSt P) : Finset P :=
  Finset.univ.filter (fun p => E.ready p && E.askable p && p ∉ s.tried)

inductive RStep (E : Env P) : RSt P → RSt P → Prop
  | dispatch {s : RSt P} {p : P} : s.at_ = .queued → p ∈ untried E s →
      RStep E s { s with at_ := .flight p }
  | noHolder {s : RSt P} : s.at_ = .queued → untried E s = ∅ →
      RStep E s ⟨.parked (s.tun || decide (∃ p, E.ready p = true ∧ E.askable p = false)), ∅, false⟩
  /-- Stored: the check says Good, or Unknown. -/
  | stored {s : RSt P} {p : P} : s.at_ = .flight p → E.serves p = true →
      RStep E s { s with at_ := .done E.canVerify }
  /-- Stored but it did not open (damaged on the way to disk). -/
  | damaged {s : RSt P} {p : P} : s.at_ = .flight p → E.serves p = true →
      RStep E s { s with at_ := .queued, tried := insert p s.tried }
  /-- `BlobNone`: missing, or tunnel (a holder whose rule forbids it). -/
  | none_ {s : RSt P} {p : P} : s.at_ = .flight p → E.serves p = false →
      RStep E s { s with at_ := .queued, tried := insert p s.tried, tun := s.tun || E.holds p }
  | unpark {s : RSt P} {t : Bool} : s.at_ = .parked t → RStep E s { s with at_ := .queued, tun := t }

def μ (E : Env P) (s : RSt P) : Nat :=
  2 * (untried E s).card + (if s.at_ = .queued then 1 else 0)

/-- `h` can deliver: ready, askable, serves, not tried yet, and the want is
active (queued, or in flight to an untried peer). -/
def Open (E : Env P) (h : P) (s : RSt P) : Prop :=
  h ∈ untried E s ∧ (s.at_ = .queued ∨ ∃ p, s.at_ = .flight p ∧ p ∈ untried E s)

def Damaged (E : Env P) (h : P) (s s' : RSt P) : Prop := s.at_ = .flight h ∧ s'.tried = insert h s.tried ∧ s'.at_ = .queued

theorem untried_insert (E : Env P) (s : RSt P) (p : P) (hp : p ∈ untried E s) (t : Bool) (a : At P) :
    (untried E ⟨a, insert p s.tried, t⟩).card < (untried E s).card := by
  apply Finset.card_lt_card
  refine ⟨fun x hx => ?_, fun hsub => ?_⟩
  · simp only [untried, Finset.mem_filter, Finset.mem_univ, true_and, Bool.and_eq_true,
      decide_eq_true_eq, Finset.mem_insert, not_or] at hx ⊢
    exact ⟨hx.1, hx.2.2⟩
  · have := hsub hp
    simp [untried] at this

theorem f3_progress (E : Env P) {h : P} (hh : E.serves h = true) {s s' : RSt P}
    (ho : Open E h s) (hs : RStep E s s') (hnd : ¬ Damaged E h s s') :
    (∃ v, s'.at_ = .done v) ∨ (Open E h s' ∧ μ E s' < μ E s) := by
  obtain ⟨hu, hact⟩ := ho
  cases hs with
  | dispatch hq hp =>
    right
    refine ⟨⟨hu, Or.inr ⟨_, rfl, hp⟩⟩, ?_⟩
    simp [μ, untried, hq]
  | noHolder hq he => rw [he] at hu; simp at hu
  | stored hf _ => left; exact ⟨_, rfl⟩
  | @damaged p hf hp =>
    rcases hact with hq | ⟨q, hq, hqu⟩
    · rw [hf] at hq; cases hq
    · rw [hf] at hq; cases hq
      have hph : p ≠ h := by rintro rfl; exact hnd ⟨hf, rfl, rfl⟩
      right
      refine ⟨⟨?_, Or.inl rfl⟩, ?_⟩
      · simp only [untried, Finset.mem_filter, Finset.mem_univ, true_and, Finset.mem_insert, not_or] at hu ⊢
        simp_all <;> exact fun e => hph e.symm
      · have := untried_insert E s p hqu s.tun .queued
        simp only [μ, hf]; simp; omega
  | @none_ p hf hp =>
    rcases hact with hq | ⟨q, hq, hqu⟩
    · rw [hf] at hq; cases hq
    · rw [hf] at hq; cases hq
      have hph : p ≠ h := by rintro rfl; rw [hh] at hp; cases hp
      right
      refine ⟨⟨?_, Or.inl rfl⟩, ?_⟩
      · simp only [untried, Finset.mem_filter, Finset.mem_univ, true_and, Finset.mem_insert, not_or] at hu ⊢
        simp_all <;> exact fun e => hph e.symm
      · have := untried_insert E s p hqu (s.tun || E.holds p) .queued
        simp only [μ, hf]; simp; omega
  | unpark hp =>
    rcases hact with hq | ⟨q, hq, _⟩ <;> rw [hp] at hq <;> cases hq

/-- Something can always happen while `h` is open. -/
theorem f3_enabled (E : Env P) {h : P} {s : RSt P} (ho : Open E h s) : ∃ s', RStep E s s' := by
  obtain ⟨hu, hq | ⟨p, hp, _⟩⟩ := ho
  · exact ⟨_, RStep.dispatch hq hu⟩
  · cases hsv : E.serves p
    · exact ⟨_, RStep.none_ hp hsv⟩
    · exact ⟨_, RStep.stored hp hsv⟩

/-- A run of steps none of which is a damaged arrival from `h`. -/
inductive Run (E : Env P) (h : P) : RSt P → List (RSt P) → Prop
  | nil (s : RSt P) : Run E h s []
  | cons {s t : RSt P} {rest : List (RSt P)} : RStep E s t → ¬ Damaged E h s t → Run E h t rest →
      Run E h s (t :: rest)

/-- Fair runs: from an open state, any such run of more than `μ` steps
passes a state where the want ended. -/
theorem f3_bounded (E : Env P) {h : P} (hh : E.serves h = true) :
    ∀ (n : Nat) (s : RSt P), Open E h s → μ E s < n →
      ∀ (run : List (RSt P)), run.length = n → Run E h s run →
        ∃ t ∈ s :: run, ∃ v, t.at_ = .done v := by
  intro n
  induction n with
  | zero => intro s _ hμ; omega
  | succ n ih =>
    intro s ho hμ run hlen hc
    cases hc with
    | nil => simp at hlen
    | @cons _ s1 rest hst hnd hc =>
      rcases f3_progress E hh ho hst hnd with ⟨v, hv⟩ | ⟨ho1, hlt⟩
      · exact ⟨s1, by simp, v, hv⟩
      · obtain ⟨t, ht, v, hv⟩ := ih s1 ho1 (by omega) rest (by simpa using hlen) hc
        exact ⟨t, List.mem_cons_of_mem _ ht, v, hv⟩

/-- **F3, verification.** A want ends verified exactly when the archive can
check the copy; otherwise it is stored unverified (`Unknown`). -/
theorem f3_verified (E : Env P) {s s' : RSt P} (hs : RStep E s s') {v : Bool}
    (hv : s'.at_ = .done v) : v = E.canVerify := by
  cases hs with
  | stored => simp at hv; exact hv.symm
  | dispatch => simp at hv
  | noHolder => simp at hv
  | damaged => simp at hv
  | none_ => simp at hv
  | unpark => simp at hv

/-- **F3, the exceptions.** A want is parked only when every ready peer was
tried (missing, refused by its tunnel rule, or its copy did not open) or may
not be asked; `tunnel` is set only when some ready peer may not be asked
(requester's rule) or a holder refused (`BlobNone "tunnel"`). -/
theorem f3_parked (E : Env P) {s s' : RSt P} (hs : RStep E s s') {t : Bool}
    (hp : s'.at_ = .parked t) (hq : s.at_ = .queued) :
    (∀ p, E.ready p = true → E.askable p = true → p ∈ s.tried) ∧
    (t = true → s.tun = true ∨ ∃ p, E.ready p = true ∧ E.askable p = false) := by
  cases hs with
  | noHolder _ he =>
    simp only [At.parked.injEq] at hp; subst hp
    refine ⟨fun p hr ha => ?_, fun ht => ?_⟩
    · by_contra hn
      have : p ∈ untried E s := by simp [untried, hr, ha, hn]
      rw [he] at this; simp at this
    · simp only [Bool.or_eq_true, decide_eq_true_eq] at ht
      rcases ht with ht | ⟨p, h1, h2⟩
      · exact Or.inl ht
      · exact Or.inr ⟨p, h1, h2⟩
  | dispatch hq' _ => simp at hp
  | stored hf => rw [hf] at hq; cases hq
  | damaged hf => rw [hf] at hq; cases hq
  | none_ hf => rw [hf] at hq; cases hq
  | unpark hp' => rw [hp'] at hq; cases hq

end SyncModel.Blobs.Progress
