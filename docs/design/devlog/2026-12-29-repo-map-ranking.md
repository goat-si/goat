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

In `crates/goat2-repo-map` and the host deny policy:

- **Language families.** Rust; TypeScript, TSX and JavaScript; Swift; Kotlin; Go; Python. No edge
  crosses one, except that Java resolves with Kotlin and Objective-C and C headers with Swift (review
  round). `@interface` and `@protocol` are now outlined. Other keyword-outline languages make no
  references, so nothing links to them.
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
- **Fair cap.** Past 20,000 files: focus files first, then code, tests and Markdown, and within each
  the first file of every folder before any folder's second. The walk visits the whole tree and reads
  each file's metadata once, so files over the size limit take no slot. The walker's own size limit
  was dropped: it read the metadata a second time.
- **Convergence** stops at 1e-6, not 1e-9. Split families converge more slowly (90 rounds against 50;
  53 at 1e-6), and the 8192-token map is identical.
- **Disk cache.** The keep rule is unchanged: a truncated walk keeps every saved entry, so a file the
  cap cut keeps its tags.

### Review round (same day)

The coordinator reviewed `7c096b71933` and reported one P1 and four smaller items. Each got a failing
test first (`467ea58f183`), then the fix (`8ef41058697`):

- **Kotlin member accesses (P1).** The Kotlin grammar has no `navigation_suffix`, so `x.name` counted
  as a plain reference and the container gate dropped real links. Every name after the receiver is now
  a member access. Swift had the same gap for `.name` and `case .name`. The extractor version is 2.
- **Companions** are gated on the enclosing class; all unnamed ones shared one `Companion` container.
- **Focus files** are passed into the walk and survive the cap.
- **Java and Objective-C** resolve with Kotlin and Swift (above).
- **Oversized files** no longer take cap slots or set `scanTruncated`.

Then, asked why `host-core`, `secret-redaction` and `thread-store` had no file in the 8192-token map
and `host-kit` one, although many crates depend on them:

- **Split over definitions.** The map is ordered by single definitions, so a file used through many of
  them fell short with each: `secret-redaction`'s library ranked 129th file and showed nothing. Fixed
  generally: a file's best definition ranks with the whole file (`28785762688`).
- **Generic type names (not fixed).** The headline types are `Store` (6 Rust definitions) and `Host`
  (8), so each gets a share and the common-name penalty, and the `goat2_host_core::` path that tells
  them apart is not read. Their best files rank 883rd and 368th.
- **`host-kit`'s one file** is there for a `starts_with` that collects `.starts_with` calls.
- Measured and rejected: scaling a definition by how many files use it (more noise), a floor on
  rarity (no effect). Gating `x.name` by container together with ignoring private definitions would
  cut the `starts_with` and `write_str` noise, but changes the agreed member-access rule; not applied.

**Host deny policy** (`38bf64a6829`). It canonicalized each protected home twice per walked entry.
The first round measured with a policy that denies nothing and missed it: with the real policy a warm
map had gone from 0.82 s to 1.1 s. Homes are now resolved once per map. No behaviour change, so no new
test; the policy's existing tests cover it.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_repo_map_rank` | repo-map ranking lane | ranking, fair file cap | `38bf64a6829` plus this entry; local only, not pushed (2026-12-29) |

## Verification Proofs

Commits, first round: `14073260284` (failing tests), `e134b0a71d2`, `674130358ba`, `08c673a3efa`,
`7e65253a4be`. Review round: `467ea58f183` (failing tests), `8ef41058697`, `28785762688` (its test
failed before the fix), `38bf64a6829`.

Red first. The four first-round tests failed with the source of `14073260284`, and the standard-name
and literal-keyword assertions before their fixes. The six review tests failed at `467ea58f183`, and
the file-ranking test before `28785762688`.

On `38bf64a6829` (only this entry was committed later), with four build jobs and test threads:

