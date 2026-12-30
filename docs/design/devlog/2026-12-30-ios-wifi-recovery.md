# iOS recovery on unchanged Wi-Fi

JUN reported a connection that stayed offline after hours away until a cellular round trip.
At `04143ee2440835fdb2f29b824c621a3d45fc7b26`, `apps/mobile-ios/Sources/Core/Transport/LiveGoatCoreClient+Reconnect.swift:566-608` replaced the timer on each pull and accepted unrelated traffic. `LiveGoatCoreClient+Transport.swift:231-245` let a cancelled open take the empty slot and cancel backoff.
GOAT 1 at `bd37d35b333b06b79ef3de8c69716730300e1510` guarded finished and closing entries in `apps/mobile/modules/goat-pen-socket/ios/GoatPenSocketModule.swift:302-307`. GOAT 2 identifies a managed dial by its generation-bearing socket ID.

The coordinator requested compatibility with untagged status replies. A supplied ID must match exactly. The first probe deadline holds across refreshes. Failure after a long or unknown absence or a manual refresh uses the supervisor path reset before redial. At the base, `crates/goat2-client-core/src/supervisor/governor_lifecycle.rs:173-186` preserves revocation and the 4430 floor.

Observed before the transport fix, with the Swift warning corrected and test access added, three focused Build33 cases failed nine assertions. The three pulls sent three probes, the unsolicited inbox frame ended the probe, and the evicted socket replaced its retry. After the fix, a warnings-as-errors build and 77 selected SwiftPM tests passed, including Build23 legacy replies and Build26 transient reconnection. The final bundle's verification record accompanies the commit in `pr-body.md`.

NOT RUN: physical Wi-Fi idle reproduction, Rust-linked device build, simulator evidence and CI. This is a local SwiftPM handoff during the Train #14 freeze.
