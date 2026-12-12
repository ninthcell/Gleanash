import Mathlib.Data.Set.Basic
import Mathlib.Tactic

/-!
# Confidentiality after removal, symbolically (R1)

A Dolev–Yao term algebra for the key material of device disconnection (`member/mod.rs`,
`member/keychain.rs`): epoch library keys `DK_e` (`key e`), each device's
recipient private key (`priv d`, never leaves the device), wraps to a device
(`wrap d m`: HPKE base mode with ML-KEM-1024, HKDF-SHA384 and AES-256-GCM,
format v4; opens only with `priv d`), symmetric seals (`enc e m`: AES-GCM under `DK_e`, opens only with
`key e`), plaintexts (`data x`) and pairs. A forward link
`seal(DK_prev, DK_next)` is `enc prev (key next)`: it opens with the *older*
key. (H1, H2: a enc or wrap opens only with its key; nothing else is
modelled about the cryptography.)

What a removed device knows (`Kn`): everything it ever held (`init`), plus
everything sent in any room whose key it can derive (`traffic e`), closed
under opening pairs, wraps and seals with what it knows. Rooms it can enter
are therefore not fixed in advance: deriving a key opens that room's traffic.

`Prot S bad m`: every occurrence in `m` of a key in `S` (the keys of epochs
the device is not a member of) and of a secret plaintext sits under a wrap
to an honest device or a enc with a key in `S`; and no honest device's
private key occurs. `secrecy`: if what the device held and every room it
could enter only carry protected messages, nothing it derives is a key in `S`
or a secret plaintext. `protocol_ok` instantiates this with the traffic the
code sends: in an epoch's room, data sealed with that epoch's (or an older)
key, rekey documents sealed with the old key whose wraps go to listed members
only, admissions wrapped to the admitted device; links only inside versions
sealed with the new key (`keychain` docs).

`link_leaks`: one forward link in a rekey document or an old room gives the
removed device the new key and everything sealed under it — the reason the
code has no `back`/forward enc in rekey documents.

R1's refinement ("from the moment the writer knows of the removal"): a
member that has not followed yet still seals with the old key; its writes
are not secret. `Sec` is the set of plaintexts first sealed under a key of
`S`; `late_writer_readable` shows the old-key write is derivable.
-/

namespace SyncModel.Secrecy

/-- Messages: `K` epoch ids, `Dv` devices, `X` plaintexts. -/
inductive Msg (K Dv X : Type)
  | key (e : K)
  | priv (d : Dv)
  | wrap (d : Dv) (m : Msg K Dv X)
  | enc (e : K) (m : Msg K Dv X)
  | data (x : X)
  | pair (a b : Msg K Dv X)

open Msg

variable {K Dv X : Type}

/-- What the removed device derives from `init` and the traffic of every room
whose key it derives. -/
inductive Kn (init : Set (Msg K Dv X)) (traffic : K → Set (Msg K Dv X)) : Msg K Dv X → Prop
  | init {m} : m ∈ init → Kn init traffic m
  | room {e m} : Kn init traffic (key e) → m ∈ traffic e → Kn init traffic m
  | fst {a b} : Kn init traffic (pair a b) → Kn init traffic a
  | snd {a b} : Kn init traffic (pair a b) → Kn init traffic b
  | unwrap {d m} : Kn init traffic (wrap d m) → Kn init traffic (priv d) → Kn init traffic m
  | dec {e m} : Kn init traffic (enc e m) → Kn init traffic (key e) → Kn init traffic m

/-- Protected: keys of `S` and secret plaintexts occur only under a wrap to an
honest device (not in `bad`) or a enc with a key of `S`; no honest private
key occurs. -/
def Prot (S : Set K) (bad : Set Dv) (Sec : Set X) : Msg K Dv X → Prop
  | key e => e ∉ S
  | priv d => d ∈ bad
  | wrap d m => d ∉ bad ∨ Prot S bad Sec m
  | enc e m => e ∈ S ∨ Prot S bad Sec m
  | data x => x ∉ Sec
  | pair a b => Prot S bad Sec a ∧ Prot S bad Sec b

