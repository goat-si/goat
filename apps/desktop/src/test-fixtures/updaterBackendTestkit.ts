import { createHash, sign, type generateKeyPairSync } from "node:crypto";
import type { RunningWorkPort } from "../updates/DesktopUpdates.ts";
import type { UpdaterIpcEvent, UpdaterIpcMain } from "../updates/DesktopUpdaterIpc.ts";
import type { UpdateFeedManifest } from "../updates/ElectronUpdaterAdapter.ts";

/** Shared doubles for desktopUpdateBackend tests: an in-memory ipcMain, idle work, and a signed update feed. */
export class FakeIpcMain implements UpdaterIpcMain {
  readonly handlers = new Map<string, (event: UpdaterIpcEvent, ...args: unknown[]) => unknown>();

  handle(
    channel: string,
    listener: (event: UpdaterIpcEvent, ...args: unknown[]) => unknown,
  ): void {
    this.handlers.set(channel, listener);
  }

  removeHandler(channel: string): void {
    this.handlers.delete(channel);
  }

  async invoke(channel: string, event: UpdaterIpcEvent, ...args: unknown[]): Promise<unknown> {
    const handler = this.handlers.get(channel);
    if (handler === undefined) throw new Error(`No handler for ${channel}`);
    return handler(event, ...args);
  }
}

export function makeIdleWork(): RunningWorkPort & { dispose(): void; disposed: boolean } {
  const work = {
    disposed: false,
    count: () => 0,
    subscribe: () => () => undefined,
    refresh: async () => 0,
    dispose: () => {
      work.disposed = true;
    },
  };
  return work;
}

function sha256Hex(payload: Buffer): string {
  return createHash("sha256").update(payload).digest("hex");
}

export function makeSignedFixture(
  payload: Buffer,
  options: {
    readonly version?: string;
    readonly fileName?: string;
    readonly signWith?: ReturnType<typeof generateKeyPairSync>["privateKey"] | null;
    readonly signatureOverride?: string;
  } = {},
): {
  readonly manifest: UpdateFeedManifest;
  readonly fetch: typeof globalThis.fetch;
} {
  const version = options.version ?? "1.2.0";
  const fileName = options.fileName ?? `goat2-${version}.dmg`;
  const signature =
    options.signatureOverride !== undefined
      ? options.signatureOverride
      : options.signWith
        ? sign(null, payload, options.signWith).toString("base64")
        : undefined;
  const manifest: UpdateFeedManifest = {
    version,
    url: `https://updates.example.com/files/${fileName}`,
    sha256: sha256Hex(payload),
    size: payload.byteLength,
    fileName,
    releaseNotes: "- feat: verified update",
    ...(signature !== undefined ? { signature } : {}),
  };
  const fetchImpl: typeof globalThis.fetch = async (input) => {
    const url = String(input);
    if (url.endsWith(".json")) {
      return new Response(JSON.stringify(manifest), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    return new Response(new Uint8Array(payload), {
      status: 200,
      headers: { "content-length": String(payload.byteLength) },
    });
  };
  return { manifest, fetch: fetchImpl };
}
