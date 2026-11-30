# @goat2/contracts-rs

TypeScript types and JSON Schemas generated from the Rust crate `crates/goat2-contracts`, the single
source of the GOAT 2 host/UI wire and disk contracts. Do not edit `src/generated/` or `schema/` by hand.

Regenerate after changing the Rust types:

```sh
GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated
pnpm --filter @goat2/contracts-rs typecheck
```

`cargo test -p goat2-contracts` fails when these files are out of date.

- `src/generated/<Type>.ts`: one file per type (ts-rs), `index.ts` re-exports all of them, `limits.ts`
  holds the Rust constants and `LOG_EVENT_TYPES`.
- `schema/<Root>.schema.json`: JSON Schema draft 2020-12 per root type. Schemas describe what readers
  accept (serde deserialize contract): fields with defaults may be omitted, and a missing nullable field
  reads as `null` because the log is never migrated. Every `uint64` carries `maximum: 2^53-1`
  (`MAX_SAFE_WIRE_INTEGER`) so JavaScript numbers stay exact; the Rust types enforce the same bound when
  encoding and decoding (`serde_util::safe_u64`), so serde, the schemas and the TypeScript `number` agree.
- Optional fields backed by a Rust `Option` (`field?: T` in TypeScript, for example `RequestOpened.item`,
  `context`, `options`): writers omit them when absent, and the generated TypeScript types describe that
  written shape. Unless a field explicitly uses an absent-only contract, readers (serde and the schemas) also accept an explicit `null` there and read it as absent,
  so a validator built from the schemas is slightly looser than the TypeScript type. Optional fields backed by
  a defaulted collection (for example `Fold.steeredInputs`) accept only the collection, never `null`. Code
  that builds frames or lines must omit an absent field, not send `null`. Absent-only fields, including
  `InputAccepted.kind`, `source`, and `requestHash` and `ClientFrame.merge_back.runId`, reject explicit `null`.
- Thread-search queries are trimmed and checked by Rust at 2–200 UTF-16 code units, as in v1.
  JSON Schema counts Unicode code points: its closest bound admits a one-character BMP query and
  astral text over 200 UTF-16 units. Its raw-length bound can also reject a valid query padded
  with whitespace. Rust is authoritative and checks the bound after trimming.

## Merge back

Send `merge_back` with `reqId`, `clientRequestId`, source `threadId`, `targetThreadId`, and optionally
`runId`. Omitting `runId` selects the latest stable source run; `null` is invalid. The source must be a
direct fork of the target with a matching origin epoch, and the selected run must be completed. The
target must not be archived; if both threads have projects, they must match. The host sends a bounded
summary of the fork's user messages and final assistant messages as a System Followup input on the
target. The summary is at most 8 KiB, with truncation or omission markers when needed. A busy target
queues it; an existing Stop hold remains in effect. This transfers context and does not merge code.

The successful command response contains the target `threadId` and admitted `inputId`; an initial
response may also contain `runId`. A replayed accepted receipt returns the same target and input IDs
with `deduped: true`, without promising the original `runId`. The persisted `input.accepted` carries
`kind: "merge_back"`, `source` (thread ID, epoch, sequence and required nullable run ID) and
`requestHash`. These three metadata fields are optional for older lines but reject explicit `null`.
The source epoch identifies the selected source log generation, not the target's generation.

Use a fresh `clientRequestId` for each logical request. A clientRequestId is honoured for 7 days;
after that it is a new request. The host's live command deduplication shares
keys across commands, so reusing a key for a different command or arguments can conflict. Merge-back
also has a separate host-wide durable receipt namespace keyed by the request ID: within its retention
period, changed source, target or requested run returns `idempotency_conflict`, while identical retries
replay an accepted result or rejection. Accepted and rejected receipts expire seven days after
settlement; after expiry the durable key can be reserved again, so reuse can admit another input.
Active or unresolved receipts, including ones left by an earlier host boot, return `unknown_outcome`;
they are not automatically resent or treated as expired terminal receipts. If durable keys are
unavailable, admission fails closed with `unknown_outcome`. A preparation failure before admission
may release its reservation and return `not_available` for retry.
Stored rejections (missing source or target, lineage, archived target, invalid run) replay for seven days with the same `clientRequestId`; after fixing the cause, such as unarchiving the target, use a fresh ID. Pass-through refusals (`run_not_completed`, `not_found`, `invalid_request`, `permission_denied`) are not stored and re-evaluate on retry.

## Format freeze

Format v1 of `goat.jsonl` lines and `card.json` freezes at the goat2 merge where the thread store (lane A)
first writes these files; `cards.sqlite` is a cache and may change freely. Before that, contract changes
need no legacy readers. After it, persisted shapes change only additively (new optional fields, new event
types that readers skip; Rust readers use `parse_log_line`) or bump `v` with a reader for the old version.
`crates/goat2-contracts/tests/frozen_v1.rs` pins a sample log and card file, so a breaking change fails CI.

New values of persisted closed enums, including `RequestKind` and `RequestOutcome`, are additive
under the no-downgrade rule: an older build must not read data written by a newer build.
Step 3h-2 adds `RequestKind` `secret` and `usage_limit`, `RequestOutcome` `expired`, `withdrawn` and `saved`,
and the open enums `RequestOrigin`, `GoatBotAlerts` and `ChannelAttentionKind`, under the same rule.
