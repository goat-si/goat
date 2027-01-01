# Vault calls in engine and host output

## Scope and audit

W1-E PR 3a starts on goat2 at fdf5020d2775. The landing prerequisites in #8053
(713402c0be8d) and #8100 (6d4c12e5fa) cover arguments that reach the timeline
before a value can be registered. PR 2c owns held answer storage and registration.
The baseline has no HeldSecret type.

Observed in source at that base, crates/goat2-host-core/src/core/actor/engine_events.rs:111,171
and crates/goat2-thread-store/src/blob.rs:57 already call the shared item sanitizer.
The detail merge in crates/goat2-host-ports/src/core/turn_item.rs:316 can restore engine input.
GOAT 1 at bd37d35b333b applies credential rules at apps/server/src/orchestration-v2/EventStore.ts:117
and projects typed input at apps/server/src/orchestration-v2/WireProjection.ts:223.
The new call identities have no v1 equivalent to lift.

## C4 plan

- Classify raw calls before bounding or projecting them. Remove all provider-controlled display
  fields for sensitive operations, including commands and approval text. Leave dispatch intact.
- Apply the rule on live rows, durable events, requests, parent routing and expanded details.
  Keep cell argument previews and in-memory retry state free of plaintext.
- Cover registered values in streams, metadata, logs and diagnostics, including split echoes.
  Keep secret buffers scoped to registrations and stream lifetimes. Preserve UTF-16 offsets.
- Run red-first store, host, MCP and redaction cases, then affected Rust tests, fmt, Clippy,
  discipline and ratchets. Review the final commit independently before Stage 1 delivery.
  No schema migration, permission change or new dependency.

## Implementation and review

- afcb225c8b added failing cases. With the original production code, the store produced a blob,
  live publication retained a command payload, split deltas reconstructed an echo, the registry
  missed encoded lines, and the MCP decoder and unknown reservation held input. A local probe
  against the same libraries also reproduced raw detail merge and stderr output.
- 05266239e2 introduced structural redaction before publication, replay fingerprints and
  live matching for the emitted prefix of a stream. Only possible matches delay text.
  The existing minimum length for process-wide registration is eight bytes. Structural
  redaction applies at any length, including values in fields the decoder rejects.
- Independent C4 preflight on 05266239e2 identified command truncation before classification,
  command action metadata, approval siblings, structured tracing fields, overmatching paths
  and preview formatting. c0ce193816 moved classification before provider projection, grouped
  approval fields and kept ordinary control responses. 6d64de544c checks inner-call metadata.
- The decided append path at crates/goat2-host-core/src/core/host_publish.rs:467 uses the
  shared item pass in crates/goat2-host-ports/src/core/redaction.rs. The same pass runs on
  live rows and after detail lookup. The transport receives redacted text and offsets.
  No change to authorized secret transports, provider-owned files or Vault storage.
- Observed with git merge-tree, #8100 combines cleanly. #8053 adds a test at the same point
  as the base invite test in crates/goat2-host-mcp/src/mcp/tests/keyed_outcomes.rs.
  The conflict also occurs against fdf5020d2775 without PR 3a. Keep both cases.
- A compiled routing probe passed 328 assertions at 6d64de544c. Adding a routed read
  of a file named vault.rs exposed a false positive that a direct read did not have.
  2fb6cbbbf6 stops at the resolved tool and adds the routed case to the Codex suite.

## Verification record

- On the candidate at 6d64de544c, cargo fmt --all -- --check, pnpm check:ratchets,
  pnpm check:parity, node scripts/check-secret-access.ts and
  python3 scripts/check-layers.py --manifests passed. The latter two confirmed
  60 pinned access rows and 80 crates with zero layer violations.
- On 2fb6cbbbf6, node scripts/check-discipline.ts origin/goat2 HEAD reported zero findings.
- The first combined build exhausted memory while compiling the contracts library in
  parallel with its test target. Use one Cargo job on this VM. The delivery report and
  PR body carry the final serial test results and independent review pinned to the bundle.
- NOT RUN: packaged app, live provider sessions, macOS and Windows. This lane uses synthetic
  values and isolated Linux tests. The coordinator owns the combined Stage 2 run.

## Follow-up review

Review of 94c74f1eb2 found four P1 issues and one P2. Commit 4c6dd38b0c
handles ACP child labels, Pi confirmations longer than the preview limit,
a complete line held across registration expiry, and code-cell source after
a sensitive tool resolves at runtime. Proxy file reads and benign JSON plans
stay visible. A Node probe called the Pi extension's own approval hook and
checked four sensitive inputs, two distinct approval keys and one ordinary
read. A Rust probe against the compiled contracts library passed 336 checks
covering tool names, wrappers, bridge commands and safe reads. The eight
new test cases share existing suites and fixtures.

At 683ab33d69 the reviewer identified two more pre-display boundaries. A complete
GenUI block could wait for a closing fence until after a registration expired, and
Pi's direct name test missed dotted tools. Both reproduced in isolated probes.
The stream now matches before buffering for GenUI. A compiled probe using the
updated stream module passed 4,164 three-part Unicode, JSON and URI cases, a guard
drop with a complete first line pending, and EOF on a valid GenUI card with the
guard dropped. The Pi hook passed eight sensitive calls including short dotted
and long arguments-first forms, distinct keys and the ordinary workspace read.

The independent review at 9a06a3cb0f reported zero P0 and P1 findings, and
two P2 cases of hiding ordinary reads. The extension now resolves the name,
tool and resource/verb aliases before scanning an argument. Free-text approvals
distinguish a tool position from a filename argument such as a search target.
