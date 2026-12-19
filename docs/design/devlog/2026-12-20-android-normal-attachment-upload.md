# Android normal-message attachment upload

Base: `c2a7bce15f31` (`goat2_native_android_stage_13`). This slice adds a bounded content URI reader and the host's signed, raw-byte attachment upload flow. The caller supplies the canonical RPC adapter and trusted Pen HTTP transport; only the host response is returned as a wire attachment. A signing path is checked against the host contract before it reaches transport, and failures are reported without response data.

Verification: `scripts/disk-preflight.sh` passed with 1117 GB available. `flock /tmp/goat2-gradle.lock ... ./gradlew --no-daemon -Pandroid.builder.sdkDownload=false -Pkotlin.daemon.jvmargs=-Xmx6g :app:testDevDebugUnitTest --tests si.goat.mobile.core.LiveAttachmentUploadTest` passed: 5 tests, 0 failures, 0 skipped (SDK 35 Robolectric).

NOT RUN: integration wiring, device, CI, PR and landing (outside this slice). Independent C4 review belongs to the integrating lane.
