// The version of the goat2-host this app ships (P4-A, Part 4 desktop boot). Packaged builds carry it in build-info.json
// (`hostVersion`, written by apps/desktop/scripts/write-build-info.ts and checked against the bundled binary there),
// so startup reads it from the file main already parsed and never runs the host binary. Only a build-info.json without
// it (an unpackaged dev checkout, a bundle that predates the writer) asks `goat2-host version`, asynchronously, so the
// main process never blocks on a child before its first window.
import { execFile } from "node:child_process";

/** Runs `<hostBinary> version` and resolves its stdout; rejects on a spawn failure, a non-zero exit or the timeout. */
export type HostVersionCommand = (hostBinary: string, timeoutMs: number) => Promise<string>;

export const HOST_VERSION_TIMEOUT_MS = 5_000;

/** build-info.json's `hostVersion` when it is a non-empty string, else null (absent, empty or not a string). */
export function buildInfoHostVersion(build: { readonly hostVersion?: unknown }): string | null {
  const value = build.hostVersion;
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

/** `goat2-host version` prints one JSON object; its `version` string, else null. */
export function parseHostVersionOutput(out: string): string | null {
  try {
    const value = JSON.parse(out) as { version?: unknown } | null;
    return typeof value?.version === "string" && value.version.length > 0 ? value.version : null;
  } catch {
    return null;
  }
}

export const execHostVersion: HostVersionCommand = (hostBinary, timeoutMs) =>
  new Promise((resolve, reject) => {
    execFile(hostBinary, ["version"], { encoding: "utf8", timeout: timeoutMs, windowsHide: true }, (error, stdout) => {
      if (error) reject(error);
      else resolve(stdout);
    });
  });

export interface ShippedHostVersion {
  readonly version: string | null;
  readonly source: "build-info" | "host-binary" | "unknown";
}

/**
 * The shipped host's version: build-info.json's `hostVersion` at once, else the async `goat2-host version` answer,
 * else null (the supervisor and the CLI links then skip the version comparison, as before). Never throws.
 */
export async function resolveShippedHostVersion(input: {
  readonly build: { readonly hostVersion?: unknown };
  readonly hostBinary: string;
  readonly run?: HostVersionCommand;
  readonly timeoutMs?: number;
}): Promise<ShippedHostVersion> {
  const stamped = buildInfoHostVersion(input.build);
  if (stamped !== null) return { version: stamped, source: "build-info" };
  try {
    const out = await (input.run ?? execHostVersion)(input.hostBinary, input.timeoutMs ?? HOST_VERSION_TIMEOUT_MS);
    const version = parseHostVersionOutput(out);
    return version === null ? { version: null, source: "unknown" } : { version, source: "host-binary" };
  } catch {
    return { version: null, source: "unknown" };
  }
}
