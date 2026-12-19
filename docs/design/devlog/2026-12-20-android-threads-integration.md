# Android Threads integration

Plan: merge the Android trunk and Bots shared fleet implementation, share the shell fleet selection,
then restore slim-row metadata and localize row labels. Verify the four requested unit-test flavors,
headless Light/Dark contact sheets, both assemblies, and the discipline check before pushing.

Integration audit: the trunk supplies the live-client and pull-request work; Bots owns the fleet and
shell implementation. Preserve Threads hooks and RN row behavior (`apps/mobile/src/features/threads/
thread-list-v2-items.tsx:990-1043,1311-1367`). Trunk merge: `81476904f8`; Bots merge: `2f723acf96`.
The focused regression was queued before implementing shared selection.

NOT RUN: current-head unit suites, assemblies, contact sheets, visual inspection and discipline check.