| Command | Result |
|---|---|
| `cargo test -p goat2-repo-map` | 27 unit and 26 integration tests pass |
| `cargo test -p goat2-host-search` | 164 pass, 1 ignored |
| `cargo test -p goat2-host-ports --lib repo_map` | 7 pass |
| `cargo clippy -p goat2-repo-map -p goat2-host-ports --all-targets -- -D warnings` | clean |
| `cargo fmt --check` | clean |
| `cargo test -p goat2-host-mcp-dispatch --lib repo_map` | 4 pass, 2 fail (below) |
| `node scripts/check-discipline.ts 0cfe3c90dca HEAD` | 0 findings |
| `python3 scripts/check-layers.py --manifests` | ok |

The two failures (`repo_map_outside_cwd_enforces_mode_project_and_worker_boundaries`,
`remote_repo_map_supports_project_id_and_abs_path_for_full_peers_only`) also fail with the baseline
repo-map source and deny policy, with the same error at project creation: "A sensitive workspace root
requires an exact host acknowledgement." They predate this work.

Measured on this repository, 8192 tokens, release builds, both on the same tree, seven alternating
rounds on one 18-core Mac, load average 12 to 18. "Host policy" is a temporary example running the
real deny policy of `goat2-host-ports` (three warm maps a run); "no policy" is the crate's example.
The `goat2-repo-map` source of the measured builds is that of `38bf64a6829`.

| Median (range) | Baseline | `38bf64a6829` |
|---|---|---|
| Warm, host policy | 786 ms (761-1031) | 709 ms (683-911) |
| Cold, host policy | 5.71 s (5.29-6.43) | 4.66 s (4.46-5.12) |
| Warm, no policy | 434 ms (418-468) | 492 ms (483-577) |
| Cold, no policy | 5.17 s (4.99-5.36) | 4.16 s (3.91-4.23) |
| Peak memory, no policy | 394 MB | 435 MB |

| | Baseline | `38bf64a6829` |
|---|---|---|
| Crates scanned (of 80) | 55 | 80 |
| `packages/` files scanned | 0 | 3,175 (all 15 packages) |
| Files shown in the map | 191 | 263 |
| Lines naming `NotFound`, `Option`, `from_str`, `from_value`, `Err`, `ErrorKind`, `threadID` | 21 | 0 |
| Lines naming `starts_with`, `write_str`, `push_str` | 3 | 3 |
| Map files of `contracts` / `engine-api` | 14 / 2 | 28 / 6 |
| Map files of `host-kit` / `secret-redaction` | 4 / 0 | 1 / 1 |
| Map files of `thread-store` / `host-core` | 0 / 0 | 0 / 0 |

The map is byte-identical across the seven rounds. On this repository a focused `AGENTS.md`,
`CREDITS.md` and test file are all matched, and `ChangeRequestTerminology.forProvider` is linked from
20 files (none before the member-access fix).

NOT RUN: Windows and Linux runs; CI and `cargo test --workspace`; `pnpm check:ratchets` (no Node
packages installed here); load or flake proofs (not allowed on this Mac); the disk cache on a
truncated tree small enough to be saved; a warm map through a running host.

## Open Gaps

1. `thread-store` and `host-core` do not reach the 8192-token map (generic type names, above). Next,
   if it matters: keep the path qualifier of a Rust reference in extraction.
2. Without the deny policy a warm map is about 60 ms (13%) slower than the baseline and uses about
   40 MB more: the walk lists the whole tree and ranking holds more symbols. Next: a parallel walk.
3. Std method names still collect `x.name` accesses (`starts_with` is `host-kit`'s one file).
4. A whole-repository map here scans no Markdown (the baseline scanned 47 of 2,618 files) and about
   2,400 of 8,700 test files; focusing one keeps it.
5. The host deny policy still checks every ancestor of each folder against the data folder; no cost
   was measurable.
6. The Kotlin grammar misparses at least one object here (its members list as top-level definitions).
   Only its literal-keyword name is handled.
7. The disk cache for this repository is over its size cap and is never written, before and after.
   Next: cap what is saved instead of dropping the whole file.
8. Non-test code grew by about 140 lines, over the target of about 60.
