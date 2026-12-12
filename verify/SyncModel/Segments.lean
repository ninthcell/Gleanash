import SyncModel.Blobs
import Mathlib.Tactic

/-!
# Segmented files (docs/FILE_FORMAT.md): the whole-file `Aead` from segments

Originals and previews are sealed as segments (the STREAM construction):
segment `j` of a file is sealed under the file's key with the nonce
`(j, last)`, `last` true exactly for the final segment; the file's key is
derived from the item's file key and the file's random salt (HKDF). A copy
"opens under key `k`" when every segment opens, in order, under the key
derived from `k` and the copy's salt, with the final flag on the last
segment only.

`Blobs.lean` takes AES-GCM over a whole file as an abstract `Aead` with two
hypotheses, `sound` and `complete`. This file shows that the segment
construction, given a per-segment AEAD with the same two properties and
nonce/key binding (a segment sealed under one key and nonce does not open
under another: what INT-CTXT gives for honestly generated keys and unique
nonces), yields a whole-file check with exactly those two properties
(`fileAead`), so every theorem of `Blobs.lean`, `BlobsKey.lean` … applies
unchanged to segmented files. Plus the lemmas behind the negative tests:
a truncated file, an extended one, and a file with any segment out of place
(reordered, duplicated, from another file or from the preview) does not
open, and the segments of a verified prefix are the honest ones (resume).
-/

set_option linter.unusedSectionVars false

namespace SyncModel.Segments

open SyncModel.Blobs

/-- A segment nonce: the segment's position and the final flag. -/
abbrev Nonce := Nat × Bool

/-- AES-GCM on one segment, abstractly: per-file keys `K`, ciphertexts `C`,
plaintexts `P`. Hypotheses, not axioms. -/
structure SegAead (K C P : Type) where
  enc : K → Nonce → P → C
  dec : K → Nonce → C → Option P
  /-- What opens was sealed under this key and nonce (INT-CTXT). -/
  sound : ∀ k n c p, dec k n c = some p → c = enc k n p
  /-- A sealed segment opens under its key and nonce. -/
  complete : ∀ k n p, dec k n (enc k n p) = some p
  /-- A segment sealed under one key and nonce is not one sealed under
  another (keys are derived per file from a random salt, nonces are unique
  within a file). -/
  bind : ∀ k n p k' n' p', enc k n p = enc k' n' p' → k = k' ∧ n = n'

variable {K C P : Type} (A : SegAead K C P)

/-- Seal the plaintext segments `ps` from position `i`: the final one with
`last = true`, every other one with `false`. -/
def sealF (k : K) : Nat → List P → List C
  | _, [] => []
  | i, p :: ps => A.enc k (i, ps.isEmpty) p :: sealF k (i + 1) ps

/-- Open the segments `cs` from position `i`: every one must open, the last
one as final, the others as not final. No segments: does not open. -/
def openF (k : K) : Nat → List C → Option (List P)
  | _, [] => none
  | i, c :: cs =>
    if cs.isEmpty then (A.dec k (i, true) c).map (fun p => [p])
    else (A.dec k (i, false) c).bind (fun p => (openF k (i + 1) cs).map (fun ps => p :: ps))

@[simp] theorem sealF_length (k : K) : ∀ (i : Nat) (ps : List P), (sealF A k i ps).length = ps.length
  | _, [] => rfl
  | i, _ :: ps => by simp [sealF, sealF_length k (i + 1) ps]

theorem sealF_isEmpty (k : K) (i : Nat) (ps : List P) : (sealF A k i ps).isEmpty = ps.isEmpty := by
  cases ps <;> simp [sealF]

/-- `complete` for whole files: a sealing opens to its plaintext. -/
theorem open_sealF (k : K) : ∀ (i : Nat) (ps : List P), ps ≠ [] → openF A k i (sealF A k i ps) = some ps
  | _, [], h => absurd rfl h
  | i, p :: ps, _ => by
    cases ps with
    | nil => simp [sealF, openF, A.complete]
    | cons q qs =>
      have ih := open_sealF k (i + 1) (q :: qs) (List.cons_ne_nil _ _)
      have hne : (sealF A k (i + 1) (q :: qs)).isEmpty = false := by simp [sealF]
      show openF A k i (A.enc k (i, false) p :: sealF A k (i + 1) (q :: qs)) = some (p :: q :: qs)
      simp only [openF, hne, Bool.false_eq_true, ite_false]
      simp [A.complete, ih]

