# First mobile Pen hello on cold launch

## Baseline and decision

On `goat2_botopen1215_dial`, `4f6ac622f7ff` matched `f228f8aa9b7` under
`apps/mobile/src/connection`, `apps/mobile/modules/goat-pen` and the runtime connection and wire directories.
The restore path in `apps/mobile/src/connection/catalog-store.ts:390-400` can construct an existing
machine target without reading the compiled relay list. From that target, `platform.ts:98-128`
opens a socket. At `penSocket.ts:525-544`, even a cold build-list read waits for the secure-store
result. The native allowlist is shared by all sockets through `penRelays.ts:25-27`.
At `packages/client-runtime/src/goat2/session.ts:1000-1016`, readiness waits on the validated
wire hello and matching environment. Keep client core attachment before queued frames are delivered.

The first candidate was submitting the allowlist request alongside the key read. Pairing, racing
and direct upgrades stay on their existing paths. Preserve the late-open guard
also present in GOAT 1 at `bd37d35b333b`, `apps/mobile/src/lib/webSocketConstructor.ios.ts:147-151`.
That socket had no Pen build-list lookup to reuse.

The iOS default Expo queue is serial. See `apps/mobile/modules/goat-pen/ios/GoatPenModule.swift:231-235,261-263`.
The Android queue is also shared, as documented in `apps/mobile/modules/goat-pen/native-queue.test.ts:5-15`.
Parallel JS promises alone would overstate potential native overlap.

## Baseline checks

At `4f6ac622f7ff`, `pnpm --filter @goat/mobile typecheck` exited 0.
The 18-file connection selection passed 200 tests including the roaming integration suite.
The initial `pnpm check:ratchets` could not load the web compiler from a mobile-only install.
Installed the locked web workspace dependencies for that gate.

Grok audit identified the shared queue ordering risk. The production key loader imports its store
before submitting the read. An early relay lookup could precede that submission. Even if ordered,
a rejected list is memoized for the launch, including an otherwise cancelled or keyless open.
Leave that dependency unchanged. The baseline ratchets passed with web dependencies restored.

## Revised target

At the same base, `apps/mobile/src/connection/penSocket.ts:565-591` waits for native dial
completion before calling `attachMobileClientCore`. At `apps/mobile/src/connection/client-core.ts:81-85,215-233`
module resolution uses only the Expo loader. The socket ID first becomes necessary for attachment.
The native implementations create the core socket table at attachment, as documented in
`apps/mobile/modules/goat-pen-rs/ios/GoatPenRsModule.swift:26-30` and
`apps/mobile/modules/goat-pen-rs/android/src/main/java/expo/modules/goatpenrs/GoatPenRsModule.kt:21-26`.
The second candidate starts lookup during an ordinary foreground dial. Preserve attachment,
scope and close ordering. Compare identical simulated delays through the first accepted wire hello.

`GOAT2_FLEET_PERF=1 pnpm --filter @goat/mobile test src/connection/ src/hermesRuntimeSafety.test.ts src/startupModuleGraph.test.ts modules/goat-pen/native-queue.test.ts --maxWorkers=4`
passed 549 tests in 49 files on the baseline, including the opt-in fleet measurement.

## Result on `51e69baa96`

`platform.ts:123-124` supplies the existing native resolver. At `penSocket.ts:567-615` one
optional module lookup starts after submitting an ordinary foreground dial. No engine or socket
is created by the lookup. A failed or cancelled dial need not wait for the lookup, and its error
remains authoritative. A failed optional lookup keeps the existing JS routing. The lookup is
local to that attempt. There is no added timer, dial, retry, shared cache or authorization change.
Pairing, background, racing and upgrade attempts keep the original timing.

`pnpm --filter @goat/mobile test src/connection/platform.test.ts -t overlaps` exercises
`createMobilePenSocket`, the default key loader, relay filtering, `PenSocket`,
`attachMobileClientCore`, `makeGoat2Wire().hello` and `readPhoneHello`. Expo, the native bridge
and time are controlled. The bridge delivers a queued hello when the listener registers.
The first two cases failed on `2293de0e19` with the serial times below. All three passed
independently and in the full selection after the change.

| Dial | Module lookup | Before | After | Time saved to accepted hello |
| --- | --- | --- | --- | --- |
| 40 ms | 15 ms | 55 ms | 40 ms | 15 ms |
| 40 ms | 60 ms | 100 ms | 60 ms | 40 ms |
| 40 ms | 0 ms | 40 ms | 40 ms | 0 ms |

All other steps use zero simulated time. This proves removal of the serial dependency. It does
not measure device speed, bot rendering or battery use. A bundled Expo import may resolve
immediately, and a later arriving host greeting may hide the entire saving.

An additional close-during-lookup test first saw one unwanted attachment, then passed after
checking the open state when the lookup resolves. Other cases cover a late socket, concurrent
refusal and lookup failure, JS routing, filtered-out relays, background and replacement dials.

The extended baseline command above passed **559 tests in 49 files** on `51e69baa96`,
including #6049 roaming, governor, direct re-race and offline refusal cases. Mobile typecheck,
`pnpm lint:oxlint apps/mobile/src/connection/{platform,platform.test,penSocket}.ts`,
`pnpm check:ratchets`, `git diff --check 4f6ac622f7ff HEAD` and
`node scripts/check-discipline.ts 4f6ac622f7ff HEAD` exited 0.

The ten bot test files changed by #6049 passed **185 tests in 10 files** on the same commit.
Reproduce with the following selection.

```sh
pnpm --filter @goat/mobile test $(git diff-tree --no-commit-id --name-only -r aecfc19d87 -- apps/mobile/src/features/goat-bot | sed -n 's|^apps/mobile/\(.*\.test\.tsx\)$|\1|p') --maxWorkers=4
```

NOT RUN: mobile builds, simulator, live host, on-device timing and energy measurements. The parent
owns device verification. No PR or release in this lane.

On `e0609eb5db` the two selections together passed 744/744. The other seven mobile and four
client-runtime TypeScript tests changed by #6049 passed 96/96 and 42/42. This covers all
27 TypeScript test files from `aecfc19d87`. The final test refinement also holds a successful
replacement dial open to prove lookup stays deferred on both resume and direct upgrade,
then verifies that the replacement attaches the core.
