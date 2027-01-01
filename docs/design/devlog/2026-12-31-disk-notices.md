# Disk pressure across machines

Stage 1 parent `d70e8b6dcf58e205e78e106f0bc937de8d2ee75e` (#8151) on `goat2_cleanup-inbox`. The disk draft was prepared at `bb7743ebc17a5aca5dfbb3517fb565afcf903f06` and the touched input files matched the parent.
At this base `apps/web/src/threads/StatusBanners.tsx:40-81` only watches the connected host. The local notification coordinator iterates a single identity from `apps/web/src/state/environments.ts:232-234`. GOAT 1 `916b5ccc1b2` used per-environment foreground and OS notification delivery in `apps/web/src/components/DiskPressureNotificationCoordinator.tsx:23-36,79-123`.

The full fleet feed carries disk readings. The summary projection in `crates/goat2-host-ws/src/ws/feeds_fleet.rs:225-270` omits them. Share the full feed with the existing rail and scoped Storage. Ignore cached or offline peers and invalidate a refused refresh even if the socket stays open. When present, a direct local reading takes precedence over the local fleet sample.

Show critical machines together under the title bar with scoped Storage actions. Keep unrelated thread fences visible. Settings already labels low space in `apps/web/src/StorageSettingsScreen.tsx:147-173,419-439`. Its worktree settings and the separate remote preview path remain unchanged. Preserve the notification preference, OS permission and once-per-rise handling. Explicit local Storage links rely on the local selection rule in the separate cleanup Inbox change.

NOT RUN: builds, tests, rendered checks and CI pending the shared machine slot.

## Dependency and scope

The first disk draft at `2dfb2f78f437` uses the explicit local scope from the Inbox change at `82092c1fef47`. The standalone base would default to the only remote if a fleet omitted the local machine. The separate `goat2_disk-notices-e2` branch starts from the Inbox head. The local links in the warning and OS notification both use the explicit Storage selection for mixed and remote-only fleets. Retain the older behavior for an unspecified selection.

PR #7869 at `1a966249fd63` modifies `apps/web/src/StorageSettingsScreen.tsx` and queued edits in `apps/web/src/threads/thread-mode/ThreadColumn.tsx`. The disk change leaves the former alone. Source comparison found no overlapping hunks in the latter. The storage regression exercises machine changes, low space, critical pressure, offline readings and recovery.
