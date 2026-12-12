import Mathlib.Data.List.Basic
import Mathlib.Tactic.Tauto
import Mathlib.Data.Set.Basic

/-!
# Local durability (`store/src/disk.rs`, `store/src/lib.rs`)

- **D1** `recover_prefix`: `disk::parse` of a journal cut at any byte gives
  the first `k` units, where `k` is the number of units whose bytes (body
  line and commit line) are all before the cut; so every unit whose bytes
  were fsynced is among them (`recover_has_durable`), and cutting the file
  at `valid_end` leaves exactly the encoding of those `k` units
  (`truncate_exact`), so later appends continue a clean journal.
- **D5** `cut_inside_unit`: a cut inside the bytes of unit `j` (e.g. an
  applied remote delta, records, vector and horizon together) recovers
  exactly the units before `j`: the state before it, never part of it.
- **D2** `snapshot_journal`: snapshot at unit `s` + any contiguous journal
  that starts at or before unit `s + 1` (old or new journal, cut anywhere)
  replays to the state after `max s j` units of the full history; so every
  crash point of compaction (before the snapshot rename, between it and the
  journal swap, after the swap) recovers a prefix holding every fsynced unit.
- **D4** `resume_prefix` (under the precondition that no stale length
  record exists when a part file is created), `stale_len_breaks_resume`
  (the counterexample without it).
- **D3** `file_before_record` (with a sweep that only removes files after a
  flush), `sweep_unflushed_breaks_d3` (the counterexample for a sweep that
  reads the in-memory state, as `Inner::sweep` does; the code relies on the
  30-day grace period for this).

Assumptions (H4) as the shape of the model: a cut keeps a prefix of the
written bytes that contains the fsynced bytes; a rename is atomic and durable
once it returned. The serde encodings are a parameter (`Codec`) with the three
facts `Codec.Sound` the parser needs.
-/

namespace SyncModel.Durable

/-! ## D1, D5: the journal at byte level -/

/-- A byte: newline or anything else. JSON lines never contain a raw newline. -/
inductive B where
  | nl
  | ch (c : Nat)

/-- The two line encodings of a unit (`disk::encode`) and the two decoders
`parse` tries (`serde_json::from_slice::<Body>` / `<Commit>`). -/
structure Codec (Un : Type) where
  body : Nat → Un → List Nat
  cmt : Nat → List Nat
  decB : List Nat → Option (Nat × Un)
  decC : List Nat → Option Nat

/-- What `parse` needs of serde: a body line decodes to itself, a commit line
`{"c":seq}` is not a body and decodes to its seq. -/
structure Codec.Sound {Un : Type} (k : Codec Un) : Prop where
  body : ∀ s u, k.decB (k.body s u) = some (s, u)
  cmtB : ∀ s, k.decB (k.cmt s) = none
  cmtC : ∀ s, k.decC (k.cmt s) = some s

variable {Un : Type}

/-- The state of `disk::parse`. -/
structure PS (Un : Type) where
  units : List (Nat × Un)
  pend : Option (Nat × Un)
  buf : List Nat
  pos : Nat
  vend : Nat

/-- One complete line (`st.pos` is already past its newline). -/
def line (k : Codec Un) (st : PS Un) (l : List Nat) : PS Un :=
  match k.decB l with
  | some b => { st with pend := some b }
  | none =>
    match k.decC l with
    | some c =>
      match st.pend with
      | some (s, u) =>
        if s = c then { st with units := st.units ++ [(s, u)], pend := none, vend := st.pos }
        else { st with pend := none }
      | none => st
    | none => { st with pend := none }

/-- `parse` reads up to each newline; bytes after the last one are never looked at. -/
def feed (k : Codec Un) (st : PS Un) : B → PS Un
  | .nl => line k { st with pos := st.pos + 1, buf := [] } st.buf
  | .ch c => { st with buf := st.buf ++ [c], pos := st.pos + 1 }

def parse (k : Codec Un) (bs : List B) : PS Un := bs.foldl (feed k) ⟨[], none, [], 0, 0⟩

def encL (l : List Nat) : List B := l.map B.ch ++ [B.nl]

/-- `disk::encode`: body line, then commit line. -/
def encU (k : Codec Un) (su : Nat × Un) : List B := encL (k.body su.1 su.2) ++ encL (k.cmt su.1)

