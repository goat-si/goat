export interface PreviewNativeImage {
  toPNG(): Uint8Array;
  isEmpty?(): boolean;
  getSize?(): { width: number; height: number };
  resize?(options: { width?: number; height?: number; quality?: "good" | "better" | "best" }): PreviewNativeImage;
}

export interface PreviewPort {
  readonly fromId: (webContentsId: number) => Electron.WebContents | null | undefined;
  readonly platform: NodeJS.Platform;
  /** The run of this desktop that the host knows, for every manager on this port. */
  readonly epoch?: string;
  readonly windowInBackground?: (contents: Electron.WebContents) => boolean;
  /** An action of the app's menu on macOS, by its system name. */
  readonly sendAppAction?: (action: string) => void;
  /** Milliseconds since the epoch (v1 Clock.currentTimeMillis). */
  readonly now: () => number;
  readonly setTimeout: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
  readonly log: (line: string) => void;
  readonly imageFromBuffer?: (buffer: Uint8Array) => PreviewNativeImage;
}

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
