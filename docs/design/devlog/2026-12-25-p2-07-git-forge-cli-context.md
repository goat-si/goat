# P2-07: git context, PR diff batches, build artifacts, 1Password discovery and offline CLI

## Goal

Read-only git context through the existing file read, forge detail through `goat2 pr`, and two CLI
commands that work with no host running.

- `git://status`, `git://show/<rev>:<path>` and `git://diff/<base>..<head>` read like files.
- A pull request with many or huge files lists at once. Large patches load later, several per call.
- The build artifacts of a pull request can be listed, and one archive's contents looked at.
- A person can list 1Password items as references. No secret value is read.
- `goat2 usage receipt` and `goat2 schema` work offline.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `15405f31be2b721be44ce001917496757e7b1555` (2026-12-25). Spec: `docs/prd/2026-12-25-roadmap/P2.md`, P2-07.
Everything below was read at that commit.

- Client file reads end in `read_with_scope` (`crates/goat2-host-assets/src/files/file_io/read_file.rs`). The agent tool
  `workspace.read` resolves the path in `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/workspace_files.rs` first, so a `git://`
  path ends as `not_found` there.
- `crates/goat2-host-assets/src/files/ignore_rules.rs` has the hardened git runner: 10 s, 16 MiB, no hooks, no pager, no lazy fetch.
- The GitHub diff frame answers `PayloadTooLarge` when a single file's patch is over about 1 MiB
  (`native/providers/github/diff_frame.rs`), so one huge file blocks the whole page.
- `crates/goat2-host-assets/src/files/archive.rs` already inspects ZIP bytes with limits on entries, size, ratio, depth and paths.
- `op item list` prints extra fields such as user names (`additional_information`), which must not be passed on.
- The usage ledger's public open call writes bookkeeping rows. Its read-only reader is private and reads only a cached snapshot.
- `crates/goat2-contracts/src/codegen.rs` renders schemas and TypeScript from compiled types, through a temp folder for TypeScript.

## Decisions

- Origin coordinator, 2026-12-25, round 1: small additive edits are approved outside the lane's crates, in
  `goat2-host-ports/src/forge/ws/pr_reads.rs`, `goat2-host-mcp-dispatch/src/core/mcp_ops/workspace_files.rs` and a separate new file in
  `goat2-host-engines/src/providers/usage_ledger/` (plus its one `mod` line).
- Origin coordinator, 2026-12-25, round 2: `crates/goat2-host/tests/forge_wiring.rs` may be edited so the new fields compile. Read-only
  `goat2 pr files` and `goat2 pr artifacts` are added so the forge features have a real caller.
- The `cxc` program is not installed, so this entry records the phases. `goat2-host-core/src` stays unchanged.
- `.env` and other secret files are refused in git URIs although the file viewer can open an `.env` of the workspace. History holds old
  secrets that nobody expects to show up in a diff.

## Plan

Loop shape: satisfy a written spec, one cycle. Trigger: lane brief P2-07. Verifiers are the commands under Verification Proofs. Work
stops when all pass and the code review has no P0 or P1. Outcomes: done, or blocked with the reason. A change to a listed decision
goes back to the plan.

Non-goals: `github/list.rs`, `doctor` subcommands, browser checks from the same roadmap item, UI, new client frames, writes to git,
the forge or 1Password.

### 1. Git URIs (`goat2-host-assets/src/files/file_io/git_uri.rs`, new)

- `read_with_scope` and the MCP hook call `git_uri::read(cwd, uri, range, internal, budget)`. Errors are a type of its own in the new
  file, because `file_io.rs` is at 992 lines. The mapping into `FileFailure` uses existing variants.
- Host data. The MCP hook applies `private_data(..).contains` to the canonical root, and for show also to root plus path. The reader checks
  `InternalGuard` on the canonical root, on root plus path for show, on both sides of every diff entry and on every status row. A root that
  is `worktrees/` or `worktrees/<project>` itself is refused.
- Secrets. `is_secret_path_strict` is asked about the absolute root and about absolute root plus path, because it ignores home folders for
  relative paths.
- Grammar: at most 4096 bytes, no NUL, control character or backslash. A revision is 1 to 256 of `[A-Za-z0-9._/~^-]`, starts with a
  letter or digit and has no `..`. A path has plain names only: no empty, `.`, `..` or `.git` part.
