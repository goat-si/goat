# Live steering capabilities

The lane started from `90de900e22c`, which projects negotiated steering support onto the actor-owned runtime card and preserves the static capability fallback. Card and index writes strip the runtime-only value.

The host-core test fixture now initializes the optional card field. Integration coverage exercises live-false overriding static-true for an agent follow-up and promotion, the card's held-start, accepted and stopping states, and an empty turn ID. A sign-in test checks the pending session before and after installation of a live ACP session. The store test checks that neither the card document nor index retains the runtime flag.

The original WIP predates these new tests. A later regression experiment temporarily restored static-only actor capability selection: promotion, MCP send, child wake, live-false override, the card lifecycle and empty-turn refusal tests failed (six failures, five passes). The actor implementation was restored afterwards. The first held-start test attempted to submit a command while the fake start was held; the command timed out because that actor was waiting for the start. The empty-turn-ID test uses an accepted fake turn with an empty ID instead. The sign-in forwarding test was not run against a pre-fix implementation.

Host queue integration passed 11 tests after the regression experiment; host-core queue policy passed 10 and bot passed 276. The added sign-in test passed. Engine API passed 48, contracts 654, and thread-store 363 with one pre-existing ignored test. The memory sampler compiled, the web shortcut test passed six cases, typecheck, ratchets and formatting passed.

The origin authorized continuing with no target cleanup after the lane exceeded 15 GiB. A fresh clippy run passed with warnings denied, and the locked all-target check passed for all seven crates containing `EngineSession` implementations. ACP now tests the capability before and after initialization and on successive agent processes with different negotiated versions: the ACP library suite passed 540 and antigravity passed 45.
