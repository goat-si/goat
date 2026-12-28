# Repository map ranking

## Goal

`repo.map` shows what matters on a large multi-language repository: no folder is invisible for
sorting last, and names that only look alike do not pull unrelated files to the top. Almost no code
growth and no performance regression.

## Baseline & Audit Evidence

Baseline `0cfe3c90dca` (2026-12-29). The task reported these root causes, verified at `a28ee6ecf02`:

1. The 20,000-file cap was applied in name order, so whole crates and all of `packages/` were never
   read.
2. References matched by bare name across languages: Rust `io::ErrorKind::NotFound` linked to a
   Kotlin `data object NotFound`.
3. The long-compound-name boost also hit standard names (`NotFound`, `from_str`, `from_value`).
4. A name with several definers gave each of them the full weight.

Observed on the baseline: 55 of 80 crates and no file of `packages/` scanned.

## Decisions

In `crates/goat2-repo-map/src/rank.rs` and `walk.rs`:

- **Language families.** Rust; TypeScript, TSX and JavaScript; Swift; Kotlin; Go; Python. No edge
  crosses one. Keyword-outline languages make no references, so nothing links to them now.
- **Members.** A member of an impl, class, trait, protocol and so on takes plain references only from
  files that name or declare that container. `x.name` still reaches every definition at a tenth.
- **Split weight.** A reference splits its weight over the definers it can mean: the top-level
  definitions plus the members of the containers the file names.
- **The "more than five definers" penalty stays.** The plan was to drop it as redundant with the
  split. Measured, it is not: split by family, script variables (`args`, `value`) counted as nearly
  unique and reached the top dozen files. It and the 50-file cutoff count definers of every family.
- **Standard names** (`Copy`, `ErrorKind`, `Send`, `URL`, `setTimeout`, `clearTimeout`) weigh a
  tenth. After the rules above `ErrorKind`, `setTimeout` and `Copy` were still in the top dozen
  files; `URL` and `Send` collide the same way, further down.
- **Literal keywords are never names.** The Kotlin grammar reads `null`, `true` and `false` as
  identifiers and misparses one object here as named `null`. Splitting by family moved that file
  from 320th to 2nd.
- **Fair cap.** Past 20,000 files: code before tests before Markdown, and within each the first file
  of every folder before any folder's second. The walk now visits the whole tree, and reads metadata
  only for the files it keeps, through the walker's entry (free on Windows). The walker's own size
  limit was dropped: it read the metadata a second time.
- **Convergence** stops at 1e-6, not 1e-9. Split families converge more slowly (90 rounds against 50;
  53 at 1e-6), and the 8192-token map is identical.
- **Disk cache.** The keep rule is unchanged: a truncated walk keeps every saved entry, so a file the
  cap cut keeps its tags.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_repo_map_rank` | repo-map ranking lane | ranking, fair file cap | `7e65253a4be` plus this entry; local only, not pushed (2026-12-29) |

## Verification Proofs

Commits: `14073260284` (failing tests), `e134b0a71d2`, `674130358ba`, `08c673a3efa`, `7e65253a4be`.

Red first. With the source of `14073260284`, `cargo test -p goat2-repo-map --no-fail-fast` failed the
four new tests (families, member gating, split weight, fair cap) and passed the rest. The two later
assertions (standard names, literal keywords) each failed before their fix.

On `7e65253a4be` (only this entry was committed later), with four build jobs and test threads:

| Command | Result |
|---|---|
| `cargo test -p goat2-repo-map` | 25 unit and 21 integration tests pass |
| `cargo test -p goat2-host-search` | 164 pass, 1 ignored |
| `cargo clippy -p goat2-repo-map --all-targets -- -D warnings` | clean |
| `cargo fmt --check` | clean |
| `cargo test -p goat2-host-mcp-dispatch --lib repo_map` | 4 pass, 2 fail (below) |
| `node scripts/check-discipline.ts 0cfe3c90dca HEAD` | 0 findings |
| `python3 scripts/check-layers.py --manifests` | ok |

The two failures (`repo_map_outside_cwd_enforces_mode_project_and_worker_boundaries`,
`remote_repo_map_supports_project_id_and_abs_path_for_full_peers_only`) also fail with the baseline
repo-map source, with the same error at project creation: "A sensitive workspace root requires an
exact host acknowledgement." They predate this work.

Measured with the release example on this repository, 8192 tokens, both builds on the same tree,
seven alternating runs each on one 18-core Mac, load average 5 to 8:

| | Baseline | `7e65253a4be` |
|---|---|---|
| Cold, median (range) | 5.82 s (5.25-6.75) | 4.45 s (4.02-5.22) |
| Warm, median (range) | 447 ms (416-512) | 503 ms (473-721) |
| Peak memory, median | 396 MB | 447 MB |
| Files scanned | 19,986 | 19,980 |
| Crates scanned (of 80) | 55 | 80 |
| `packages/` files scanned | 0 | 3,175 (all 15 packages) |
| Map lines for `NotFound`, `Option`, `from_str`, `from_value`, `Err`, `ErrorKind`, `threadID` | 21 | 1 (`ErrorKind`) |
| Best file rank in `goat2-contracts` / `engine-api` / `host-kit` | 11 / 12 / 29 | 4 / 31 / 164 |
| Best file rank in `goat2-secret-redaction` / `thread-store` | not scanned | 129 / 365 |

The map is byte-identical across the seven runs.

NOT RUN: Windows and Linux runs; an independent review; CI and `cargo test --workspace`;
`pnpm check:ratchets` (no Node packages installed here); load or flake proofs (not allowed on this
Mac); the disk cache on a truncated tree small enough to be saved.

## Open Gaps

1. Warm maps are about 55 ms (12%) slower here and use about 50 MB more. Listing the whole tree to
   share the cap costs about 35 ms in the walk and the extra symbols about 20 ms in ranking (timed in
   instrumented intermediate builds). Cold is faster, probably because the kept files differ
   (inferred). Next, if it matters: a parallel walk.
2. A whole-repository map here now scans no Markdown (the baseline scanned 47 of 2,618 files) and
   about 2,400 of 8,700 test files. Focusing one that was cut reports it unmatched; narrow `path`.
3. `goat2-secret-redaction` and `goat2-thread-store` are scanned but do not reach the 8192-token map.
   `goat2-host-kit` shows one file (the baseline showed four). `redact_text` is defined in ten files,
   so the split and the five-file penalty both apply to it.
4. Keyword-outline languages (Java, C, C++, Objective-C) are no longer reached from Kotlin or Swift.
5. The Kotlin grammar misparses at least one object here (its members list as top-level definitions).
   Only its literal-keyword name is handled.
6. The disk cache for this repository is over its size cap and is never written, before and after.
   Next: cap what is saved instead of dropping the whole file.
