import SyncModel
open Lean Elab Command

/-- The axioms of every constant declared in a `SyncModel.*` module (theorems, definitions,
instances, structures): how many constants, how many theorems, the union of the axioms they use, and
any constant that uses an axiom outside the three standard ones. Run: `cd verify && lake env lean ../tools/lean-axioms.lean`. -/
elab "#axioms_of_syncmodel" : command => do
  let env ← getEnv
  let mut names : Array Name := #[]
  let mut thms : Nat := 0
  let mut mods : Nat := 0
  for i in [0:env.header.moduleNames.size] do
    let m := env.header.moduleNames[i]!
    if (`SyncModel).isPrefixOf m then
      mods := mods + 1
      for n in env.header.moduleData[i]!.constNames do
        names := names.push n
        if let some (.thmInfo _) := env.find? n then thms := thms + 1
  let std : List Name := [`propext, `Classical.choice, `Quot.sound]
  let mut union : Array Name := #[]
  let mut bad : Array (Name × Array Name) := #[]
  for n in names do
    let ax ← liftCoreM (collectAxioms n)
    for a in ax do
      unless union.contains a do union := union.push a
    let extra := ax.filter (fun a => !std.contains a)
    unless extra.isEmpty do bad := bad.push (n, extra)
  logInfo m!"modules: {mods}, constants: {names.size}, theorems: {thms}"
  logInfo m!"union of axioms: {union.toList}"
  logInfo m!"constants using a non-standard axiom: {bad.size} {bad.toList.take 20}"

#axioms_of_syncmodel
