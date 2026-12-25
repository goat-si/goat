// GOAT 2 (new, lane P3-B plan D1): what the preview modules need from Electron and the clock, injected so
// node:test runs them with fakes and never imports electron. main.ts passes the real ones.
export interface PreviewNativeImage {
  toPNG(): Uint8Array;
  isEmpty?(): boolean;
  getSize?(): { width: number; height: number };
  resize?(options: { width?: number; height?: number; quality?: "good" | "better" | "best" }): PreviewNativeImage;
}

export interface PreviewPort {
  /** electron webContents.fromId. */
  readonly fromId: (webContentsId: number) => Electron.WebContents | null | undefined;
  readonly platform: NodeJS.Platform;
  /** Whether the window holding this guest is behind another one (backgroundPointerGuard.ts). */
  readonly windowInBackground?: (contents: Electron.WebContents) => boolean;
  /** Milliseconds since the epoch (v1 Clock.currentTimeMillis). */
  readonly now: () => number;
  readonly setTimeout: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
  /** desktop.log (v1 Effect.logWarning / logDebug). */
  readonly log: (line: string) => void;
  /** Optional electron nativeImage.createFromBuffer for resizing CDP PNG fallback captures. */
  readonly imageFromBuffer?: (buffer: Uint8Array) => PreviewNativeImage;
}

/**
 * Where screenshots go and the Electron calls around them (lane P3-B plan 2a): v1 environment.browserArtifactsDir
 * (DesktopEnvironment.ts:244, <state dir>/browser-artifacts; GOAT 2: <userData>/browser-artifacts), v1's
 * FileSystem, SecureRandom, shell.showItemInFolder, nativeImage.createFromPath and clipboard.write.
 */
export interface PreviewArtifactPort {
  readonly directory: string;
  readonly makeDirectory: (directory: string) => Promise<void>;
  /** flag "wx" (recordings, v1 Manager.ts:3157): never replace an existing file. */
  readonly writeFile: (filePath: string, data: Uint8Array, options?: { readonly flag?: "wx" }) => Promise<void>;
  readonly randomUUID: () => string;
  readonly showItemInFolder: (filePath: string) => void;
  readonly loadImage: (filePath: string) => { isEmpty(): boolean; toPNG(): Uint8Array };
  readonly writeClipboardPng: (png: Uint8Array) => Promise<void>;
}
