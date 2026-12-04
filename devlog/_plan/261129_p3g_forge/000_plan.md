# 000 — P3-G ships forge operations without exposing credentials

GOAT 2 has PR summary/panel types but no forge service, command path or working PR surface. This
unit adds one lazy machine-wide Node helper running the pinned v1 drivers behind a Rust host that
owns admission, credentials, caching, thread links and person approval. A user can commit, push,
create and inspect a PR from its worktree; an agent gets the same read/write boundary without ever
receiving the token. Evidence is in [001 source evidence](001_source_evidence.md),
[002 candidate review](002_preloop_candidate_review.md), [003 threat model](003_threat_model.md)
and the [004 operation matrix](004_operation_matrix.md).
The independent A1 synthesis is [005](005_audit_r1_synthesis.md).
The A2 synthesis is [006](006_audit_r2_synthesis.md).
The A3/replan synthesis is [007](007_audit_r3_synthesis.md).
The A4 synthesis is [008](008_audit_r4_synthesis.md).
The A5 synthesis is [009](009_audit_r5_synthesis.md).

Reader: the P3-G integrator, lane C/E/V/G reviewers and the owner running the live checklist. They
already know the lane brief; after reading they decide whether a slice is in scope and what proves it.

## Loop-spec

- **Archetype / trigger:** satisfy-spec HOTL, started by the P3-G lane dispatch and continued under
  cxc-loop. Each work-phase is a full PABCD cycle; dependent slices land in order.
- **Goal:** implement the Part 3 forge + PR + commit/push behavior on `goat2_forge`, using real v1
  provider code and fake/mock verification before credentialed owner acceptance.
- **Non-goals / execution limits:** no webhook or mobile PR work; no second diff renderer; no
  generic stage-4 token-substitution service; P3-D owns renderer/worker semantics, with only its
  accepted review-seam/DiffPanel/PrDiffSource edits made here under P3-D review; no P3-V/G edits; no
  live GitHub claim from this token-free host; no ad-hoc worktree, toolchain edit or other lane's
  branch operation. `structure/` and PRD changes stay with the owner.
- **Verifier:** receipt-wrapped focused Rust/Node tests, affected clippy/test and TS typecheck/build,
  generated-contract/lift drift checks, fake-forge parity and negative security cases, then a fresh
  exact-head independent Terra review before relay-backed delivery. Existing baseline probes are
  listed below; each later P revalidates its doc and verifier against the landed tree.
- **Stop condition:** DONE only when all goalplan criteria have fresh evidence and the complete local
  lane is reviewed/pushed. NOOP requires evidence the behavior already exists. BLOCKED/NEEDS_HUMAN
  require a real repeated impasse/decision; UNSAFE and BUDGET_EXHAUSTED follow their stated meanings.
- **Memory artifact:** this external unit, the bound goalplan/ledger and cxc receipts under the
  project state root. Live validation instructions are `docs/FORGE_LIVE_CHECKS.md`.
- **Expected terminal outcomes:** DONE with local implementation verified and live checks explicitly
  assigned, or a truthful unresolved outcome naming the missing authority/evidence.
- **Escalation:** main owns planning/integration/review decisions and merges. Terra children receive
  disjoint implementation/research/test/review packets. Provider/transport failures are reconciled
  before retry; material design/ownership/secret changes go to the relevant lane or lane G. New work
  requires a P amendment, not mid-B scope growth.
- **Resources / write scope:** none stated; host limits apply. Writes are this GOAT-managed worktree,
  its external cxc state and authorized scratch. Commit/push through the configured relay is granted
  by the lane brief; goat2 itself is never forced.

## Baseline and constraints

The starting head is `03ec380d014c10fa2da05f8473ae1e3039e6bfe4` on the P3-V stack. The relay
probe pushed and deleted `goat2_forge-relay-probe-03ec380d`; a final `ls-remote` returned no row.
Disk preflight passes with kache 2.4.0. Before this unit there is no host forge module or
`apps/forge-helper`; existing contracts stop at `PullRequestSummary` and panel kinds.

