# Frontend layer check on Windows: LF output and --json from stdout

## Goal

`scripts/lib/frontend-layers.test.ts` (run by `pnpm check:ratchets` since P13-0, #5502) passes 28/28 on Windows as on
macOS and Linux, with no assertion weakened or skipped, and `pnpm check:ratchets` and
`pnpm check:frontend --changed origin/goat2` exit 0 on Windows.

## Baseline & Audit Evidence

- Baseline `origin/goat2` `c8b18153751`. Reported by P13-PR3: 7/28 RED on Windows.
- Observed on a Windows lane machine (Node 24.19, `layersPython()` resolves to `py`, Python 3.13.2, because `python3`
  and `python` are Microsoft Store aliases): `node --test scripts/lib/frontend-layers.test.ts` 21 pass, 7 fail.
  - Five regex tests: Python's text stdout writes `\r\n` for `\n` on Windows, so `...\n...` and `^...$` (`mu`) missed.
  - Two `--json` tests: `JSON.parse(stdout + stderr)`. That machine's registered Python 3.13 folder has no `Lib/`, so
    the interpreter prints `Could not find platform independent libraries <prefix>` on stderr on every run (a machine
    fault, out of the repo's reach); any stderr line breaks the parse.
- Inferred from code: `write_allowlist` (`--init`, `--prune`) opened the file without `newline`, so it wrote CRLF on
  Windows; `git()` decoded git output with the locale code page (cp949 or cp1252 without UTF-8 mode), while
  `load_json` reads UTF-8. `measureFrontendLayers` (`scripts/lib/ratchet-lattice.ts`) already reads stdout alone.

## Decisions

- Fix line endings at the source: `scripts/check-frontend-layers.py` reconfigures stdout and stderr to UTF-8 with
  `newline="\n"` (each stream keeps its errors handler), writes the allowlist with `newline="\n"` and decodes git as
  UTF-8. The test regexes stay as they were, so they now also prove LF output on Windows.
- The test parses `--json` from stdout alone, like `pnpm check:ratchets`; messages still assert on stdout plus stderr.
  One assertion added: `--init` writes the allowlist without `\r` (fails on the old checker on Windows).
- Review: Codex `gpt-6.1-terra` xhigh, one round, approved with no findings.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p13-frontend-layers-windows` | P13 Windows hygiene | checker + test + this entry | PR head (2026-12-12) |

## Verification Proofs

On Windows, commit `8e3dff15507` (code) with Node 24.19:

- `node --test scripts/lib/frontend-layers.test.ts`: 28 pass, 0 fail, 0 skipped with `PYTHONUTF8=1`, with
  `PYTHONUTF8=0` (stock Windows, cp949) and with Python 3.10.11 (`PY_PYTHON=3.10`).
- RED: the same file against the old checker (`--test-name-pattern "allowlist freezes"`): 1 fail, "the allowlist is
  written with LF on every OS".
- `pnpm check:ratchets`: exit 0, 49 PASS, 0 FAIL (frontend-layer-violations 0 / 0, frontend-layer-allowlist 1948 / 1948).
- `pnpm check:frontend --changed origin/goat2`: exit 0, 5968 files, 0 new, 0 stale, 0 added.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: macOS and Linux locally (the PR's fast Linux CI runs `pnpm check:ratchets`); an interactive Windows console
run of `pnpm check:frontend`.

## Open Gaps

- The broken Python 3.13 registration on that Windows machine (no `Lib/`) is an owner toolchain fix; the checks no
  longer depend on its stderr being empty.
