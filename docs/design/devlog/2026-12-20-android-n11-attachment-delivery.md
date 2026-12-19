# Android N11 attachment delivery

Base: `c2a7bce15f31d1d13083cea62d2a7b60bff8bb53` (`goat2_native_android_stage_13`).

The live Android answer path previously supplied only answer text to `resolve_request`, even when
attachments were present. The GOAT 2 `ResolveRequest` contract has no answer attachment field;
`packages/client-runtime/src/goat2/commandMethod.ts` rejects the same case. The live client now
rejects before sending, so the view model's rejected-result path retains the draft. GOAT 1's
`apps/server/src/orchestration-v2/ThreadMessageIntake.ts` at `916b5ccc1b2` claims attachments and
passes paths to provider input; the GOAT 2 answer contract does not yet offer that path.

## Integrated sender

The question guard from d9ca5268141 is now in LiveGoatCoreClientActions with the RN refusal in nine Android resource sets. The upload helper from 3f61f7971f6 reads picker content, signs for the exact thread, POSTs through the per-machine Pen HTTP adapter and validates the response. The outbox receives the host ID and blob. A missing socket or failed upload keeps the draft out of the queue. The existing no-URI path for already uploaded IDs remains subject to the host's ownership check in crates/goat2-contracts/src/subscribe/client_frame_workspace_turns.rs:557-567.

## Checks

:app:testPreviewDebugUnitTest filtered to LiveAttachmentUploadTest, M3IntAndroidRound5FixesTest and M3IntAndroidRound5Session2FixesTest passed 17 tests. LiveMessageDeliveryTest passed one integration test with real coroutine time for IO, a fixture transport and the live sender, verifying byte equality, HTTP rejection, host ID and blob, no URI in the send, and retention of both question draft fields. A first attempt mixed virtual RPC deadlines with real IO and timed out before reaching the fixture transport.

NOT RUN: real device, native Pen, CI, full gate, independent pre-merge review. Verify a picked photo and file on a paired host, an interrupted upload and a refused attached answer followed by a text-only answer.
