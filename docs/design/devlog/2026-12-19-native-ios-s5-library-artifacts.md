# Native iOS S5: Library tab and Artifacts browser (2026-12-19)

Lane S5, branch `goat2_nt_ios_s5_library_artifacts`, base `goat2_native_ios_trunk` 515bb36fae.
Tickets: TICKET-05, TICKET-12 (Library part), U1-24, U1-35 (Library), U2-29..U2-35, U5-42, U5-43.

## What changed
- Library (`apps/mobile-ios/Sources/Features/Library/`): RN `LibraryTabScreen.tsx` behaviour. Opens on Memory
  (`:132`), per-segment search copy (`:339-351`), Files lists projects with "{workspaceRoot} · N threads"
  (`:547-591`), Memory mounts a port of `HostMemoryBrowser.tsx` (connect, unavailable, loading, error, list, folder,
  reader with fact badges) or the denied card when capabilities are known off (`:451-478,636-698`), Artifacts mounts
  the artifacts browser (`:511-546`). Machine chip: one machine is static, several open Machines, none opens Add
  Environment (`:274-279,418-447`). No pull to refresh. Library-only machine pick remembered under
  `goat.library.machine.v1`.
- Artifacts (`Features/Artifacts/`): RN `artifactsModel.ts` model, `ArtifactsBrowser.tsx` list and viewer, pushed
  Artifact screen (`ArtifactViewerScreen.tsx`), Share / Versions / More sheets (U5-42, U5-43). The 10F view model,
  preview service and record-based turn item init are gone; turn types moved unchanged to `TurnArtifactModels.swift`.
- Client seams `GoatLibraryClientProtocol` and `GoatArtifactsClientProtocol`. A core client opts in by conforming.
  Without one the Library shows RN's own answers for a session that lacks the methods.
- Hook outside ownership: `Features/Workspace/WorkspaceViewModel.swift` `librarySegment` default `.memory`.

## Decisions
- Projects call is non-throwing: RN reads projects from a synced atom with no error path.
- Unattached capabilities answer `[]` (session exists, method missing) so a connected machine shows the denied card,
  as RN does; a machine that is not online shows "Connect to {machine} to browse memory".
- No artifact cache on iOS yet: disconnected shows the connect card and every shown list is Live.
- Pure grouping and reader rules are Swift (`HostMemoryModels.swift`, `HostMemoryReader.swift`,
  `ArtifactsModels.swift`). The charter puts rules in `goat2-client-core`; they move there with the FFI calls.
- Project Files stays the existing Files sheet: `FilesBrowserView` wraps its own `NavigationStack`, so it cannot be
  pushed until the Files rebuild (TICKET-18).

## Audits and reviews
- Plan audit: codex xai/grok-4.7 high, FAIL with 6 P1, folded or rebutted in
  `devlog/_plan/261219_s5_library_artifacts/010_phase1.md` (local plan unit).
- Code review round 1: FAIL with 3 P1. Fixed: a superseded memory reconnect closed the reader (connection
  generation, red test `testADisconnectDuringAReconnectKeepsTheReaderPlace`). Rebutted: a missing artifact in the
  pushed screen shows RN's list error card (`ArtifactsBrowser.tsx:252-256,300-302`). Routed to lane S1: the iPad split
  column has no push host (`LibraryDestinations.openArtifact`). P2s fixed (transition rows, start token, RN codes).
- Code review round 2: PASS.
- Pass-3 delta rows P3B-06..12 covered; P3B-13 and P3B-14 are not portable yet (see below). P3E-01 is the Files browser
  tree, not the Library: RN Library rows use SF Symbols (`LibraryTabScreen.tsx:569`, `HostMemoryBrowser.tsx:588,613`).

## Verification
- After merging trunk 81430ee43d: `swift test` 513 tests, 0 failures, 5 skipped (opt-in renders); NativeDesignGateTests passed.
- `swift build -Xswiftc -warnings-as-errors --build-tests`: exit 0.
- `xcodebuild build -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator'`: exit 0.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- Red first: `testLibraryOpensOnMemoryLikeRN` fails on the old `.files` default ("files" is not equal to "memory").
- Red first: `testADisconnectDuringAReconnectKeepsTheReaderPlace` fails without the guard (reader ends "idle").
- Evidence: `LibraryRenderTests` on the iOS Simulator runtime (UIHostingController, headless), 19 states in Light and
  Dark, uploaded to #6532 with `scripts/pr-evidence-upload.sh`.
- NOT RUN: iPad split-shell push of the Artifact screen; app-level simulator capture (no app target in the package).

## Not ported (needs a core call or a model field)
- Artifact offline cache (`artifactsCache.ts`, `useArtifactCache.ts`): "Cached copy" badge and offline reading.
- Remote machine keys (`parseRemoteMachineKey`): "Files/Memory/Artifacts are not available for this machine."
- GOAT 1 `MobileBotLibrary` / `MobileBotMemory` (gated on `goatBotLibrary` / `goatBotNotes` server capabilities).
- Machine ordering by pin rank and latest activity (no such fields on `MachineSummary`).

## Pass 4 (coordinator parity pass, P4S3)
- P4S3-04: the Files sheet fallback is gone. Project rows target RN `ProjectFiles` (`.projectFiles(environmentId:projectId:)`)
  and offer no tap while it has no screen. BLOCKED on registration: the trunk files browser is a self-contained sheet
  (own `NavigationStack`, Done) whose client takes a thread (`loadFilesSnapshot(threadID:dirPath:)`), not a project root.
- `ArtifactViewer` is registered (partial: only routes that name an artifact draw) in
  `App/Navigation/GoatAppDestinations.swift` and pushed through the navigator with RN params, which also fixes the iPad
  push. Listed records reach the viewer from an in-memory record cache.
- Add Environment controls (zero-machine chip, pair card "Scan QR code") hide while `SettingsEnvironmentNew` is
  unregistered. Retry loading artifacts hides for a core client without artifact calls.
- Review: codex gpt-6.1-terra xhigh, PASS-WITH-FIXES (two P2s fixed).
- Checks: `swift test -j 4` 605 tests, 0 failures, 7 skipped; check-discipline 0 findings; renders re-uploaded.