- A revision is resolved once with `rev-parse --verify --quiet <rev>^{commit}`. Every later command gets only the hex id. Replace refs
  are off. Everything is limited to the workspace folder, also when it is a subfolder of the repository.
- show: `ls-tree` with literal pathspecs finds the entry. Folders, links and submodules are refused, a blob over 16 MiB is `too_large`,
  then `cat-file blob` (no filters or text conversion).
- diff, in two steps. First `diff-tree -r -z -M --name-status --relative` lists the entries, and Rust classifies the old and new path of
  each. Then `diff-tree -r -p -M --no-ext-diff --no-textconv --relative <a> <b> -- . ':(exclude,literal)<path>'...` prints the patch, without
  global literal pathspecs. More than 200 exclusions, or output over 16 MiB, is `too_large`. The text starts with the two full
  commit ids, so a reader can page an address that stays the same, and then says how many files are left out.
- status: text from the existing `git_status`, which never runs repository filters.
- Bytes go to an unlinked temp file and through the existing `read_whole` / `read_page`, so paging, decoding and frame limits are the
  same as for files. `version` is always absent, so nothing can be saved to a URI.

### 2. PR diff batches and build artifacts (`goat2-contracts`, `goat2-host-forge`, `goat2-host-ports`, `goat2-host-cli`)

- `PullRequestDiff` gains optional `patchesDeferred` (list files) and `paths` (1 to 20, needs `cursor`, excludes `path`, `commit` and
  `revision`). `mergeProof` with either one is refused, because a deferred page cannot be scanned completely.
- `PullRequestDiffResult` gains optional `patchesDeferred`, `files` (path, previous path, change type, additions, deletions,
  `patchDeferred`) and `patchesCursor`.
- `PrReadParams` moves to its own file, because `forge/mod.rs` has 999 lines, and gains `DiffBatch` and `BuildArtifacts`. The existing
  `Diff` and `WorkflowRuns` reads, their cursors and recorded fixtures stay untouched. Both variants are added to the two `matches!` lists
  in `read_flight.rs` and to `pr_read_decode.rs`, `wire.rs` and the other backends, with a test over the scoped path.
- Listing: 100 rows of the files API per call. A patch is inline up to 48 KiB and 256 KiB per page, otherwise deferred.
  `patchesCursor` holds the page and both commit ids, under its own prefix.
- `paths`: reads the same files API page again and returns those rows' patches, so large pull requests do not depend on the compare
  endpoint's limits. A row for which GitHub gives no patch, or that does not fit the frame, comes back in `omittedFileStats` with the
  `revision` for the existing single-file `path` read.
- Head moved: the commit ids are read before and after every page and compared with the cursor. A difference answers a precondition error
  that says the pull request changed, never a transport error.
- Providers without the batch answer `ForgeError::Unavailable`. Only that value, seen before it becomes a host error, falls back to the
  normal diff for `patchesDeferred`. Missing sign-in and forbidden stay errors. `paths` has no fallback.
- `PullRequestWorkflowRuns` gains one optional `artifacts` query (`artifactId`, `entry`), and the result gains `artifacts` and
  `artifact`. No new frame, so frame parity stays 0.
- Artifact list: up to 10 runs whose head commit and repository match the pull request, 50 artifacts each.
- Artifact view: the artifact's run must match the pull request's head. Expired ones are refused. Download cap 20 MiB within the existing
  15 s limit, only from the storage hosts `ci_log.rs` allows, without credentials or redirects. The end record's entry count is checked
  before the ZIP is parsed, and ZIP64 is refused. Then `inspect_zip_bytes` checks it in memory. The entry list stops at 500 entries or
  128 KiB. One text entry (256 KiB) passes the shared secret redaction. Errors are fixed sentences without entry names or the signed URL.
- `goat2 pr files <url|owner/repo#n> [--patch <path>]... [--cursor <cursor>]` and `goat2 pr artifacts <pr> [--id <n> [--entry <path>]]`
  send the existing frames from the current folder, which must be a workspace the host knows.

### 3. 1Password discovery (`goat2-host-secrets/src/one_password_items.rs`, new, and `goat2 secret discover`)

- Runs `op item list --account=... [--vault=...] --format=json` through the bounded runner and read gate, for an account already set up in
  Settings, with an explicit 8 MiB output cap. It never runs `op read` or `op item get`.
- Keeps id, title, category, vault and update time. Everything else is dropped, titles are cleaned, cut and redacted, and at most 1000
  items are returned, with a flag when there were more.
