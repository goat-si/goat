// Use the packaged version stamp to avoid spawning a child on startup. Older bundles
// and dev checkouts query the host asynchronously.
import { execFile } from "node:child_process";

export type HostVersionCommand = (hostBinary: string, timeoutMs: number) => Promise<string>;

export const HOST_VERSION_TIMEOUT_MS = 5_000;

export function buildInfoHostVersion(build: { readonly hostVersion?: unknown }): string | null {
  const value = build.hostVersion;
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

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

// An unknown version tells the supervisor and CLI links to skip version comparisons.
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
