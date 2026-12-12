# Show a removed Pen pairing on mobile

- Issue [#5761](https://github.com/goat-si/goat/issues/5761). The reported mobile nightly was `41e5670357fad55acd4e924e289dfd165220ade7`. Implementation baseline `dda50f1b054158d6045c61f559c3b6ac07c5fecd`.
- The Pair screen now revalidates a saved machine after its live Pen socket reports a refusal. It probes with the saved key, distinguishes an explicit unlisted response from a plain 4401 or transient network failure, and records refusal only if that key still owns the machine record. The existing machine row shows removal and the prior pairing success card stops rendering for that machine.
- A controller regression covers generic refusal followed by an explicit removal. The Pair screen regression covers the live path transition to “Removed on machine · scan QR to pair again” and checks that both success messages clear. The focused mobile run passed 110 tests, including the Pair screen under the Release React Compiler.
- NOT RUN: iOS device and Release Hermes iOS Simulator screenshot on Linux. The coordinator queues simulator evidence on the Mac lane. NOT RUN: Rust and Bash 3 tests on this Linux change.