- Each item gets a suggested variable name and, where the category has a standard field, an `op://` reference with `botCanRead: false`.
  Nothing is stored: a person adds a reference to a project. The spec says "import", so this difference is listed under Open Gaps.
- Errors are fixed sentences and do not use `into_read_failure`, which carries text from `op`.
- Titles are private, so the command needs a person's terminal and no GOAT thread marker. `--json` is allowed there, so the terminal check
  is called with `json = false`.

### 4. Offline CLI (`goat2-host-cli`, new file in `goat2-host-engines/src/providers/usage_ledger/`)

- `goat2 usage receipt [--window ...] [--json]` opens the stored ledger read-only in one read transaction. It never scans provider logs,
  changes the ledger's contents or contacts the network. SQLite may leave empty `-wal` and `-shm` files beside the database. No ledger,
  another schema version and a folder where SQLite cannot open it each have a clear error.
- The receipt has the window, totals, per provider and per model rows, event count, a SHA-256 of the counted events and a SHA-256 of the
  receipt. Cost is whole micro-dollars so the digest survives a JSON round trip. It holds no session ids or paths.
- Output redaction can match digit runs inside a digest. The receipt therefore has its own output path. Model
  names are redacted before the digest is computed, and every other field is a number, a fixed name or a digest.
- `goat2 usage receipt --verify <file>` recomputes the receipt digest and ignores the CLI's `status` field. It shows that a receipt was not
  changed by accident. The output says that it is no signature and that it does not compare the receipt with the ledger.
- `goat2 schema [--list] [<Name>...] [--format json|typescript]` prints from compiled contracts through `render_json_schemas` and
  `render_typescript` only, because `render_all` needs a source checkout. The TypeScript temp folder is created exclusively with private
  permissions. Binary size before and after is measured and recorded.

### Field chain for the new wire fields

Creation: `ClientFrame`, `closed_pr_diff`, `closed_pr_workflow_runs`, `goat2 pr`. Serialization: serde and the generated files.
Consumers: `goat2-host-ports` `pr_reads.rs`, `ForgeHost`, `read_flight.rs`, `wire.rs`, `pr_read_decode.rs`, the CLI output. Web and mobile
clients: N/A in this lane. Older hosts refuse unknown fields, so a capability marker in `goat2-host-ws` is needed before those clients
send them.

### Tests written first

- Git URIs: traversal, NUL, flag-like revisions, links, folders, size, subfolder scope, paging, a root above the data folder, both
  `worktrees/` levels, a changed secret, renames into and out of a secret name, and repository-configured programs that must not run.
- Diffs: huge patch, foreign cursor, batch, moved head, missing patch, merge proof refusal, fallback, sign-in errors that must not fall back.
- Artifacts: foreign run, expired, oversized, ZIP64, unsafe ZIP, foreign storage host, secret in a text entry.
- 1Password: extra fields, secret-like titles, too many items, `op` error text, terminal check with and without `--json`.
- Receipts: missing ledger, unchanged ledger contents, tampered receipt, and the digest `b9db6196710516964c43...` that redaction would alter.
- Schemas: equal to the committed files.

### Audit record

Round 1, independent Opus 5.6 (high): GO-WITH-FIXES, 5 blockers, 17 findings. All were accepted and are folded in above.

Round 2, same reviewer: GO-WITH-FIXES, 0 blockers. All 17 are closed. Six smaller points were accepted as build rules:

- Every git entry is checked with the confined guard purpose (`is_blocked_resolved`), and managed worktrees are refused from a root
  outside them.
- When either side of a rename is refused, both sides are excluded and the pair counts as left out.
- The patch command passes `--no-literal-pathspecs` and drops inherited pathspec variables. Exclusions are built from raw bytes.
- The receipt path calls no general redaction, and `--verify` never prints text from the supplied file.
- Cursors are base64url, so output redaction cannot alter a commit id. A test passes a printed cursor back.
- `goat2 pr` waits longer than the usual 30 s.

### Code review record

Round 1, fresh independent Opus 5.6 (high), on `c9f75ba146e0`: FAIL, 0 P0 and 1 P1. No security or data exposure finding.

- P1: `args/domains.rs` did not import two helpers, so the CLI crate did not compile. Fixed.
- P2: a normal archive over the inspector's limits was called damaged. It now has its own sentence.
- P2: `goat2 pr files` did not print the small patches that came with the list. It does now.
- P3, all accepted: diff text names its commit ids, a cut text loses its last partial line before redaction, the ZIP end record check
  covers what the ZIP reader searches, neutral wording when the forge state changed, real sign-in errors for artifacts, a list with an
  unreadable row is not complete, and pull request addresses with a fragment parse.