The owner fixed the helper location and lifecycle in the PRD and in origin/goat2 commit
`aee4689e509827175233e3a08c2a216bc1f05b4e`, verified with `git show`: one
`apps/forge-helper` per machine, lazy start, crash restart, own process group at nice +10, tokens
only in individual requests and never in its inherited environment. P3-V accepted P3-G's narrow
credential adapter and will review it. P3-G must rebase onto the landed P3-V squash before merging.
For rev-7 the lane was replanted onto origin/goat2 `5675f372c59a0adce025bbe0bb727b0274cbc47d`,
which includes the P3-V squash `8efe5e13832` and structure commit `aee4689e`. The candidate was
stashed/restored; the lib.rs conflict keeps both files and forge modules. Future reviews still
verify the current integration head rather than relying on this historical SHA.

## Architecture decisions and architect dispositions

Architect handle: `node:delegated-task:command%3Amcp%3Af195426d-4cee-4594-ac19-72193fd6bfd1%3Adelegate-task%3Ap3g-architect-roadmap-1`;
proposal `b6c71bbc-03dc-4c4c-a6c9-ce7cb6c13d23`. Main dispositions:

| ID | Decision | Disposition |
|---|---|---|
| P3G-01 | Real v1 drivers, one instance per helper lifetime | **Accepted with location amendment.** Server-only v1 files live under `apps/forge-helper/v1/`; existing contracts/shared/shared-definition files under `apps/web/src/v1/` are bridged, not duplicated. Helper host adapters live in `apps/forge-helper/src/host/`. |
| P3G-02 | Node Vite SSR bundle with matching exact aliases | **Accepted.** Fail unresolved imports and smoke the packaged artifact. Use pinned/existing dependency versions and review the lockfile. |
| P3G-03 | Multiplexed versioned JSONL with cancellation and supervision | **Accepted with exact size amendment.** WP1 counts UTF-8 bytes. WP4's outer request/response cap is 64 MiB each; raw body/list/diff limits are 4,000,000/8,000,000/10,000,000 bytes, and MCP clips after read to 256 KiB with omission metadata. |
| P3G-04 | Rust owns leases, caching, flights and invalidation | **Accepted.** Keys include execution context, normalized authority/repository, operation/query/head and an opaque namespace for configured, environment and CLI credential accounts plus generation/fingerprint. No raw token enters a key or log. 004 assigns every operation and TTL. |
| P3G-05 | Request-scoped provider credentials, including glab | **Accepted.** P3-V's reply defines separate store directory, atomic token/host/generation envelope, request-time ReferenceReader and SecretValue/redaction behavior. |
| P3G-06 | Additive contracts, WS and MCP through one service | **Accepted with owner scope.** Lane C/E review contracts/host. WP3 uses only an explicit fake backend; production Inner.forge is unavailable until WP4. One-shot MCP reads never poll. Outside MCP PR writes are deferred to Part 10 with fixed capability_denied; local UI and agent-thread writes are complete. |
| P3G-07 | Git phases, targeted refresh and uncertain-write reconciliation | **Accepted.** Toolbar push refreshes from its confirmed result; agent turns use terminal run/checkpoint signals like v1. No claim of arbitrary mid-turn shell-push detection. |
| P3G-08 | Durable links/watches and bound dock decisions | **Accepted with W1-W4.** Explicit/automatic watches may run headlessly. Both commit variants share one verified fold transition; bounded derived cancellation parts precede the committed thread line. Replay reconstructs or resets. Approval/consumption/dispatch facts live only in thread log/fold. |
| P3G-09 | Lift v1 UI and reuse P3-D Code rendering | **Accepted with guide detail.** Guide generation uses a contract-marked normal host worker with View log/Cancel/usage. Only drivers that enforce read-only sandbox + never-approve are eligible; Codex must prove its transport mapping, others refuse until implemented. P3-D receives diff/path/file data from P3-G. |

