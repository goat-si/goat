# Android N11 attachment delivery

Base: `c2a7bce15f31d1d13083cea62d2a7b60bff8bb53` (`goat2_native_android_stage_13`).

The live Android answer path previously supplied only answer text to `resolve_request`, even when
attachments were present. The GOAT 2 `ResolveRequest` contract has no answer attachment field;
`packages/client-runtime/src/goat2/commandMethod.ts` rejects the same case. The live client now
rejects before sending, so the view model's rejected-result path retains the draft. GOAT 1's
`apps/server/src/orchestration-v2/ThreadMessageIntake.ts` at `916b5ccc1b2` claims attachments and
passes paths to provider input; the GOAT 2 answer contract does not yet offer that path.

Composer byte delivery remains unfinished: `LiveGoatCoreClientActions.sendMessageWithOptions`
encodes picker metadata without minting an upload or transferring its bytes. The RN implementation
at `262794c8b540` mints an upload URL, transfers bytes and sends the host-issued attachment ID.
The Rust Pen HTTP FFI exposes upload operations in `crates/goat2-client-ffi/src/pen_http_media_ffi.rs`,
but the Android live client needs a content URI reader, per-machine identity, upload bridge and
send/outbox integration. The actions and runtime files are assigned to other lanes and need an
agreed integration seam. Do not treat metadata encoding as a successful upload.

Verification: `CI=true ./gradlew --no-daemon -Pkotlin.daemon.jvmargs=-Xmx6g
:app:testPreviewDebugUnitTest --tests si.goat.mobile.M3IntAndroidRound5FixesTest` under the shared
Gradle lock, using the existing JDK 17 and Android SDK: 5 tests, 0 failures, 0 skipped. `git diff
--check` passed. The rejected-result draft-retention path was inspected but not exercised together
with this live client in this test.

NOT RUN: full integration, device QA, independent review and CI. The assigned task excludes devices,
full gates and CI.