/-- **R1 (the secrecy invariant).** If everything the removed device ever held
is protected, and so is all traffic in every room whose key is not in `S`,
then every message it can derive is protected: it derives no key of `S`, no
honest device's private key, and no secret plaintext. -/
theorem secrecy {S : Set K} {bad : Set Dv} {Sec : Set X} {init : Set (Msg K Dv X)}
    {traffic : K → Set (Msg K Dv X)} (hinit : ∀ m ∈ init, Prot S bad Sec m)
    (htraffic : ∀ e, e ∉ S → ∀ m ∈ traffic e, Prot S bad Sec m) {m : Msg K Dv X}
    (h : Kn init traffic m) : Prot S bad Sec m := by
  induction h with
  | init hm => exact hinit _ hm
  | room _ hm ih => exact htraffic _ ih _ hm
  | fst _ ih => exact ih.1
  | snd _ ih => exact ih.2
  | unwrap _ _ ih1 ih2 => exact ih1.resolve_left (not_not.2 ih2)
  | dec _ _ ih1 ih2 => exact ih1.resolve_left ih2

theorem no_key {S : Set K} {bad : Set Dv} {Sec : Set X} {init : Set (Msg K Dv X)}
    {traffic : K → Set (Msg K Dv X)} (hinit : ∀ m ∈ init, Prot S bad Sec m)
    (htraffic : ∀ e, e ∉ S → ∀ m ∈ traffic e, Prot S bad Sec m) {e : K} (he : e ∈ S) :
    ¬ Kn init traffic (key e) := fun h => secrecy hinit htraffic h he

theorem no_secret {S : Set K} {bad : Set Dv} {Sec : Set X} {init : Set (Msg K Dv X)}
    {traffic : K → Set (Msg K Dv X)} (hinit : ∀ m ∈ init, Prot S bad Sec m)
    (htraffic : ∀ e, e ∉ S → ∀ m ∈ traffic e, Prot S bad Sec m) {x : X} (hx : x ∈ Sec) :
    ¬ Kn init traffic (data x) := fun h => secrecy hinit htraffic h hx

/-! ## The protocol's traffic -/

section Protocol

