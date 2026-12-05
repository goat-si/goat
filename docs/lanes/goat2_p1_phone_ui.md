# P1 phone verification · 2026-12-05

All seven reported behaviors already had fixes on the fetched integration tip, `91612e6346170d8d1dd1d94ff215e74bd830262f`. The mobile and runtime regressions passed on that revision. This lane contributes verification only.

GOAT 1 references below are from `origin/dev` at `98ff572b9c2c`. Mobile filenames refer to `apps/mobile/src/features/threads/` unless another directory is given.

| Report | What the GOAT 2 tests show | GOAT 1 behavior |
| --- | --- | --- |
| Two status rows | A waiting child, watched PR and queued message share one capsule with one Stop. Tasks and goal banners stay separate. `ComposerStatusBanners.test.tsx:709`, `:929` | Pending work feeds the capsule in `ThreadDetailScreen.tsx:522`. The capsule lays out its segments in `floating-working-control.tsx:72`. |
| Mark all as read | Both local and remote unread rows clear. A refused remote update restores that row. The wire request names the owning machine and observed sequence when the host supports it. `threadListV2.remotePriority.test.tsx:429`, `packages/v1/client-runtime/src/goat2/commandMethod.test.ts:1222` | The header visits each eligible thread in its own environment. `thread-list-v2-priority-header.tsx:50` |
| Priority rows | Status words, live duration and state colors render. Blue identifies needs-you. Remote rows omit the management footer and support Read and Stop. A host timer wake shows Woke and can be dismissed. `threadListV2.remotePriority.test.tsx:513`, `:700` | Priority rows show the status word and duration together. `thread-list-v2-items.tsx:914` |
| First send | The draft-to-host handoff preserves the body, feed and composer. Switching threads remounts them. `ThreadDetailScreen.body-remount.test.tsx:419` | GOAT 1 keyed the body by environment and selected thread ID. GOAT 2 preserves its mount key across the ID handoff. `ThreadDetailScreen.tsx:192` in GOAT 1 and `:212` in GOAT 2. |
| Inline tool images | An inline-only result displays from its data URL. An omitted image displays an unavailable message, and retry recovers from transient unavailability. `ThreadMarkdownImage.test.tsx:354`, `:379`, `:404` | GOAT 1 resolves tool-output resources through asset URL state and passes the URL to the image view. `ThreadMarkdownImage.tsx:336`, `:345`, `:355` |
| Add project | Creating a local project under a host-assigned ID opens its new-task draft without a timeout alert. `apps/mobile/src/features/projects/AddProjectScreen.test.ts:708` | The client chose the ID and waited for that ID in the project list. `apps/mobile/src/features/projects/use-create-project.ts:215` |
| Composer convenience | Selecting /status opens the thread status sheet. Other-harness skills expand in place. Repeated queries rank the previously picked item first. `use-composer-command-menu.parity.test.tsx:680`, `:698`, `:770` and `ComposerStatusSheet.test.tsx:74` | The mobile slash menu scored matching skills and appended them to commands. `use-composer-command-menu.ts:474` |

## Verification on Linux

```bash
pnpm --dir apps/mobile test ComposerStatusBanners.test.tsx FloatingWorkingControl.screen.test.tsx threadListV2.remotePriority.test.tsx ThreadDetailScreen.body-remount.test.tsx ThreadMarkdownImage.test.tsx src/state/assets.test.ts AddProjectScreen.test.ts ComposerStatusSheet.test.tsx mobileMentionUsageStore.test.ts use-composer-command-menu.parity.test.tsx --maxWorkers=2
pnpm --dir packages/v1/client-runtime test src/goat2/{commandMethod,mobileRpcMethods,shellProjection,shellMethod}.test.ts --maxWorkers=2
pnpm -r typecheck
pnpm check:ratchets
```

Mobile passed 81 tests across 10 files. Client runtime passed 78 tests across four files. Workspace typechecking and ratchets both passed.

NOT RUN: Side-by-side GOAT 1 and GOAT 2 Priority screenshots and a live desktop check after tapping Mark all as read. Mac Studio can check these with the shared GOAT Dev iPhone simulator and a paired peer.