Alternatives rejected: rewriting seven providers in Rust loses v1 edge behavior; putting forge in
engine-helper mixes per-thread sessions with machine-wide quotas; copying contracts/shared into a
second tree creates drift; ambient token environments or automatic write retries violate the lane.

## Dependency-ordered work-phase map

| WP | Doc | Independently verifiable slice | Depends on |
|----|-----|--------------------------------|------------|
| wp0-roadmap | this file + 001-009 | Complete source/threat/operation model and diff-level roadmap, architect reflection and independent doc audit | none |
| wp1-fake-read | [010](010_phase1.md) | Actual Rust→JSONL→fake-helper PR read with lifecycle, lease, TTL and coalescing tests | wp0 |
| wp2-v1-providers | [020](020_phase2.md) | Real pinned provider bundle, host adapter and credential boundary proven against local mocks | wp1 |
| wp3-host-wire | [030](030_phase3.md) | Additive summary-read contracts, durable links/watches, host events and one-shot MCP read | wp1; coordinates A/C/E |
| wp4-git-flow | [040](040_phase4.md) + [004](004_operation_matrix.md) | Every remaining read/write operation plus commit/push/create and targeted refresh | wp2 + wp3 + P5-P landed Projects head (cxc decision) |
| wp5-pr-surfaces | [050](050_phase5.md) | Git controls, PR chip/list/four tabs/settings and dock-gated actions | wp4 + accepted P3-D Code seam decision |
| wp6-final | [060](060_phase6.md) | Full relevant local/cross-platform evidence, provenance, final review and owner handoff | wp2 + wp5 |

No stacked PR is opened from this token-free host. The lane uses reviewed commits and the owner's
squash-merge script; a phase that grows beyond one reviewable change is split by a P amendment.

WP3 deliberately uses an explicit fake backend and leaves production Inner.forge unavailable. Its
registered cxc dependency on WP1 is therefore correct and remains immutable. WP4 depends on both
WP2 and WP3, enables the real detail/read path and only then advertises real watches.

## Acceptance criteria and activation

1. **Fake vertical:** no open/admitted lease means zero backend calls; a real stdio read returns the
   seeded PR; concurrent equal reads make one call; expiry, close-during-read, malformed frames,
   crash and shutdown have observable results.
2. **Real providers/credentials:** the packaged helper loads the real registry; local mock GitHub
   and fake glab exercises succeed/fail without external network. Canary, wrong-origin, concurrent
  account, rotation and disconnect cases prove value and generation isolation. Environment and CLI
  identities include host/account/fingerprint; an external change invalidates when next resolved.
3. **Git and writes:** local repositories cover commit/push/create, existing PR, fork/pushRemote,
   hook/failure and partial success. Confirmed push schedules one targeted refresh; ambiguous writes
   become unknown and are read back, never resent.
4. **UI/MCP/authorization:** all read tabs/list/chip/settings use host contracts; MCP reads obey the
   256 KiB budget. Missing/mismatched/replayed/declined dock decisions make zero writes. Code uses
   P3-D and hidden surfaces make zero calls. Every MCP write also passes the v1 active-run,
   non-plan/writable-credential gate; outside writes return the owner-approved Part 10 refusal before
   reservation, dock/log or provider effects.
5. **Delivery:** all affected gates and fresh exact-head reviews pass; provenance and live-check
   handoff are current. Live GitHub/GitLab/Dev checks remain explicitly NOT RUN on pen-linux.

## Verification grounding at roadmap time

- `node --test test/*.test.ts` from `apps/forge-helper`: ran exit 0, 9/9; the glob directly reads
  `apps/forge-helper/test/*.test.ts`, which imports the candidate helper sources.
