# iOS Build 25: release

## Goal

TestFlight 1.0.0 (25) of the native iOS app, uploaded before its pull request merges. The lanes and decisions behind it are in
`2026-12-23-ios-build25-central-integration.md`.

## Baseline & Audit Evidence

- Built and uploaded from 49b8598d6a, which is a413f0ebf4 with goat2 a08db6b04e merged and the version changed to 25.
- App Store Connect build 4cfde0c4-6a27-4e4f-898f-fc8ecfe99eba. Processed as valid and in testing for Internal and GOAT 2 Native
  Beta since 2026-12-23 08:37 KST.
- The first app build whose Rust core has #7061 (branching on another computer) and #7062 (client pong).

## Size

| Bytes | Build 24 | Build 25 | Change |
|---|---|---|---|
| Signed IPA | 79,210,539 | 80,646,563 | 1.8% larger |
| Archived main binary, stripped | 99,215,600 | 100,591,568 | 1.4% larger |
| App inside the archive | 101,899,199 | 103,453,171 | 1.5% larger |
| Rust library, device slice | 55,688,904 | 55,732,224 | 0.1% larger |
| Rust library, simulator slice | 55,579,360 | 55,622,728 | 0.1% larger |

The Rust library grew by 43 KB, so most of the growth is in the rest of the app. It was not broken down further.

## Decisions

- goat2 c11c65af33 was merged after the upload, once Build 24 had landed there as one squash (#7077). The merge used the final Build
  24 head, 99b431961f, as its base and needed no conflict resolved by hand. It changed no file under `apps/mobile-ios`, so the app
  sources of this branch are those of TestFlight Build 25.
- That merge changes Rust files the core's fingerprint covers (#7079), so the core was built again for the checks on the merged
  branch. Both slices kept their size and their number of exported functions.

## Verification Proofs

On 49b8598d6a, the uploaded commit:

- Rust framework: 2,830 exported functions in each slice, 2,828 in Build 24. The generated bindings have
  `wireMethodSupportsRemoteMachineWithGates` and `clientPong`. Text that only the new Rust sources contain is in the shipped binary.
- `swift build --build-tests -Xswiftc -warnings-as-errors`: passed. Discipline 0 findings. Swift file size ratchet 0 / 0.
- Signed IPA: Apple Distribution, 1.0.0 (25), release Pen channel, signature verified.
- Release simulator app of the shipping variant: opens past the splash screen into the live UI, unpaired. No crash report.
- Release Dev variant, paired to an isolated seeded host: Threads in Light and Dark. Bots, thread detail, Appearance, Connectors and
  Library in Light. The pairing sheet takes a link or a QR code only. Library has no Notes entry.
- Slow connection: with the network node of the seeded host stopped, the app was started cold. The list showed the real titles. A
  thread opened before showed its title and saved messages in the first capture, 1.5 s after the tap. When the node came back, the
  thread went live without a tap.
- iOS Simulator with the Rust core linked: 2,301 tests, 15 failed. 13 are the failures of Builds 23 and 24, with their causes in
  `2026-12-22-ios-native-build23-release.md`. The other 2 are below.

After the upload:

- testARemovedPhoneForgetsThatComputerAndKeepsItsRow and testARestartingComputerKeepsEverything lost their saved artifact in a full
  run, as noted in the integration entry. `Build24HubPushRemovalTests` uses the Rust bridge, which attaches its database to the shared
  artifact store and leaves it there after the test ends. The app has one client, and each of its artifact calls attaches that
  client's own database first. The tests now start from a store of their own. The two suites in that order failed before
  and pass now, 60 of 60, twice.
- testAPageMayTakeLongerWhileTheSocketDelivers failed in the Native iOS job on b58f9b31a0, the only failure of 5,344 tests. It
  shortens the app's limits to 1.5 s in all and 200 ms between frames, and the runner needed 2.5 s for its 0.6 s of frames. The app
  allows 60 s and 5 s. The test now keeps only the limit it checks short. With a 1.2 s stall added it failed 3 of 3 before
  and passes 3 of 3 now. Under CPU load on every core of another Mac it passed 50 of 50.

The checks on the final head are in the pull request.

## Open Gaps

1. The app crashes where it compares dates with >= or <= on a 27.2 beta whose Foundation lacks these functions, as in Builds 23 and
   24. Not tested on an iPhone beta.
2. The first pairing of the check failed, because the seeded host's Pen node had no connection to a relay. The app said that the
   computer was not connected, which was right. Why the node lost the relay was not found. A new host paired at once.
3. The 13 tests above still need test data that works with the Rust core linked.
4. The Native iOS job has a limit of 20 minutes, and the build and tests alone take about 19.

NOT RUN: a physical phone, real machines, branching on another computer from end to end, a throttled network, the full test suite
with the Rust core, and `swift test` on the release Mac, whose macOS beta has the fault in Open Gaps 1.