/-- `sound` for whole files: what opens is the sealing of what it opened to. -/
theorem open_sound (k : K) : ∀ (i : Nat) (cs : List C) (ps : List P), openF A k i cs = some ps → cs = sealF A k i ps
  | _, [], _, h => by simp [openF] at h
  | i, c :: cs, ps, h => by
    cases cs with
    | nil =>
      simp only [openF, List.isEmpty_nil, ite_true, Option.map_eq_some_iff] at h
      obtain ⟨p, hp, rfl⟩ := h
      simp [sealF, A.sound _ _ _ _ hp]
    | cons d ds =>
      simp only [openF, List.isEmpty_cons, Bool.false_eq_true, ite_false, Option.bind_eq_some_iff,
        Option.map_eq_some_iff] at h
      obtain ⟨p, hp, qs, hqs, rfl⟩ := h
      have ih := open_sound k (i + 1) (d :: ds) qs hqs
      have hq : qs.isEmpty = false := by
        rw [← sealF_isEmpty A k (i + 1) qs, ← ih]; rfl
      simp [sealF, hq, A.sound _ _ _ _ hp, ← ih]

theorem open_ne_nil {k : K} {i : Nat} {cs : List C} {ps : List P} (h : openF A k i cs = some ps) : ps ≠ [] := by
  intro hp
  subst hp
  have := open_sound A k i cs [] h
  subst this
  simp [sealF, openF] at h

/-- Segment `n` of a sealing: position `i + n`, final iff it is the last. -/
theorem sealF_get (k : K) : ∀ (i : Nat) (ps : List P) (n : Nat) (h : n < ps.length),
    (sealF A k i ps)[n]? = some (A.enc k (i + n, decide (n + 1 = ps.length)) ps[n])
  | _, [], _, h => absurd h (by simp)
  | i, p :: ps, 0, _ => by
    cases ps <;> simp [sealF]
  | i, p :: ps, n + 1, h => by
    have h' : n < ps.length := by simpa using h
    have ih := sealF_get k (i + 1) ps n h'
    simp only [sealF, List.getElem?_cons_succ, ih, List.getElem_cons_succ, List.length_cons]
    rw [show i + 1 + n = i + (n + 1) by omega]
    simp

