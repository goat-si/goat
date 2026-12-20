# Android Threads integration

Plan: merge the Android trunk and Bots shared fleet implementation, share the shell fleet selection,
then restore slim-row metadata and localize row labels. Verify the four requested unit-test flavors,
headless Light/Dark contact sheets, both assemblies, and the discipline check before pushing.

Integration audit: the trunk supplies the live-client and pull-request work; Bots owns the fleet and
shell implementation. Preserve Threads hooks and RN row behavior (`apps/mobile/src/features/threads/
thread-list-v2-items.tsx:990-1043,1311-1367`). Trunk merge: `81476904f8`; Bots merge: `2f723acf96`.
The focused regression was queued before implementing shared selection.

NOT RUN: current-head unit suites, assemblies, contact sheets, visual inspection and discipline check.

The Bots fleet store and its preference file are the shared source of truth. A focused test was
written against the proposed shared-store constructor before the implementation; its wrapper run
is pending. Slim shelf rows now reuse the metadata line, including the history archive state from
`thread-list-v2-items.tsx:985-1034`. Status, wake, queue, pin and PR labels have resource entries
for all nine Android locales. The locale XML files parse and have matching keys; these static checks
are not Android compilation or UI evidence.
