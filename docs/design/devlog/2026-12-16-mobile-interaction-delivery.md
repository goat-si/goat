# Bot Home launch, first chat and typing

The user reported a list that briefly disappeared, one default bot and then the whole list.
[The continuity change](2026-12-15-mobile-roster-delivery.md) shipped in #6106. This follow-up
starts from #6111 at `de5ec10b87c` and targets the time people still spend waiting for a complete
answer, the first chat, and input. The last source change in this integration is `5e4329243f5`.

## What delayed the first populated frame

The [initial measurement](2026-12-15-mobile-native-migration.md) was 3,081 ms from process
start. Three profile runs had a median 104 ms between the Rust socket opening and the populated
frame, including native drawing. That measurement belongs to an earlier three-profile setup.

With five profiles on a paired development host, one control run took 3,174 ms and another
8,269 ms. The latter spent 5,277 ms after socket open while the final layout and paint took
10 ms. Additional instrumented copies isolated three sources of work.

1. A [list that caught up empty](2026-12-16-mobile-direct-roster-recovery.md) hit a three-second
   deadline and a two-second retry. Only a proven empty resume can now start a shared refresh
   during the original request. Replacing the list never relaxes owner, read or send checks.
2. A [managed relay proof key](2026-12-16-mobile-relay-on-demand.md) was being validated on the
   JS thread during a Pen-only startup. The first real managed relay request now pays this cost.
3. A [locale search](2026-12-16-mobile-intl-startup.md) tried 571 locales before installing a
   known English fallback. The native-missing path no longer performs that search.

These are separate observations. They cannot be added to estimate the speedup. The production
comparison uses uninstrumented Release Hermes builds and is reported with the paired PR evidence.

## Startup code and interaction checks

The iOS and Android production exports were measured independently against the same two roots.
The Android analysis reads the Android bundle and its source map with the exported functions in
`apps/mobile/scripts/measure-startup-modules.mts`. The iOS results matched that script's CLI.

| Static reachability | Reference | Integrated |
| --- | ---: | ---: |
| iOS, entry alone | 985 | 985 |
| iOS, entry and App | 3,912 | 3,808 |
| Android, entry alone | 977 | 977 |
| Android, entry and App | 4,143 | 4,039 |

Both platforms deferred 363,135 bytes of unminified startup source. The complete bundle gained
two modules. The emitted factories loaded the [thread-link parser](2026-12-15-mobile-launch-followup.md)
zero times on initialization, once on first parse and once total after a second parse. Both GFM
footnotes and plain fences were checked.

Other targeted checks cover [chat entry](2026-12-15-mobile-chat-entry-followup.md),
[streaming](2026-12-15-mobile-stream-followup.md), [typing](2026-12-15-mobile-keyboard-followup.md)
and [connection replacement](2026-12-15-mobile-resume-followup.md). Test counts overlap. The
shared suite passed 1,824 tests, the integrated list and channel checks passed 283 and the proof
key tests passed six. Independent review rechecked the queued-cursor handover after the new
interleaving failed against the intermediate version. No production instrumentation was added.

NOT RUN: physical phones, production accounts, public provider requests, TestFlight upload or
real-world network and battery measurements.