/-- **Every segment of a file that opens is in its place**: sealed under this
file's key, at this position, with the final flag exactly on the last one.
(Reordering, duplication, a segment from another file or from the preview,
truncation and extension are all instances.) -/
theorem opens_position {k : K} {i : Nat} {cs : List C} {ps : List P} (h : openF A k i cs = some ps)
    {n : Nat} {c : C} (hc : cs[n]? = some c) {k' : K} {m : Nat} {b : Bool} {p : P}
    (he : c = A.enc k' (m, b) p) : k' = k ∧ m = i + n ∧ b = decide (n + 1 = cs.length) := by
  have hs := open_sound A k i cs ps h
  subst hs
  have hn : n < ps.length := by
    have := (List.getElem?_eq_some_iff.mp hc).1
    simpa using this
  rw [sealF_get A k i ps n hn] at hc
  injection hc with hc
  rw [he] at hc
  obtain ⟨hk, hnn⟩ := A.bind _ _ _ _ _ _ hc
  simp only [Prod.mk.injEq] at hnn
  refine ⟨hk.symm, hnn.1.symm, ?_⟩
  rw [sealF_length]
  exact hnn.2.symm

/-- A segment that is not this file's segment for its position does not let
the file open: another key (another file, the preview), another position
(swapped, duplicated). -/
theorem foreign_fails {k : K} {i : Nat} {cs : List C} {n : Nat} {k' : K} {m : Nat} {b : Bool} {p : P}
    (hc : cs[n]? = some (A.enc k' (m, b) p)) (hf : k' ≠ k ∨ m ≠ i + n) : openF A k i cs = none := by
  cases h : openF A k i cs with
  | none => rfl
  | some ps =>
    obtain ⟨h1, h2, -⟩ := opens_position A h hc rfl
    rcases hf with hf | hf
    · exact absurd h1 hf
    · exact absurd h2 hf

/-- **Truncation:** a file cut after any number of whole segments short of
all of them does not open (its new last segment is not final). -/
theorem truncated_fails (k : K) (i : Nat) (ps : List P) (m : Nat) (hm : m < ps.length) :
    openF A k i ((sealF A k i ps).take m) = none := by
  cases m with
  | zero => simp [openF]
  | succ n =>
    have hn : n < ps.length := by omega
    have hc : ((sealF A k i ps).take (n + 1))[n]? = some (A.enc k (i + n, decide (n + 1 = ps.length)) ps[n]) := by
      rw [List.getElem?_take, ite_eq_left_iff.mpr (by omega)]
      exact sealF_get A k i ps n hn
    cases h : openF A k i ((sealF A k i ps).take (n + 1)) with
    | none => rfl
    | some qs =>
      obtain ⟨-, -, hb⟩ := opens_position A h hc rfl
      have hl : ((sealF A k i ps).take (n + 1)).length = n + 1 := by simp; omega
      rw [hl] at hb
      have : n + 1 ≠ ps.length := by omega
      simp [this] at hb

/-- **Extension:** a segment appended to a complete file makes it not open
(the old final segment is no longer last). -/
theorem extended_fails (k : K) (i : Nat) (ps : List P) (hp : ps ≠ []) (c : C) :
    openF A k i (sealF A k i ps ++ [c]) = none := by
  have hlen : 0 < ps.length := List.length_pos_iff.mpr hp
  set n := ps.length - 1 with hn
  have hnl : n < ps.length := by omega
  have hc : (sealF A k i ps ++ [c])[n]? = some (A.enc k (i + n, decide (n + 1 = ps.length)) ps[n]) := by
    rw [List.getElem?_append_left (by simp; omega)]
    exact sealF_get A k i ps n hnl
  cases h : openF A k i (sealF A k i ps ++ [c]) with
  | none => rfl
  | some qs =>
    obtain ⟨-, -, hb⟩ := opens_position A h hc rfl
    have h1 : n + 1 = ps.length := by omega
    simp [h1] at hb

/-- **Resume, complete:** every segment of an honest file before its last
opens as a non-final segment at its position (a prefix of an intact
download verifies). -/
theorem prefix_verifies (k : K) (i : Nat) (ps : List P) (n : Nat) (hn : n + 1 < ps.length) :
    ∃ c, (sealF A k i ps)[n]? = some c ∧ A.dec k (i + n, false) c = some ps[n] := by
  refine ⟨_, sealF_get A k i ps n (by omega), ?_⟩
  have : decide (n + 1 = ps.length) = false := by simp; omega
  rw [this, A.complete]

/-- **Resume, sound:** a segment of a prefix that opened as non-final at
its position is exactly the segment sealed there; so the verified prefix of
a download is built on only if it is what the sealer wrote. -/
theorem prefix_sound (k : K) (i n : Nat) (c : C) (q : P) (h : A.dec k (i + n, false) c = some q) :
    c = A.enc k (i + n, false) q :=
  A.sound _ _ _ _ h

/-! ## The whole-file `Aead` of `Blobs.lean` -/

/-- How the copies of one item's file look as bytes. A file is a salt
(header) and segments; the key of a file is derived from the item's key
`k : Kf` and its salt (`kdf`, HKDF). The intact copy under `k` is the
honest sealing of the item's content; any other copy (damaged, or sealed
under another item key) is not an honest sealing under `k` of anything,
whatever its header says. -/
structure Bytes {Kf S : Type} (kdf : Kf → S → K) where
  den : Copy Kf → S × List C
  plain : List P
  plain_ne : plain ≠ []
  salt : Kf → S
  intact : ∀ k, den (.full k true) = (salt k, sealF A (kdf k (salt k)) 0 plain)
  other : ∀ c k s ps, c ≠ .full k true → den c ≠ (s, sealF A (kdf k s) 0 ps)

/-- A copy opens under item key `k`: all its segments open, in order, under
the key derived from `k` and the copy's salt, the last one final. -/
def opensSeg {Kf S : Type} (kdf : Kf → S → K) (B : Bytes A kdf) (c : Copy Kf) (k : Kf) : Bool :=
  (openF A (kdf k (B.den c).1) 0 (B.den c).2).isSome

/-- **The segment construction is an `Aead` in the sense of `Blobs.lean`**:
`sound` and `complete` hold for the whole-file check, so every theorem
stated for an abstract `Aead` holds for segmented files. -/
def fileAead {Kf S : Type} (kdf : Kf → S → K) (B : Bytes A kdf) : Aead Kf where
  opens := opensSeg A kdf B
  sound := by
    intro c k h
    unfold opensSeg at h
    obtain ⟨ps, hps⟩ := Option.isSome_iff_exists.mp h
    by_contra hne
    apply B.other c k (B.den c).1 ps hne
    rw [← open_sound A _ 0 _ ps hps]
  complete := by
    intro k
    unfold opensSeg
    rw [B.intact]
    simp [open_sealF A _ 0 B.plain B.plain_ne]

end SyncModel.Segments