def encAll (k : Codec Un) : List (Nat × Un) → List B
  | [] => []
  | su :: rest => encU k su ++ encAll k rest

def NoNl (bs : List B) : Prop := ∀ b ∈ bs, b ≠ B.nl

theorem feed_chars (k : Codec Un) (l : List Nat) : ∀ st : PS Un,
    (l.map B.ch).foldl (feed k) st = { st with buf := st.buf ++ l, pos := st.pos + l.length } := by
  induction l with
  | nil => intro st; simp
  | cons c l ih =>
    intro st
    simp only [List.map_cons, List.foldl_cons, feed, ih, List.append_assoc, List.singleton_append,
      List.length_cons]
    congr 1; omega

theorem feed_nonl (k : Codec Un) (bs : List B) (h : NoNl bs) : ∀ st : PS Un,
    (bs.foldl (feed k) st).units = st.units ∧ (bs.foldl (feed k) st).vend = st.vend := by
  induction bs with
  | nil => intro st; simp
  | cons b bs ih =>
    intro st
    cases b with
    | nl => exact absurd rfl (h _ (List.mem_cons_self ..))
    | ch c =>
      rw [List.foldl_cons]
      exact ih (fun b hb => h b (List.mem_cons_of_mem _ hb)) _

theorem feed_encL (k : Codec Un) (l : List Nat) (st : PS Un) :
    (encL l).foldl (feed k) st = line k { st with pos := st.pos + l.length + 1, buf := [] } (st.buf ++ l) := by
  simp only [encL, List.foldl_append, feed_chars, List.foldl_cons, List.foldl_nil, feed]

theorem feed_body (k : Codec Un) (hk : k.Sound) (s : Nat) (u : Un) (st : PS Un) (hb : st.buf = []) :
    (encL (k.body s u)).foldl (feed k) st =
      { st with pend := some (s, u), pos := st.pos + (k.body s u).length + 1, buf := [] } := by
  rw [feed_encL, hb, List.nil_append]
  simp [line, hk.body]

/-- A whole unit: appended, and `valid_end` moves to its end. -/
theorem feed_unit (k : Codec Un) (hk : k.Sound) (su : Nat × Un) (st : PS Un) (hb : st.buf = []) :
    (encU k su).foldl (feed k) st =
      { st with
        units := st.units ++ [su], pend := none, buf := [],
        pos := st.pos + (encU k su).length, vend := st.pos + (encU k su).length } := by
  obtain ⟨s, u⟩ := su
  simp only [encU, List.foldl_append]
  rw [feed_body k hk s u st hb, feed_encL]
  simp only [List.nil_append, line, hk.cmtB, hk.cmtC, encL, List.length_append,
    List.length_map, List.length_singleton, ↓reduceIte]
  congr 1 <;> omega

/-- Bytes of a unit cut before its end change neither the units nor `valid_end`. -/
theorem feed_partial (k : Codec Un) (hk : k.Sound) (su : Nat × Un) (c : Nat)
    (hc : c < (encU k su).length) (st : PS Un) (hb : st.buf = []) :
    (((encU k su).take c).foldl (feed k) st).units = st.units ∧
      (((encU k su).take c).foldl (feed k) st).vend = st.vend := by
  obtain ⟨s, u⟩ := su
  simp only [encU, encL, List.length_append, List.length_map, List.length_singleton] at hc ⊢
  set bl := k.body s u
  set cl := k.cmt s
  have nm : ∀ l : List Nat, ∀ j, NoNl ((l.map B.ch).take j) := by
    intro l j b hb heq
    subst heq
    have := List.mem_of_mem_take hb
    simp at this
  by_cases h1 : c ≤ bl.length
  · rw [List.append_assoc, List.take_append_of_le_length (by simp; exact h1)]
    exact feed_nonl k _ (nm bl c) st
  · have e : (bl.map B.ch ++ [B.nl] ++ (cl.map B.ch ++ [B.nl])).take c =
        (bl.map B.ch ++ [B.nl]) ++ (cl.map B.ch).take (c - (bl.length + 1)) := by
      rw [List.take_append, List.take_of_length_le (by simp; omega)]
      congr 1
      simp only [List.length_append, List.length_map, List.length_singleton]
      rw [List.take_append_of_le_length (by simp; omega)]
    rw [e, List.foldl_append]
    have := feed_body k hk s u st hb
    simp only [encL] at this
    rw [this]
    exact feed_nonl k _ (nm cl _) _