- Three tests were made stricter: status on a changed file, a moved base commit, and the argument check of `workspace.read`.

Round 2, same reviewer, on `a2f14ae59698` after merging `origin/goat2` at `96b9f6ce2ad3`: FAIL, 0 P0 and 1 P1. All ten round 1 findings are
closed. No security or data exposure finding. Every point was accepted and fixed in `7fe901d44ca5`:

- P1: moving `FileFailure` to its own file removed an import that `create_dir.rs` used, so the assets crate did not compile.
- P2: two receipt tests did not fit the merged base (new `UsageEvent` fields, and redaction now leaves whole hex digests alone).
- P3: a long cut text without spaces keeps all but its last 4 KiB, and the events digest covers the two cache write lifetimes.

The review rules allow two rounds, so the round 2 fixes were checked by the compiler and the tests below, and by no third review.

The merge brought a new ledger column without a new schema version. The receipt reads a ledger that lacks it through a temporary view, so
nothing stored changes. A test drops the column and compares the two receipts.

Found before the review: the GitHub driver did not route `pr.diff_batch` and `pr.build_artifacts`. The provider tests call through that route.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `goat/5a8ecb80` | all of the above | one commit on `goat2` at `1636d966ec1d`, handed over as a git bundle because the machine may not push (403) |

The owner approved squashing the branch into that commit. The commit ids in the review record are from before the squash and are not on `goat2`.

## Verification Proofs

Baseline: `cargo check --tests` for the five lane crates passed at the baseline commit. The git address and contract tests failed
before the code was written.

Run on Linux on the single squashed commit on top of `goat2` at `1636d966ec1d`. Only the devlog changed after these runs. Cargo ran with one job.

- `cargo check -p goat2-host --all-targets`: passed.
- `cargo test --lib` for `goat2-host-cli`, `goat2-host-forge`, `goat2-host-assets`, `goat2-host-secrets`, `goat2-host-ports` and `goat2-host-mcp-dispatch`: 3,375 passed, 0 failed, 3 ignored.
- `cargo test -p goat2-contracts --test generated --test forge_pr`: 23 passed, 0 failed. The generated files match the Rust types.
- `cargo test -p goat2-host-engines --lib usage_ledger`: 116 passed, 0 failed.
- `cargo test -p goat2-host --test forge_wiring --test mcp_workspace`: 86 passed, 0 failed. The test build needed `LIBRARY_PATH` set to the GCC 13 folder on that machine.
- `cargo clippy --no-deps --all-targets -- -D warnings` for the six crates above, `goat2-contracts` and `goat2-host-engines`: clean.
- `cargo fmt --all -- --check`, `pnpm check:ratchets`, `pnpm check:parity`, `node scripts/check-discipline.ts` and `python3 scripts/check-layers.py --manifests`: passed. No ratchet cap was raised and `goat2-host-core/src` is unchanged.

Run before the squash, on the same change on top of `goat2` at `96b9f6ce2ad3`:

- All `goat2-contracts` tests, as part of 4,410 passed, 0 failed, 3 ignored in seven crates.
- `pnpm -r typecheck`: passed.
- The built `goat2` program with an empty data folder: `schema`, `usage receipt` and `--verify` answered without a host and created nothing.
- Two independent code reviews. Round 1 found one P1 and round 2 found one P1, both compile errors, and both are fixed. The round 2 fixes were checked by the runs above and had no third review.

NOT RUN:

- Live GitHub reads, real artifact downloads and the real 1Password program. Tests use recorded or synthetic answers.
- macOS and Windows builds, and the full workspace test suite.
- The size of the `goat2` program before and after `goat2 schema`.
- A build on top of the `goat2` commits after `1636d966ec1d`.

## Open Gaps

- The `workspace.read` tool description in `goat2-host-mcp-catalog` does not mention `git://` yet, and no UI offers it.
- Web and mobile clients do not use the batch or artifact fields yet, and the host does not advertise them. `check:parity` asks for a client
  change or a reason, so a commit message carries a `Parity-Waiver: wire-frames` line. No frame was added.
- 1Password items are discovered as references. Saving them in bulk to a project is not part of this lane.