- `./node_modules/.bin/tsc -p tsconfig.json` from `apps/forge-helper`: ran exit 0; that config's
  `include: ["src","test"]` reads the helper change target.
- `cargo test -p goat2-host --lib forge::tests` from the worktree: ran exit 0, 12/12; the explicit
  test name reads `crates/goat2-host/src/forge/{mod,tests}.rs` through `lib.rs`.
- Future package build/WS/UI commands are not claimed as current checks. Each phase adds and runs its
  verifier during C; a missing script or a config that does not include the changed path is a failure,
  not a vacuous pass.

## Enforcement and bypass record

The durable control is host-side admission/authorization plus process/credential boundaries (C4,
executed by goat2-host and its tests). Known bypasses are direct use of git/gh outside GOAT and a
same-user malicious process; the threat model states these limits. UI hiding and MCP schemas are
early warnings, not the final authorization layer. Independent review and cxc receipts are evidence
layers; wording has not been downgraded to call them a sandbox or a live security certification.

## Consultation reflection and cycle log

Rev-1.1 reflection was MISALIGNED; its seven gaps were folded into rev-2. Rev-2 reflection found
checkpoint compatibility, watch-test-source and decision/log recovery gaps; rev-3 keeps old
compacted checkpoints valid, adds an explicit fake watch snapshot, separates summary/detail and
defines restart reconciliation. The same architect re-reads rev-3 before P→A. Each later P quotes
the previous D here and records stale-check amendments before B.

**Rev-3 architect reflection: ALIGNED.** The same architect verified the unchanged checkpoint keys,
controlled watch snapshot, additive detail read, identity-before-cache rule and decision/log restart
reconciliation, and found no further material architecture gaps. This is consultation, not the
independent A audit or implementation proof. Independent A now reviews the same rev-3 documents.

Independent A1 returned FAIL with nine High and two Medium findings. All are accepted and synthesized
in 005. Rev-4 moves decision authority into goat.jsonl, adds UI/MCP approval continuation, real guide
generation, atomic watch wake recovery, automatic-watch creation, complete PR Code operations and the
exact phase/consumer corrections. Same-architect reflection and same-reviewer re-audit are required.

Rev-4.1 architect reflection was MISALIGNED on continuation dedupe, external-caller branching,
driver-enforced guide safety and WP3's producer dependency. Rev-4.2 repairs all four as detailed in
005 without rewriting immutable cxc dependencies. The same architect reflects before A resumes.

Rev-4.2 found that outside clients cannot use an origin-agent continuation. Rev-4.3 requires an
authorized PR-linked `targetThreadId` for outside dock actions, with idempotent client continuation/
result reads after approval and restart, and no invented agent wake.

Rev-4.3 found generic MCP reservation mismatch/replay. Rev-4.4 adds an action-specific reservation
path that strips only decisionId for canonical comparison, reauthorizes every outside retry and uses
the durable action fold to select pending/execute/replay/unknown instead of generic result replay.

Independent A2 returned FAIL with four High/two Medium new findings, accepted in 006. Rev-5 disables
guide MCP at transport and host grant layers, implements the owner's outside-client Part 10 refusal,
branches approval by persisted UserPanel/AgentThread origin, gates WP4 on P5-P's landed head, propagates
wake cancellations to web consumers and adds chunked atomic progress under the 64 KiB event cap.
Same-architect reflection precedes same-reviewer A3.

Rev-5 reflection found PR-hidden cancellation delivery and raw/encoded batch mismatch. Rev-6 delivers
cancelled wake ids on ordinary thread-subscription log lines and bounds progress at 10,000,000 raw
bytes / 64 MiB encoded, including worst-case escaping tests.

**Rev-6 architect reflection: ALIGNED.** Cancellation on thread-log lines works with PR hidden and
the raw/encoded progress bounds cover worst-case escaping. No further material architecture gap was
reported. The same reviewer now performs A3 against the full history and current plan.