theorem encAll_take_drop (k : Codec Un) (us : List (Nat × Un)) (i : Nat) :
    encAll k us = encAll k (us.take i) ++ encAll k (us.drop i) := by
  induction us generalizing i with
  | nil => simp [encAll]
  | cons su rest ih =>
    cases i with
    | zero => simp [encAll]
    | succ i => simp [encAll, ih i, List.append_assoc]

theorem encAll_len_mono (k : Codec Un) (us : List (Nat × Un)) {i j : Nat} (h : i ≤ j) :
    (encAll k (us.take i)).length ≤ (encAll k (us.take j)).length := by
  have := encAll_take_drop k (us.take j) i
  rw [List.take_take, Nat.min_eq_left h] at this
  rw [this, List.length_append]; omega

theorem cut_parse (k : Codec Un) (hk : k.Sound) (us : List (Nat × Un)) : ∀ (c : Nat) (st : PS Un),
    st.buf = [] → st.vend = st.pos →
    ∃ n, n ≤ us.length ∧
      (((encAll k us).take c).foldl (feed k) st).units = st.units ++ us.take n ∧
      (((encAll k us).take c).foldl (feed k) st).vend = st.pos + (encAll k (us.take n)).length ∧
      (encAll k (us.take n)).length ≤ c ∧
      (n = us.length ∨ c < (encAll k (us.take (n + 1))).length) := by
  induction us with
  | nil => intro c st _ hv; exact ⟨0, le_refl _, by simp [encAll], by simp [encAll, hv], by simp [encAll], Or.inl rfl⟩
  | cons su rest ih =>
    intro c st hb hv
    by_cases hc : c < (encU k su).length
    · obtain ⟨h1, h2⟩ := feed_partial k hk su c hc st hb
      refine ⟨0, Nat.zero_le _, ?_, ?_, by simp [encAll], Or.inr ?_⟩
      · simp only [encAll]; rw [List.take_append_of_le_length (by omega), h1]; simp
      · simp only [encAll]; rw [List.take_append_of_le_length (by omega), h2, hv]; simp [encAll]
      · simp [encAll]; omega
    · have e : (encAll k (su :: rest)).take c =
          encU k su ++ (encAll k rest).take (c - (encU k su).length) := by
        simp only [encAll]; rw [List.take_append, List.take_of_length_le (by omega)]
      rw [e, List.foldl_append, feed_unit k hk su st hb]
      obtain ⟨n, hn, h1, h2, h3, h4⟩ := ih (c - (encU k su).length) { st with
        units := st.units ++ [su], pend := none, buf := [],
        pos := st.pos + (encU k su).length, vend := st.pos + (encU k su).length } rfl rfl
      refine ⟨n + 1, by simp; omega, ?_, ?_, ?_, ?_⟩
      · rw [h1]; simp
      · rw [h2]; simp [encAll]; omega
      · simp [encAll]; omega
      · rcases h4 with h4 | h4
        · left; simp [h4]
        · right; simp [encAll] at h4 ⊢; omega

/-- **D1.** Cut anywhere: the parser recovers the first `n` units, `n` being
the number of units entirely before the cut; `valid_end` is the end of the
last of them. -/
theorem recover_prefix (k : Codec Un) (hk : k.Sound) (us : List (Nat × Un)) (c : Nat) :
    ∃ n, n ≤ us.length ∧ (parse k ((encAll k us).take c)).units = us.take n ∧
      (parse k ((encAll k us).take c)).vend = (encAll k (us.take n)).length ∧
      (encAll k (us.take n)).length ≤ c ∧
      (n = us.length ∨ c < (encAll k (us.take (n + 1))).length) := by
  obtain ⟨n, h0, h1, h2, h3, h4⟩ := cut_parse k hk us c ⟨[], none, [], 0, 0⟩ rfl rfl
  refine ⟨n, h0, ?_, ?_, h3, h4⟩
  · unfold parse; rw [h1]; simp
  · unfold parse; rw [h2]; simp

