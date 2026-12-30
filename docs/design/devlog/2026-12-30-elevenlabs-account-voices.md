# Live Voice account voices (#7674)

At `23c360e4e4959274962967729df0e19fdcedac04`, the default and list in
`crates/goat2-host-speech/src/speech/realtime/byok_vault.rs:30,85` assumed every
key had the same voices. The duplicate in `crates/goat2-client-core/src/domains/live_voice/byok.rs:36,222`
and the web picker repeated that assumption. GOAT 1 at `bd37d35b333b` has voice
input in `apps/web/src/components/chat/AssistantCitationCommentEditor.tsx:61`
and no ElevenLabs implementation to lift.

Resolve once per reply, inside cancellable sentence processing. Keep saved IDs intact,
checking former defaults against the account before use. A missing list stops automatic
synthesis. Direct URL construction requires an ID. All three clients keep manual entry
and loading available without a curated list.

Observed on branch `goat/194e8636` before handoff: the web selection and client catalog
assertions failed on the old behavior. The focused host test passed with a loopback
voice endpoint, and 13 web tests passed. The settings card rendered in Light and Dark
with fixture responses. Exact commit and gate results accompany the Train 14 bundle.

NOT RUN: live provider calls, native builds and device screenshots. The worker has no
provider credentials in the test environment, Apple SDK or configured Android SDK.

On candidate `2e494d805ca7`, the two Cargo suites passed 1,292 tests, four Vitest
files passed 35 tests, and independent Rust review found no P0/P1. The ratchet
gate caught a React Compiler bailout on key updates. After switching to promise
cleanup, the focused compiler audit reported zero bailouts. Rust code is unchanged.
