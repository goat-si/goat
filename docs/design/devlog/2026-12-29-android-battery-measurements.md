# Android battery drain: what was measured before any fix

Base `8d6554eaa59b62c1da1026d3e63ea880f4d02933`. Phase 1 only: no production code changed.
A user reported heavy battery use on Android. Phone model, Android version, app version and usage are not known yet.

## Setup and limits

- Android 15 (API 35) x86_64 emulator `goat-dev`, minified non-debuggable `devCutover` release build of the base, isolated scratch hosts with
  the Replay provider. Host binary: installed nightly `goat2-v0.1.0-nightly.20261227.1`; the Dev Pen node was built from the base.
- Windows of 180 s, two for each main state; the animation on/off comparisons are single 60 s windows. Counters: per-thread CPU and context
  switches, `gfxinfo` frames, `batterystats`, a packet capture, socket state.
- An emulator has no radio and draws in software. mAh is not measured, and RenderThread CPU is much higher than on a phone. Compare frame
  counts, wakeups and seconds with network activity. Other builds ran on the machine during the later windows (load up to 37), so small CPU
  differences mean nothing.

## Results for each window

| State | CPU, % of one core | Frames | Seconds with direct-link traffic |
|---|---|---|---|
| (a) Threads list, idle, 1 computer | 0.11 / 0.11 | 0 / 0 | 179 / 178 of 180 |
| (a) Bots tab, idle | 17.3 / 16.7 | 1869 / 2156 | 180 / 180 |
| Threads list, one thread working | 53.6 | 7154 | 180 |
| (b) Live thread, streaming | 58.1 / 59.0 | 8598 / 8668 | 181 / 179, on two sockets |
| (b) One growing reply | 60.9 / 58.8 | 9168 / 8592 | 181 / 180, on two sockets |
| (c) Screen off or Home, default battery setting | 0.01 to 0.03 | 0 | 0 to 5, Android closes the socket |
| (c) Home, battery "Unrestricted" | 0.07 / 0.06 | 0 | 178 / 178 |
| (c) Screen off, battery "Unrestricted" | 0.10 / 0.13 | 0 | 180 / 180 |
| (d) Host unreachable, Threads list | 0.51 / 0.61 | 30 / 33 | none; about 25 to 28 s with redials |
| (e) 3 paired, 2 connected (1 direct, 1 relay), idle | 0.26 / 0.28 | 0 / 0 | 181 / 179 direct, 64 / 63 relay |
| (e) the same, one thread working | 45.2 / 45.4 | 3909 / 4012 | 180 / 180 direct, 65 / 63 relay |

Animations on and off (system "Remove animations"), 60 s each:

| Screen | On | Off |
|---|---|---|
| Streaming thread | 52.3 %, 2184 frames | 7.4 %, 403 frames |
| Threads list, one thread working | 46.6 %, 1266 frames | 1.8 %, 72 frames |
| Finished thread open, another thread working | 46.3 %, 1964 frames | not run |

State (d) was made by stopping the scratch host. In the idle windows of state (e) a test stream was still running on a host, in a thread that was not
on screen, so they are an upper limit for idle.

## Causes, in order

1. **The "Working" spinner of the Threads list never stops, also behind other screens.** `ThreadsRowMetaComponents.kt:101` shows an endless
   `CircularProgressIndicator` without looking at the lifecycle. `GoatNavigationHost.kt:117` and `WorkspaceTabPanes.kt:69` keep covered
   screens composed and only lower their lifecycle. The bot face and the shimmer respect that, the spinner does not.
2. **Direct links have a ping every second.** `goat2-pen-net/src/limits.rs:110`, sent by the host (`direct/session.rs:333`). The quiet mode of the
   phone does not change it. Its CPU cost is small, but the network is never idle. Shared with iOS.
3. **Nothing in the app closes sockets in the background.** Rust arms a 30 s close (`governor_slot_timers.rs:75`), but
   `core/transport/LiveGoatCoreClientReconnect.kt:275` `setForeground(false)` stops the ticker of the fleet. On this Android 15 image the system blocks the network of the app
   about 5 s after it leaves the screen. That did not happen with battery "Unrestricted". Android 14 and older were not tested.
4. **The idle bot face on the Bots tab** draws 10 to 12 frames a second (`packages/bot-face/rig/face-rig.json`, idle pause 1.4 to 2.6 s, 60 fps).
5. **An open thread holds a second direct socket.** `LiveDevicePreviewSource.kt:598` asks for the device list about every 6 s over Pen HTTP, so the
   30 s idle close of the pool never happens and that socket gets its own ping every second.
6. **Every ping gets two pongs.** `goat2-mobile-transport/src/pen/client/outer.rs:633` answers by hand, and tungstenite answers by itself. Shared
   with iOS.
7. **A growing reply costs more with its length**: main thread 3.7 s, then 5.2 s, garbage collection 0.9 s, then 1.9 s in 180 s windows.
8. **An unreachable host is dialled about every 8 s** in front, without a longer pause (`FOREGROUND_RETRY_CAP_MS`, `core/transport/LiveGoatCoreClientReconnect.kt:786`). Nothing dials in the background.

Not a cause here: the app held no wakelock, alarm or foreground service in these windows. It has one periodic job of 15 minutes.

## Trade-offs

- Causes 1 (covered screens) and 6 have no visible effect when fixed. Everything else can change something a person notices.
- **Closing background sockets can drop alerts.** `LiveGoatCoreClient.kt:203` posts alerts from the live socket. The published Beta .38 APK
  (`si.goat.goat2.native`) has no `google_app_id` resource, so it cannot register for Firebase push. The production APK of the same build has it.
  That an alert arrives over a background socket was read from the code, not tested.
- A slower ping delays the 3 to 4 s detection of a dead direct link.

## Beta .38

Built from `bcc637f9e0`. The 11 files behind causes 1 to 6 and 8 are byte-identical to the base.

## NOT RUN

- A physical phone, mAh, radio power, Android 14 or older, a phone maker's battery manager.
- Any .38 measurement. A Dev build of that commit could not be paired (`interactive_terminal_required`). The shipped APK needs a release-channel host, which could not be isolated from the live node of the test machine.
- Two direct links at once: one test machine has one direct port. WorkManager is not used by the app. State (d) in the background.
- The source of the 15 to 250 KB that an idle direct link receives in 180 s besides pings.

## Incident

App data of two Dev apps on the shared emulator was lost: it was moved into a folder in `/data/data`, which Android deletes at boot. Both APKs
were put back. Do not move app data inside `/data/data`.