/-- **D1**, durability: a unit whose bytes all precede the cut (in
particular, every fsynced unit) is recovered. -/
theorem recover_has_durable (k : Codec Un) (hk : k.Sound) (us : List (Nat × Un)) (c : Nat) :
    ∃ n, (parse k ((encAll k us).take c)).units = us.take n ∧
      ∀ j, j ≤ us.length → (encAll k (us.take j)).length ≤ c → j ≤ n := by
  obtain ⟨n, hn, h1, _, _, h4⟩ := recover_prefix k hk us c
  refine ⟨n, h1, fun j hj hjc => ?_⟩
  by_contra hlt
  rcases h4 with h4 | h4
  · omega
  · have := encAll_len_mono k us (show n + 1 ≤ j by omega); omega

/-- **D1**, repair: cutting the file at `valid_end` (`open` does `set_len`)
leaves exactly the encoding of the recovered units. -/
theorem truncate_exact (k : Codec Un) (hk : k.Sound) (us : List (Nat × Un)) (c : Nat) :
    ∃ n, (parse k ((encAll k us).take c)).units = us.take n ∧
      ((encAll k us).take c).take (parse k ((encAll k us).take c)).vend = encAll k (us.take n) := by
  obtain ⟨n, _, h1, h2, h3, _⟩ := recover_prefix k hk us c
  refine ⟨n, h1, ?_⟩
  rw [h2, List.take_take, Nat.min_eq_left h3, encAll_take_drop k us n, List.take_left]

/-- **D5.** A cut inside the bytes of unit `j` recovers exactly the units
before it: a remote delta (records, vector, horizon: one unit) is applied
entirely or not at all. -/
theorem cut_inside_unit (k : Codec Un) (hk : k.Sound) (us : List (Nat × Un)) (j c : Nat)
    (hj : j < us.length) (h1 : (encAll k (us.take j)).length ≤ c)
    (h2 : c < (encAll k (us.take (j + 1))).length) :
    (parse k ((encAll k us).take c)).units = us.take j := by
  obtain ⟨n, hn, hu, _, h3, h4⟩ := recover_prefix k hk us c
  have hjn : j ≤ n := by
    by_contra hlt
    rcases h4 with h4 | h4
    · omega
    · have := encAll_len_mono k us (show n + 1 ≤ j by omega); omega
  have hnj : n ≤ j := by
    by_contra hlt
    have := encAll_len_mono k us (show j + 1 ≤ n by omega); omega
  rw [hu, Nat.le_antisymm hnj hjn]

/-! ## D2: snapshot + journal, at every crash point of compaction -/

section Snapshot
variable {St : Type} (ap : St → Un → St) (s0 : St) (h : Nat → Un)

/-- The full history: `st n` is the state after the first `n` units. -/
def st : Nat → St
  | 0 => s0
  | n + 1 => ap (st n) (h n)

/-- `Store::open`: replay journal entries on top of a snapshot at seq `q`,
skipping those it contains; a gap is `Damaged` (`none`). -/
def replayJ : Nat × St → List (Nat × Un) → Option (Nat × St)
  | acc, [] => some acc
  | (q, x), (s, u) :: rest =>
    if s ≤ q then replayJ (q, x) rest
    else if s = q + 1 then replayJ (s, ap x u) rest
    else none

/-- `n` consecutive journal entries after unit `a` (seq numbers from 1). -/
def seg : Nat → Nat → List (Nat × Un)
  | _, 0 => []
  | a, n + 1 => (a + 1, h a) :: seg (a + 1) n

/-- **D2.** A snapshot at unit `s` and a journal holding units `a+1 … a+n`
with `a ≤ s` (the old journal, or the new one, or either cut by a power
failure) replay to the state after `max s (a+n)` units of the full history. -/
theorem snapshot_journal : ∀ (n a s : Nat), a ≤ s →
    replayJ ap (s, st ap s0 h s) (seg h a n) = some (max s (a + n), st ap s0 h (max s (a + n))) := by
  intro n
  induction n with
  | zero => intro a s has; simp [seg, replayJ, Nat.max_eq_left has]
  | succ n ih =>
    intro a s has
    simp only [seg, replayJ]
    by_cases h1 : a + 1 ≤ s
    · rw [if_pos h1, show a + (n + 1) = a + 1 + n by omega]; exact ih (a + 1) s h1
    · have has' : a = s := by omega
      subst has'
      rw [if_neg h1, if_pos rfl, show max a (a + (n + 1)) = max (a + 1) (a + 1 + n) by omega]
      exact ih (a + 1) (a + 1) (le_refl _)

