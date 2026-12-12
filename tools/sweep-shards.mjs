// Suites that `tools/sweep full` splits into processes. One place for
// tools/sweep.mjs (which makes them) and tools/main-full.mjs `failing` (which names them for Paseo's
// merge batch). A family `X` runs in full as `X#1` … `X#n`, shard i with `<env>=i/n`; fast and affected run `X` whole.
//
// rel:core/membership: MSIM_SHARD=i/n of the 300 seeds (core/tests/membership.rs `pick_seeds`; the
// shards together run exactly the seeds 1..=300). Four: each holds 75 seeds (more than the test's own
// default of 60, so its coverage asserts still see every rare path) and takes about 250-320 s, below
// rs:app/lib, the longest suite that cannot be split (520-670 s in the main runs).
export const SHARDS = { "rel:core/membership": { n: 4, env: "MSIM_SHARD" } };

/** The family of a suite name: `X#3` -> `X`; any other name is its own family. */
export const family = (name) => {
  const i = name.lastIndexOf("#");
  return i > 0 && /^\d+$/.test(name.slice(i + 1)) && SHARDS[name.slice(0, i)] ? name.slice(0, i) : name;
};

/** Every name that means the same suite: the family and its shards (`X`, `X#1` … `X#n`), or just the name. */
export const sameSuite = (name) => {
  const f = family(name);
  return SHARDS[f] ? [f, ...Array.from({ length: SHARDS[f].n }, (_, i) => `${f}#${i + 1}`)] : [name];
};
