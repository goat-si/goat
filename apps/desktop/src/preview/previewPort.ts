// GOAT 2 (new, lane P3-B plan D1): what the preview modules need from Electron and the clock, injected so
// node:test runs them with fakes and never imports electron. main.ts passes the real ones.
export interface PreviewPort {
  /** electron webContents.fromId. */
  readonly fromId: (webContentsId: number) => Electron.WebContents | null | undefined;
  readonly platform: NodeJS.Platform;
  /** Milliseconds since the epoch (v1 Clock.currentTimeMillis). */
  readonly now: () => number;
  readonly setTimeout: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
  /** desktop.log (v1 Effect.logWarning / logDebug). */
  readonly log: (line: string) => void;
}