end Snapshot

/-! ## D4: resuming a download

`Store::incoming` / `Incoming` (`lib.rs`). The part file has visible bytes
`data` and fsynced bytes `dc`; the length record `tmp/in-….len` is written
without fsync, so after a power cut it holds the last value it durably had
or any value written since (`lv`), or garbage. `open` resumes at the
recorded length if it is not beyond the file, else at 0, cuts the file
there, and records the length if it differs. -/

section Resume

structure Part where
  data : List Nat
  dc : List Nat
  cur : Option Nat
  lv : List Nat
  isOpen : Bool

/-- The resume length `Store::incoming` computes. -/
def resumeLen (p : Part) : Nat :=
  match p.cur with
  | some n => if n ≤ p.data.length then n else 0
  | none => 0

inductive PStep (src : List Nat) : Part → Part → Prop
  /-- `Store::incoming`: cut the part to the recorded length (or 0), record
  it if it differs (no fsync). -/
  | openI (p : Part) : p.isOpen = false →
      PStep src p ⟨p.data.take (resumeLen p), p.dc, some (resumeLen p),
        if p.cur = some (resumeLen p) then p.lv else p.lv ++ [resumeLen p], true⟩
  /-- `Incoming::write`: the sender's next bytes. -/
  | write (p : Part) (n : Nat) : p.isOpen = true →
      PStep src p ⟨p.data ++ (src.drop p.data.length).take n, p.dc, p.cur, p.lv, true⟩
  /-- `Incoming::checkpoint`: fsync, then the length record (no fsync). -/
  | ckpt (p : Part) : p.isOpen = true →
      PStep src p ⟨p.data, p.data, some p.data.length, p.lv ++ [p.data.length], true⟩
  /-- Power cut: the fsynced bytes plus anything after them; the length record
  shows one value written since its last durable one, or garbage (`none`). -/
  | cut (p : Part) (g : List Nat) (v : Option Nat) : (∀ n, v = some n → n ∈ p.lv) →
      PStep src p ⟨p.dc ++ g, p.dc, v, v.toList, false⟩

inductive PReach (src : List Nat) (p0 : Part) : Part → Prop
  | base : PReach src p0 p0
  | step {p q : Part} : PReach src p0 p → PStep src p q → PReach src p0 q

/-- Fsynced bytes are the sender's; every length a power cut can show is
covered by fsynced bytes; while open the visible bytes are the sender's. -/
structure PInv (src : List Nat) (p : Part) : Prop where
  dc_src : p.dc = src.take p.dc.length
  lv_dc : ∀ n ∈ p.lv, n ≤ p.dc.length
  cur_lv : ∀ n, p.cur = some n → n ∈ p.lv
  closed : p.isOpen = false →
    p.dc.length ≤ p.data.length ∧ p.data.take p.dc.length = p.dc ∧ ∀ n ∈ p.lv, p.cur = some n
  opened : p.isOpen = true → p.data = src.take p.data.length ∧ ∀ n ∈ p.lv, n ≤ p.data.length

