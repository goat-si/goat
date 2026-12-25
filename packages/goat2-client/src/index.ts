// Public surface of @goat2/client. Each domain lists its named exports in a
// sub-barrel under ./exports/; the modules below are re-exported whole.
// Export each name from one domain: two `export *` sources that bind the same
// name to different declarations are ambiguous, and TypeScript rejects them
// (TS2308).
export * from "./exports/cards.ts";
export * from "./exports/commands.ts";
export * from "./exports/composer.ts";
export * from "./exports/computerUse.ts";
export * from "./exports/connection.ts";
export * from "./exports/fleet.ts";
export * from "./exports/media.ts";
export * from "./exports/memory.ts";
export * from "./exports/mux.ts";
export * from "./exports/terminal.ts";
export * from "./exports/mobileMux.ts";
export * from "./exports/settings.ts";
export * from "./exports/subagents.ts";
export * from "./exports/threads.ts";
export * from "./hostClientCore.ts";
export * from "./hostClient/index.ts";
export * from "./hubPolicy.ts";
export * from "./defaultExecutionMachine.ts";
export * from "./onboarding/index.ts";
export * from "./videoInput.ts";
export * from "./audioInput.ts";
export * from "./mediaGen.ts";
export * from "./mediaLibrary.ts";
export * from "./mediaStudioStore.ts";
export * from "./mediaStudioDraft.ts";
export * from "./chunkedCow.ts";
export * from "./reactiveStore.ts";
export * from "./prWatchWake.ts";
export * from "./exhaustive.ts";
export * from "./artifactPins.ts";
export * from "./protectedSecret.ts";
export * from "./sandboxHardening.ts";
export * from "./docViewerSandbox.ts";
export * from "./usageLimitRecovery.ts";
export * from "./proactive.ts";
export type {
  AppLifecycleState,
  ClipboardPort,
  HostTransportPort,
  LifecyclePort,
  MediaPort,
  NetPort,
  NetReachability,
  PlatformHost,
  StoragePort,
  TimerPort,
} from "./ports.ts";
export * from "./threadGroups.ts";
export * from "./queueRpc.ts";
export * from "./goalControl.ts";
export * from "./persistence.ts";
export * from "./sideChatRpc.ts";
export * from "./preCompaction.ts";
export * from "./codexHooks.ts";
export * from "./branchTree.ts";
export { phoneWaitsUntilAway, withPhoneWaiting } from "./quietHours.ts";