**Rev-4.4 architect reflection: ALIGNED.** The architect verified action-specific handling before
generic replay, fresh authorization before disclosure/execution, canonical argument binding and
durable-fold arbitration, with no further material gap. The same independent reviewer now re-audits
all A1 findings and the amended architecture; this remains no implementation proof.

A3 returned FAIL (three High/two Medium), so the lane returned to P. Rev-7 accepts proposal W1-W4:
one commit transition for both variants, cancellation IDs only in base64 chunks, derived bounded
cancellation parts before commit, replay reconstruction/reset, and checkpoint-preserving pending
batches. The owner explicitly approved fail-closed guide asks with the exact PR error in 040/050.

**Rev-7 architect reflection: ALIGNED.** W1-W4 are fully mapped, current head 5675f372c59a0 includes
P3-V and the structure update, and no further material gap was reported. Same-reviewer A4 follows the
current-tree rebuild and verifies all A1/A2/A3 findings.

Independent A4 found PR Code and actor-admission reachability gaps. Rev-8 adds the P3-D-owned seam
decision and an actual Msg::WatchCommit → accept_with → run admission path, with idle/active/Stop/
restart engine-run tests. The same architect reflects before A resumes.

Rev-8's actor follow-up adds explicit InputMode::Followup and Watch start-admission/scheduler
branches, since the integrated admits_start otherwise accepts only User/System. Persisted startsRun
and a Steer-mode active-thread test are mandatory.

A5 found a frozen-format violation, missing queued-watch identity and unassigned PR WS route. Rev-8.2
uses System + optional metadata instead of a new source, preserves that metadata in QueuedInput/
checkpoints, assigns ws/mod.rs + serve_diff/serve_patch, and records the accepted P3-D edit exception.

Rev-8.2 reflection found continuation-prefix restart cancellation. Rev-8.3 uses a distinct watch:
prefix, an explicit watch-metadata Stop-hold exemption and stale-cleanup exclusion, with a real stale
engine continuation as the negative control.

**Rev-8.3 architect reflection: ALIGNED.** Watch IDs are separate from engine continuations, Stop
hold and stale cleanup are explicit, and restart/compaction has a genuine stale-continuation negative
control. No further material gap was reported. Same-reviewer A6 follows.

P5-P subsequently landed `crate::projects::Projects` on origin/goat2
`1b096d9d0f76e330bd08e55745483c234e59a55a`, verified by git ls-tree. WP4 may consume it after
the next safe rebase. Verified repository_identity remains a separate open WP6 decision
`p5p-repository-identity`; project lookup is never presented as repository verification.

**A6 independent verdict: GO-WITH-FIXES (blockers=0).** No unresolved High/Critical issue remained.
Its one Low stale panel reference was accepted and fixed in 001 to the current lines 81-102,357-369.
All earlier findings are closed at plan level; future behavior still needs each phase's fresh proof.

**WP0 B:** finalized the docs-only unit at rev-8.3 with seven evidence/review documents, all six
implementation phase docs, current integration ownership and explicit external/P5-P/P3-D decisions.
No production implementation was added by this work-phase; the pre-loop candidates remain for WP1.

**WP0 C:** cxc receipt
`/home/ubuntu/.codexclaw/projects/goat2-relay__goat2-relay__goat-6696ffc90cabf98f55ee8db47d7d9b8c/state/evidence/01a2282e-c151-7211-8bb9-a5ff7b41e331/test-receipt.json`
passed: all 15 required documents exist and are non-placeholder, the corrected panel source exists,
and git diff --check passed. This proves the roadmap artifact, not the future implementation.

**Rev-8.1 architect reflection: ALIGNED.** Followup/Watch admission, scheduler behavior, persisted
startsRun and the Steer-mode active-thread test close the actor gap; the P3-D Changes PR-scope route
remains intact. The same reviewer now audits the complete current plan.
