# Additional working folders for one chat

Base revision: `def37a42ed3c1632db5c97104cb2d8b177e4a346`.

In a new chat, select a primary project and choose **Additional folders** under the composer. Check existing project folders or enter absolute folder paths. On desktop, **Browse…** opens the system directory picker and accepts several folders at once. Review the checked paths and send the first message. The workspace section of the started thread lists its additional folders.

[Decision Log]

- Purpose and intent: Let one local Codex or Claude session work across related folders, including folders the user has never registered as GOAT projects.
- Existing implementation and constraints: A project has one workspace root. Git controls, branch and worktree creation, and sidebar grouping all use that primary project. Other hosts can be older and may ignore an unfamiliar request field.
- Alternatives considered: Register each folder in the project catalog, change projects to own multiple roots, or carry the selected folders on a thread.
- Selected approach: Keep a primary working directory and pass the user-selected absolute directories in the optional `start_thread.additionalWorkspaceRoots` field. The new-chat toolbar reads the connected host’s `multiFolderThreads` capability and selected provider driver. It uses one host request for the entire selection.
- Rationale: The thread is the lifetime of the access grant. A new chat can choose different folders without changing shared project metadata or creating repositories. Electron’s existing directory picker can return multiple paths using its standard multi-selection option.
- Benefits, tradeoffs and effects: Selected paths remain in a failed draft for correction. A successful start clears the draft selection, as does switching machines. The details panel reads `engine.additionalWorkspaceRoots` from the started thread. Hosts without the capability and providers without native support have no multi-folder start control.

## How the host and engines use the folders

The host resolves the input on its own filesystem through `fs_gate`. Each path must be an existing absolute directory. Canonical paths let the host recognize the same directory selected through different aliases and deduplicate it. The thread stores the resulting list in its `EngineConfig`, giving a resumed session the same scope as its initial run.

Codex receives the primary workspace followed by the additional roots in `runtimeWorkspaceRoots` on `thread/start` and `thread/resume`. Workspace-write turns add those extra paths to `writableRoots`. Read-only turns retain their read-only sandbox. Claude Code receives a separate `--add-dir` argument for each additional directory. This preserves the provider's selected permission mode.

## Implementation and checks

- Desktop directory chooser: `apps/desktop/src/mainIpcHandlers.ts` and `apps/desktop/src/preload.cts`. The original single-folder calls are still used for clone destinations and project editing.
- Renderer selection and request: `apps/web/src/v1/seam/goat2/NewThreadFolderPicker.tsx`, `apps/web/src/v1/seam/goat2/newThreadDraft.ts`, `apps/web/src/threads/thread-mode/ThreadColumn.tsx`.
- Chromium regression: `apps/web/e2e/add-project.spec.ts` exercises native picker results, cancellation, removal, manual entry and the final single start request. All four tests passed, including the started chat’s folder list and a clean subsequent draft. The suite stubs the native dialog and uses the fake host.
- Unit coverage: 59 web tests and eight shared client tests passed, covering draft reset and deduplication, native bridge compatibility, the host capability feed, fake-host status, catalog parity and existing new-chat controls. Full web TypeScript checks (main and lifted v1), desktop and shared client TypeScript checks passed. The nine locale catalogs and the React Compiler check for the six affected renderer files passed.
- The Rust host and Codex regression tests passed. Reopening the thread store recovered the original cwd and both duplicate filtering and directory validation held. The Codex wire harness observed the primary and additional roots on start and resume.
- A separate built host with an isolated data directory refused a missing path and persisted two distinct secondary roots on one chat. The restarted Electron development window reconnected to Vite and its live host advertised multi-folder support. The contract generation checks, repository ratchets, and desktop build passed.
- The Claude wire replay test passed with the approval-required fixture. The fake CLI observed each selected folder as a separate argument, including a folder with a space in its name. These provider tests run locally without submitting a paid model turn.