theorem PInv.step {src : List Nat} {p q : Part} (hi : PInv src p) (hs : PStep src p q) :
    PInv src q := by
  cases hs with
  | openI hopen =>
    obtain ⟨hdl, htk, hlvc⟩ := hi.closed hopen
    -- the resume length is a recorded length, so covered by fsynced bytes
    have hcases : resumeLen p = 0 ∨ p.cur = some (resumeLen p) := by
      unfold resumeLen
      cases hc : p.cur with
      | none => exact Or.inl rfl
      | some n =>
        simp only
        split
        · exact Or.inr rfl
        · exact Or.inl rfl
    have hle : resumeLen p ≤ p.dc.length := by
      rcases hcases with h | h
      · rw [h]; exact Nat.zero_le _
      · exact hi.lv_dc _ (hi.cur_lv _ h)
    have hld : resumeLen p ≤ p.data.length := le_trans hle hdl
    -- any recorded value is the current one, which is the resume length
    have hlv : ∀ n ∈ p.lv, n = resumeLen p := by
      intro n hn
      have hc := hlvc n hn
      have hn' := hi.lv_dc n hn
      unfold resumeLen; rw [hc]; simp only; rw [if_pos (le_trans hn' hdl)]
    refine ⟨hi.dc_src, ?_, ?_, fun h => absurd h (by simp), fun _ => ⟨?_, ?_⟩⟩
    · intro n hn
      split at hn
      · exact hi.lv_dc n hn
      · rcases List.mem_append.1 hn with hn | hn
        · exact hi.lv_dc n hn
        · simp at hn; rw [hn]; exact hle
    · intro n hn
      simp only [Option.some.injEq] at hn
      subst hn
      split
      · rename_i hc; exact hi.cur_lv _ hc
      · simp
    · show p.data.take (resumeLen p) = src.take (p.data.take (resumeLen p)).length
      rw [List.length_take, Nat.min_eq_left hld]
      have : p.data.take (resumeLen p) = (p.data.take p.dc.length).take (resumeLen p) := by
        rw [List.take_take, Nat.min_eq_left hle]
      have e2 : p.dc.take (resumeLen p) = src.take (resumeLen p) := by
        conv_lhs => rw [hi.dc_src]
        rw [List.take_take, Nat.min_eq_left hle]
      rw [this, htk, e2]
    · intro n hn
      simp only [List.length_take, Nat.min_eq_left hld]
      split at hn
      · exact le_of_eq (hlv n hn)
      · rcases List.mem_append.1 hn with hn | hn
        · exact le_of_eq (hlv n hn)
        · simp at hn; omega
  | write n hopen =>
    obtain ⟨hds, hlvd⟩ := hi.opened hopen
    refine ⟨hi.dc_src, hi.lv_dc, hi.cur_lv, fun h => absurd h (by simp), fun _ => ⟨?_, ?_⟩⟩
    · have hlen : p.data.length ≤ src.length := by
        have := congrArg List.length hds; simp at this; omega
      have e : p.data ++ (src.drop p.data.length).take n = src.take (p.data.length + n) := by
        rw [List.take_add, ← hds]
      rw [e, List.length_take]
      by_cases hk : p.data.length + n ≤ src.length
      · rw [Nat.min_eq_left hk]
      · rw [Nat.min_eq_right (by omega), List.take_of_length_le (by omega), List.take_length]
    · intro m hm; have := hlvd m hm; simp; omega
  | ckpt hopen =>
    obtain ⟨hds, hlvd⟩ := hi.opened hopen
    refine ⟨hds, ?_, ?_, fun h => absurd h (by simp), fun _ => ⟨hds, ?_⟩⟩
    · intro m hm
      rcases List.mem_append.1 hm with hm | hm
      · exact hlvd m hm
      · simp at hm; rw [hm]
    · intro m hm; simp at hm; subst hm; simp
    · intro m hm
      rcases List.mem_append.1 hm with hm | hm
      · exact hlvd m hm
      · simp at hm; rw [hm]
  | cut g v hv =>
    refine ⟨hi.dc_src, ?_, ?_, fun _ => ⟨by simp, by simp, ?_⟩, fun h => absurd h (by simp)⟩
    · intro n hn
      cases v with
      | none => simp at hn
      | some m => simp at hn; subst hn; exact hi.lv_dc _ (hv _ rfl)
    · intro n hn; cases v <;> simp_all
    · intro n hn; cases v <;> simp_all

theorem PReach.inv {src : List Nat} {p0 p : Part} (h : PReach src p0 p) (h0 : PInv src p0) :
    PInv src p := by
  induction h with
  | base => exact h0
  | step _ hs ih => exact ih.step hs

/-- A part file as `Store::incoming` creates it when no length record is left. -/
def fresh : Part := ⟨[], [], none, [], false⟩

/-- **D4.** Starting from a new part file (no stale length record), through
any writes, checkpoints, power cuts and reopenings: whenever a download is
open, the bytes `[0, len)` it resumes from are the sender's. -/
theorem resume_prefix {src : List Nat} {p : Part} (h : PReach src fresh p) (ho : p.isOpen = true) :
    p.data = src.take p.data.length :=
  ((h.inv ⟨by simp [fresh], by simp [fresh], by simp [fresh], fun _ => by simp [fresh],
    fun h => by simp [fresh] at h⟩).opened ho).1

/-- **D4 fails with a stale length record.** `Incoming::finish_if` and
`abort` remove the part, then (separately) the `.len` file; a crash in
between, or a removal the power cut undoes, leaves a record `n` for a part
that no longer exists. The next download of that blob resets to 0 and
records 0 without fsync; a checkpoint fsyncs 1 byte and records 1 without
fsync; a power cut brings back the old record `2` and garbage after the
fsynced byte; the reopened download resumes at 2 on top of a garbage byte.
(The bytes are then caught by `finish_if`'s check with the file key, H1,
and dropped; but the resume offset was wrong.) -/
theorem stale_len_breaks_resume : ∃ p : Part, PReach [1, 1, 1] ⟨[], [], some 2, [2], false⟩ p ∧
    p.isOpen = true ∧ p.data ≠ [1, 1, 1].take p.data.length := by
  have h1 := PReach.step (PReach.base (src := [1, 1, 1]) (p0 := ⟨[], [], some 2, [2], false⟩))
    (PStep.openI _ rfl)
  have h2 := PReach.step h1 (PStep.write _ 1 rfl)
  have h3 := PReach.step h2 (PStep.ckpt _ rfl)
  have h4 := PReach.step h3 (PStep.cut _ [0, 0] (some 2) (by intro n hn; simp [resumeLen] at hn ⊢; omega))
  have h5 := PReach.step h4 (PStep.openI _ rfl)
  refine ⟨_, h5, rfl, ?_⟩
  simp [resumeLen]

end Resume

/-! ## D3: blobs before the record that refers to them -/

section Files

/-- Journal units that matter here: a record added pointing to a file, a record deleted. -/
inductive J where
  | add (r f : Nat)
  | del (r : Nat)

/-- The file each record points to, if live, after replaying `l`. -/
def liveF (l : List J) : Nat → Option Nat :=
  l.foldl (fun m j => match j with
    | .add r f => Function.update m r (some f)
    | .del r => Function.update m r none) (fun _ => none)

structure DS where
  units : List J
  dur : Nat
  files : Nat → Prop

/-- `flushed = true`: a sweep removes files only right after a flush (nothing
journaled since). `flushed = false`: what `Inner::sweep` checks, the
in-memory state (it relies on the 30-day grace period instead). -/
inductive DStep (flushed : Bool) : DS → DS → Prop
  /-- `put_original` / `put_preview`: written, fsynced, renamed, folder fsynced. -/
  | putFile (s : DS) (f : Nat) : DStep flushed s ⟨s.units, s.dur, fun g => s.files g ∨ g = f⟩
  /-- A commit referring to a file the caller stored first. -/
  | add (s : DS) (r f : Nat) : s.files f → DStep flushed s ⟨s.units ++ [.add r f], s.dur, s.files⟩
  | del (s : DS) (r : Nat) : DStep flushed s ⟨s.units ++ [.del r], s.dur, s.files⟩
  | fsync (s : DS) : DStep flushed s ⟨s.units, s.units.length, s.files⟩
  | sweep (s : DS) (f : Nat) : (∀ r, liveF s.units r ≠ some f) →
      (flushed = true → s.dur = s.units.length) →
      DStep flushed s ⟨s.units, s.dur, fun g => s.files g ∧ g ≠ f⟩
  | cut (s : DS) (k : Nat) : s.dur ≤ k → k ≤ s.units.length →
      DStep flushed s ⟨s.units.take k, s.dur, s.files⟩

inductive DReach (flushed : Bool) : DS → Prop
  | zero : DReach flushed ⟨[], 0, fun _ => False⟩
  | step {s t : DS} : DReach flushed s → DStep flushed s t → DReach flushed t

theorem liveF_snoc (l : List J) (j : J) : liveF (l ++ [j]) = match j with
    | .add r f => Function.update (liveF l) r (some f)
    | .del r => Function.update (liveF l) r none := by
  simp [liveF, List.foldl_append]

/-- **D3.** With a sweep that runs only on a flushed journal: whatever power
cut comes, every record live in the recovered state finds its file. -/
theorem file_before_record {s : DS} (h : DReach true s) :
    s.dur ≤ s.units.length ∧ ∀ k, s.dur ≤ k → k ≤ s.units.length →
      ∀ r f, liveF (s.units.take k) r = some f → s.files f := by
  induction h with
  | zero => exact ⟨le_refl _, fun k _ hk r f h => by simp at hk; subst hk; simp [liveF] at h⟩
  | @step s t _ hs ih =>
    obtain ⟨hdl, ih⟩ := ih
    cases hs with
    | putFile g => exact ⟨hdl, fun k h1 h2 r f h => Or.inl (ih k h1 h2 r f h)⟩
    | add r0 f0 hf =>
      refine ⟨by simp; omega, fun k h1 h2 r f h => ?_⟩
      by_cases hk : k ≤ s.units.length
      · rw [List.take_append_of_le_length hk] at h; exact ih k h1 hk r f h
      · rw [List.take_of_length_le (by simp at h2 ⊢; omega), liveF_snoc] at h
        dsimp only at h
        by_cases hr : r = r0
        · subst hr; simp at h; subst h; exact hf
        · rw [Function.update_of_ne hr] at h
          exact ih _ hdl (le_refl _) r f (by rw [List.take_length]; exact h)
    | del r0 =>
      refine ⟨by simp; omega, fun k h1 h2 r f h => ?_⟩
      by_cases hk : k ≤ s.units.length
      · rw [List.take_append_of_le_length hk] at h; exact ih k h1 hk r f h
      · rw [List.take_of_length_le (by simp at h2 ⊢; omega), liveF_snoc] at h
        dsimp only at h
        by_cases hr : r = r0
        · subst hr; simp at h
        · rw [Function.update_of_ne hr] at h
          exact ih _ hdl (le_refl _) r f (by rw [List.take_length]; exact h)
    | fsync => exact ⟨le_refl _, fun k h1 h2 r f h => ih k (le_trans hdl h1) h2 r f h⟩
    | sweep g hg hfl =>
      refine ⟨hdl, fun k h1 h2 r f h => ⟨ih k h1 h2 r f h, ?_⟩⟩
      have hk : k = s.units.length := by have := hfl rfl; simp only at h1 h2; omega
      subst hk
      rw [List.take_length] at h
      intro hfg; subst hfg; exact hg r h
    | cut k0 h1 h2 =>
      refine ⟨by simp; omega, fun k hk1 hk2 r f h => ?_⟩
      rw [List.take_take] at h
      simp only [List.length_take] at hk1 hk2
      exact ih _ (Nat.le_min.2 ⟨hk1, h1⟩) (Nat.le_trans (Nat.min_le_right _ _) h2) r f h

/-- **D3 fails for a sweep on the in-memory state.** A record is added
(file first) and fsynced, then deleted; before that deletion is fsynced the
sweep sees the record dead and removes its file; a power cut brings the
record back without its file. (`Inner::sweep` runs after a flush, but not
atomically with it, and removes only files of records dead at every sweep
for 30 days, so in the code this needs a delete that stays unfsynced at the
moment the grace period runs out, e.g. a revive and delete arriving between
the flush and the sweep.) -/
theorem sweep_unflushed_breaks_d3 : ∃ s : DS, DReach false s ∧ ∃ k r f, s.dur ≤ k ∧
    k ≤ s.units.length ∧ liveF (s.units.take k) r = some f ∧ ¬ s.files f := by
  have h1 := DReach.step (DReach.zero (flushed := false)) (DStep.putFile _ 0)
  have h2 := DReach.step h1 (DStep.add _ 0 0 (Or.inr rfl))
  have h3 := DReach.step h2 (DStep.fsync _)
  have h4 := DReach.step h3 (DStep.del _ 0)
  have h5 := DReach.step h4 (DStep.sweep _ 0 (by intro r; simp [liveF])
    (by simp))
  refine ⟨_, h5, 1, 0, 0, le_refl _, by simp, by simp [liveF], by simp⟩

end Files

end SyncModel.Durable
