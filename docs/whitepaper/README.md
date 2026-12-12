# Sync white paper

`sync.pdf` is a white paper on Gleanash synchronisation for general readers: the design, the
promises proved in Lean (with their conditions), what is not promised, and how it was checked.
`sync.tex` is the main file; each section is in `sections/`.

It describes synchronisation with format v4 cryptography (ML-KEM-1024 and ML-DSA-87 alone, HPKE). The Lean proofs are cited from their public repository,
`github.com/ninthcell/Gleanash-sync-model`. When the design, `docs/PROVEN_PROPERTIES.md` or
`docs/VERIFY_FINDINGS.md` change, update the matching section and the appendices:

| Part | Must match |
|---|---|
| Appendix B (`sections/b-evidence.tex`) | theorem names in `verify/SyncModel/` and the list in `docs/PROVEN_PROPERTIES.md` |
| Appendix C (`sections/c-numbers.tex`) | the constants and documents listed in its source comment |
| §10 conditions, §11 | the "단" lines of `docs/PROVEN_PROPERTIES.md` and open items of `docs/VERIFY_FINDINGS.md` |
| §12 and appendix C (Lean counts) | files, lines and theorems in `verify/SyncModel/` |
| §13 (`sections/12b-related.tex`) | the cited systems' public documentation |

**The PDF cites no code and no repository document**: it is written for readers of the design, not of the code. Where a
statement comes from is kept in the source only: `\src{...}` prints nothing, and appendix C keeps
its sources in a comment. Do not add file paths, code identifiers, commit hashes or internal
finding ids (A1, Q6, ...) to printed text. Lean theorem names are printed (appendix B, a few
counterexamples in the text) as names of the proofs, without their files.

Citations of published work give the work and, where it has them, its pages; they do not point to
sections, figures or theorem numbers inside it.

## Build

The engine is XeTeX through [Tectonic](https://tectonic-typesetting.github.io/) 0.17.0, which
downloads the TeX packages it needs on first use. With `tectonic` on the path:

```sh
cd docs/whitepaper
tectonic -X compile --keep-logs sync.tex
grep -c -E "Warning|Overfull|Underfull|Missing character" sync.log   # expect 0
rm sync.log
```

The build must end without LaTeX warnings. Tectonic itself prints
`Fontconfig error: Cannot load default config file`; that is Tectonic's own font lookup on
Windows, not a LaTeX warning, and the fonts are loaded by file name.

Fonts: TeX Gyre Pagella (text and math), TeX Gyre Heros (headings), Latin Modern Mono (code),
all from Tectonic's bundle.

Commit `sync.pdf` together with the sources it was built from.
