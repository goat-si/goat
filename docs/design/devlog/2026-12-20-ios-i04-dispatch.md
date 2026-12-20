# Scheduled task dispatch in Settings

The iOS base is `d77ea64bdb1` with #6787 at `aa32062792`. Compare RN `262794c8b540` in `apps/mobile/src/features/settings/SettingsScheduledTasksRouteScreen.tsx:215-245,383-398,619-725,1218-1277`. Use the existing list and editor entries. Keep Run and Toggle permissions separate from management.

The four regressions at `424438392f` failed with 13 issues in SettingsRoutineDispatchTests. Invalidate the old grant before switching or refreshing, start all eligible host reads independently, and check membership and generation again at dispatch. Reserve a single save or displayed deletion before yielding to SwiftUI. Retain the returned task ID on a policy mismatch so retry sends an update.

The focused command in apps/mobile-ios was `swift test -j 4 -Xswiftc -warnings-as-errors --filter 'SettingsRoutineDispatch|SettingsScheduledTask|SettingsRouteCatalog'`. It passed 63 Swift tests including a Preview workspace navigator round trip through the list and both editor routes. Two UIKit snapshot tests skipped. The test constructs the registered views and exercises the production model factories with a shared handoff store. There was no UI tap.

NOT RUN: device QA, full suites, live host and CI. The live lane supplies routine calls, grants and capability updates. Integrated QA should switch computers before saving, disconnect during confirmation and verify a policy refusal followed by retry creates a single routine.
