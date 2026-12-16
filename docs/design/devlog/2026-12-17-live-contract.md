# Live voice foundation

## Scope and review

Base `1687a62e926d7cee050ff2412da11c6fbcee4d89`, implementation `196d7ae931828007817d35463b293a50855b4d34`.
This slice supplies contracts, a host injection point and a lazy client module. No v1
enums, established endpoints, playback paths or application components change.

- The independent plan review called for explicit input and summary capabilities,
  coded termination tests and a distinction between silence and provider commitment.
  Those cases are in the contract and timeline tests.
- In the implementation, `crates/goat2-contracts/src/live_voice_v2.rs:447` defines the
  payload. Host and client must negotiate v2 separately. IDs are opaque strings,
  times and sequence numbers use safe integers, and the transport must limit message
  assembly before invoking the bounded decoders. Epoch changes start a new timeline.
- `crates/goat2-host-speech/src/speech/live_action.rs:99` defines the server interface.
  The service at line 141 accepts one registration. Absent registration disables
  work, typing and summary storage. A host implementation must resolve targets from
  authenticated connections, recheck grants on every operation and revoke observers.
  A proposed operation is never evidence of approval or execution.
- `packages/goat2-client/src/liveTranscript/reduce.ts:459` consumes a monotonic clock
  supplied by the caller. Schedule one tick at nextFlushAtMs. A gap sets needsResync.
  Replace state from an authoritative snapshot, then replay after throughSeq. The
  timeline is for display. Only an actual provider final sets providerFinal.
  Raw source, display normalization, and held text remain separate. Cumulative
  prefix inference is restricted to unclassified legacy input.

## Evidence

On the base, synthetic replay of `apps/web/src/voice/liveVoiceSession.ts:254-295`
and `apps/mobile/src/features/voice-input/liveRtc.ts:120-132` reproduced last-token
loss, split parts and mixed speakers. Replaying the partial assignment in
`apps/mobile/src/features/voice-input/liveSpeech.ts:177` duplicated preview text.
The shared adapter tests cover these paths. The original renderers still need to adopt it.

Observed during implementation with zero failures on the focused reruns:

- `cargo test --locked -p goat2-contracts --test live_voice_v2` ran 4 tests.
  The first run had no v2 types. The generated test in bless mode produced schemas
  and TypeScript. Its fixture module required no change.
- `cargo test --locked -p goat2-host-speech live_action` ran 4 tests including
  inactive defaults, wrong bindings and dropping queued observations.
- `pnpm --filter @goat2/client test liveTranscript` ran 34 tests including F1–F15.
  Three added regressions first failed on reserved revisions, repeated snapshots
  and termination during a sequence gap. All passed after correction.
- The seam audit originally flagged four exports behind wildcard re-exports.
  The subpath now names its public API. The audit passed without a baseline change.

Final commit checks and independent review are recorded on the PR.
NOT RUN: real calls, app UI, device playback, host execution, release and full CI.
Those require downstream integrations or coordinator verification. Before adoption,
rollback consists of reverting this additive slice.

## Review corrections after 4c7f3247d3f

The first independent source review identified three blocking cases. A timed-out
BYOK reservation lost the subsequent completion, a phase cut blocked later playback
alignment, and a snapshot could lose an interrupted part or report it as final.
New synthetic tests reproduced all three. The reducer now distinguishes expired
reservations from explicit discard, applies newer interrupt revisions to the
addressed segment, and restores complete parts before applying cuts. A separate
multi-part test caught alignment being ignored on the second part.

The same review prompted handling committed and tentative v1 partials by revision,
checking cumulative Codex finals across sentence boundaries, and rejecting missing
replacement or snapshot text at the server frame decoder and schema. A quality
gate found repeated string concatenation in row assembly. The reducer now collects
parts before joining them. Reruns of the live contract and client suites passed
5 and 41 tests respectively. The generated schema and TypeScript were regenerated.

## Snapshot validation after 46154239b82

The second review found a user interrupt could become a provider final on restore,
and a cut generation could ignore an aligned final's heardChars. The frame test
and three client regressions failed before correction. The codec and schema now
reject non-assistant interrupts, the timeline requests resync on malformed input,
and restoration applies each segment's offset across the cut generation. A late
BYOK completion also regains its reserved position ahead of the intervening reply.
Focused reruns passed 6 contract and 44 client tests. The generated check in
bless mode updated the server schema.
