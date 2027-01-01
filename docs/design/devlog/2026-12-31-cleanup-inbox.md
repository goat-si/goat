# Worktree cleanup previews in Inbox

Base `fdf5020d277546f37dc11bd88f3a2c9fbf56e843` on `goat2_cleanup-inbox`. Independent of the update control.

At GOAT 1 `916b5ccc1b2`, `apps/web/src/components/WorktreeCleanupNotice.tsx:49-66` marked a preview seen while posting a toast. The GOAT 2 host at `crates/goat2-host-worktree/src/worktree/cleanup_preview.rs:205-247` distinguishes the 72-hour unseen window from the 24-hour window after acknowledgement. Keep those rules unchanged.

The Inbox summary, list and detail share the local preview with the existing connection and permission gates. An explicit press on the warning in a visible, focused document submits the displayed preview id. The local feed also checks for replacement before dispatch. Plan review identified that the earlier Settings scope could point to a remote machine, so the link clears that scope. Existing requests keep their place ahead of the new notice.

A demo feed observer counted one seen request on startup at the base. All three changed unit expectations failed there. At `82092c1fef47`, 177 targeted web tests passed. The 11 browser cases passed after directing test screenshots to the project output folder and selecting the available headless browser through the repository configuration. Final head evidence is recorded in the PR.

NOT RUN: real worktree deletion. The fixture never issues a cleanup confirmation.

Source review at `1b78d93b5cd7` found an implicit remote fallback and stale browser expectations. An explicit empty scope for the Storage tab now targets the local host even in a remote-only fleet. An unspecified scope still follows normal fleet selection. The Inbox action is keyed by cleanup connection generation and preview id. A callback from a retired connection cannot replace the current report.

At the base, `apps/web/src/state/environments.ts:232-234` returns only the local identity. The command in `apps/web/src/state/server.ts:613-623` rejects other targets, and `packages/goat2-client/src/feedCommands.ts:419-426` sends no machine id. The existing remote report and guidance in `apps/web/src/StorageSettingsScreen.tsx:490-509` remain available. No remote acknowledgement is routed to the local host.
