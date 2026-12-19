# Native iOS Files: pass-9 rows and the #6651 fix-check P2s

Branch `goat2_nt_ios_s6g_media_grant_p2` (PR #6666), base `goat2_native_ios_trunk`.

## Fix-check P2s from #6651

- Copy image and Save or share check cancellation again after the second read-grant await, so leaving the screen copies or shares nothing (RN `state/mediaActions.ts:138-140`). Red-first: `FileMediaActionsTests.testLeavingDuringTheSecondGrantCheckCopiesAndSharesNothing` failed at `:362`.
- A failed reload still refreshes the read grant. Red-first: `FilesPresentationTests.testAFailedReloadStillRefreshesTheReadGrant` failed at `:282`.

## Pass-9 rows (appendix O1)

- O1-6651-03: Copy relative path is offered only for a file inside the workspace root, porting RN `mediaFileReference` (`runtime/mediaReference.ts:33-58`). Red-first at `FileMediaReferenceTests.swift:48-49`. Disproved half: "initialise synchronously" does not match RN, which builds `mediaSource` only after metadata resolves and an asset resource exists (`ThreadFilesRouteScreen.tsx:636-641,650-655`) and shows plain Copy path until then, as native does.
- O1-6651-04: the asset URL is resolved in Source mode too, before the text, so Open in Safari and Open PDF stay (`:636-649,683-686,826-849`). Red-first at `FilesPresentationTests.swift:295,300`.
- O1-6651-02: image media actions on touch and hold, with the RN hint (`WorkspaceFileImagePreview.tsx:31-40`), through one shared `fileMediaActionsMenu` modifier that the video poster also uses.
- O1-6651-08: menu symbols and an inline Preview / Source section (`ThreadFilesHeaders.tsx:121-138`, `ThreadFilesRouteScreen.tsx:751-863`).
- O1-6651-10: the disconnected notice names the machine, and Retry now reconnects it while retrying (`WorkspaceFilePreviewError.tsx:20-41`).
- O1-6651-01: the Files screen accepts `FileInspectorControls` (Return to chat, Show/Hide file navigator, `ThreadFilesHeaders.tsx:96-118`). The shell passes them when it mounts the inspector column, so this is the shell's hook.
- O1-6651-07 and O1-6651-09 (worker): one alert owner for video media actions, and a first-frame poster with its aspect ratio (`MediaVideoPlayer.tsx:302-309`).