/-- What the code sends in the room of epoch `e` (one constructor per kind of
message). `wraps` are those of rekey documents from `e` (`Rekey.wraps`) and
admissions (`Admit.wrap`); `epochs older` gives the keys a replica's versions
can be sealed with in room `e` (its own and earlier ones on its path, the
base's versions keep their old seals). -/
inductive Sent (older : K → K → Prop) (rcpt : K → K → Dv → Prop) (plain : K → K → X → Prop)
    (link : K → K → Prop) : K → Msg K Dv X → Prop
  /-- A version sealed with an epoch key `f` (this epoch's or an older one). -/
  | ver {e f x} : older f e → plain e f x → Sent older rcpt plain link e (enc f (data x))
  /-- A rekey document from `e` to `e'`, sealed with `DK_e`: one wrap of `DK_e'`
  per listed member. Admissions are the same shape (`Admit`). -/
  | rekey {e e' d} : rcpt e e' d → Sent older rcpt plain link e (enc e (wrap d (key e')))
  /-- The library record with a forward link `seal(DK_f, DK_g)`, inside a
  version sealed with `DK_e` (the keychain rule: only in records sealed with
  the new epoch's key). -/
  | linkv {e f g} : link e g → older f g → Sent older rcpt plain link e (enc e (enc f (key g)))

/-- **R1 for the protocol.** Let `S` be the epochs the removed device `x` is
not a member of, closed upwards along paths (`hS`: a version sealed with an
older key `f` sent in a room `e ∉ S` has `f ∉ S` too, since `f` is on `e`'s
path). If (i) rekeys wrap keys of `S` only to listed members, never to `x`
(`hr`), (ii) a forward link to a key of `S` sits only in records sealed with
a key of `S` (`hl`), (iii) every secret plaintext is sealed only with keys of
`S` (`hp`: secret = first written by a writer that knew of the removal,
which seals with the new key), and (iv) the device started with only its own
private key, keys outside `S` and non-secret data, then it never derives a
key of `S` or a secret plaintext. -/
theorem protocol_ok {older : K → K → Prop} {rcpt : K → K → Dv → Prop} {plain : K → K → X → Prop}
    {link : K → K → Prop} {S : Set K} {Sec : Set X} {x : Dv} {init : Set (Msg K Dv X)}
    (hS : ∀ e f, older f e → e ∉ S → f ∉ S)
    (hr : ∀ e e' d, rcpt e e' d → e' ∈ S → d ≠ x)
    (hl : ∀ e g, link e g → g ∈ S → e ∈ S)
    (hp : ∀ e f y, plain e f y → y ∈ Sec → f ∈ S)
    (hinit : ∀ m ∈ init, Prot S {x} Sec m) :
    (∀ e, e ∈ S → ¬ Kn init (fun e => {m | Sent older rcpt plain link e m}) (key e)) ∧
    (∀ y ∈ Sec, ¬ Kn init (fun e => {m | Sent older rcpt plain link e m}) (data y)) := by
  have ht : ∀ e, e ∉ S → ∀ m ∈ {m | Sent older rcpt plain link e m}, Prot S {x} Sec m := by
    intro e he m hm
    cases hm with
    | @ver f y hof hpl =>
      right
      show y ∉ Sec
      intro hy; exact hS e f hof he (hp e f y hpl hy)
    | @rekey e' d hrc =>
      right
      by_cases he' : e' ∈ S
      · left; exact hr e e' d hrc he'
      · right; exact he'
    | @linkv f g hlk hfg =>
      right; right
      show g ∉ S
      intro hg; exact he (hl e g hlk hg)
  exact ⟨fun e he => no_key hinit ht he, fun y hy => no_secret hinit ht hy⟩

end Protocol

/-! ## Counterexamples -/

namespace Cex

/-- Epochs `0` (the device was a member) and `1` (opened by the rekey that
removed it); devices `0` (the removed one) and `1`; plaintexts `Nat`. -/
abbrev M := Msg Nat Nat Nat

/-- The removed device: its own private key and the old key. -/
def init : Set M := {priv 0, key 0}

/-- A forward link `seal(DK_0, DK_1)` travels in the old room (in a rekey
document, or in a version
sealed with the old key); the new room carries a version sealed with `DK_1`. -/
def leaky : Nat → Set M := fun e =>
  if e = 0 then {enc 0 (enc 0 (key 1))} else {enc 1 (data 7)}

/-- **A link in an old room leaks the new epoch.** The removed device opens
the outer enc and the link with `DK_0`, gets `DK_1`, enters the new room and
reads plaintext `7`, written after its removal. -/
theorem link_leaks : Kn init leaky (key 1) ∧ Kn init leaky (data 7) := by
  have k0 : Kn init leaky (key 0) := Kn.init (by simp [init])
  have l : Kn init leaky (enc 0 (enc 0 (key 1))) := Kn.room k0 (by simp [leaky])
  have k1 : Kn init leaky (key 1) := Kn.dec (Kn.dec l k0) k0
  exact ⟨k1, Kn.dec (Kn.room k1 (by simp [leaky])) k1⟩

/-- The same rooms without the link (the code: the link only inside a version
sealed with `DK_1`, which travels in the new room): nothing of epoch 1. -/
def safe : Nat → Set M := fun e =>
  if e = 0 then {enc 0 (wrap 1 (key 1))}
  else if e = 1 then {enc 1 (enc 0 (key 1)), enc 1 (data 7)} else ∅

theorem no_link_safe : ¬ Kn init safe (key 1) ∧ ¬ Kn init safe (data 7) := by
  have hinit : ∀ m ∈ init, Prot {1} {0} {7} m := by
    intro m hm; simp only [init, Set.mem_insert_iff, Set.mem_singleton_iff] at hm
    rcases hm with rfl | rfl <;> simp [Prot]
  have ht : ∀ e, e ∉ ({1} : Set Nat) → ∀ m ∈ safe e, Prot {1} {0} {7} m := by
    intro e he m hm
    have he1 : e ≠ 1 := he
    by_cases h0 : e = 0
    · subst h0; simp only [safe, ite_true, Set.mem_singleton_iff] at hm; subst hm; simp [Prot]
    · simp [safe, h0, he1] at hm
  exact ⟨no_key hinit ht (by simp), no_secret hinit ht (by simp)⟩

/-- **R1's refinement.** A member that has not followed yet still seals its new
write with the old key, in the old room: the removed device reads it. The
guarantee holds only for writes made after the writer knows of the removal. -/
def lagging : Nat → Set M := fun e => if e = 0 then {enc 0 (data 8)} else ∅

theorem late_writer_readable : Kn init lagging (data 8) :=
  Kn.dec (e := 0) (Kn.room (e := 0) (Kn.init (by simp [init])) (by simp [lagging])) (Kn.init (by simp [init]))

end Cex

end SyncModel.Secrecy
