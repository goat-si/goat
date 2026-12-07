import { spawn, type ChildProcess } from "node:child_process";
import { randomBytes } from "node:crypto";
import { createServer } from "node:net";
import { fakeSdkPath, loadSdk } from "../../sdkLoader.ts";
import { HelperError, type InitializeSkills, type LaunchSpec } from "../../protocol.ts";
import { resolveOpenCodeConfigContent } from "./openCodeConfigContent.ts";
import {
  ADDR_IN_USE_PATTERN,
  mergePlatformEnv,
  resolveOpenCodeLaunch,
  terminateChildProcessTree,
} from "./windowsBinary.ts";

export type Sdk = typeof import("@opencode-ai/sdk/v2") & {
  // Only the injected test SDK implements this process substitute.
  startFakeServer?: () => Promise<{ url: string; password?: string; close(): void; onExit?(callback: () => void): void }>;
};
export async function sdk(): Promise<Sdk> {
  return loadSdk<Sdk>("opencode", "@opencode-ai/sdk/v2");
}

export interface Server {
  url: string;
  password: string;
  external?: boolean;
  close(): Promise<void>;
  onExit(callback: () => void): void;
}

export interface OpenCodeServerTarget {
  readonly serverUrl?: string | null;
  readonly serverPassword?: string | null;
  readonly skills?: InitializeSkills | null;
}

export function externalServerUrl(target?: OpenCodeServerTarget): string | undefined {
  const trimmed = target?.serverUrl?.trim();
  return trimmed && trimmed.length > 0 ? trimmed : undefined;
}

export function basicAuthHeader(password: string): string {
  return `Basic ${Buffer.from(`opencode:${password}`, "utf8").toString("base64")}`;
}

/** Both the raw password and its UTF-8 Basic auth base64 token, for host-output redaction. */
export function passwordRedactionSecrets(password: string | null | undefined): string[] {
  if (!password) return [];
  const token = Buffer.from(`opencode:${password}`, "utf8").toString("base64");
  return [password, token];
}

// OpenCodeRuntime.ts:565-575: choose a free loopback port before starting the CLI.
async function freePort(): Promise<number> {
  const listener = createServer();
  return new Promise((resolve, reject) => {
    listener.once("error", reject);
    listener.listen(0, "127.0.0.1", () => {
      const address = listener.address();
      if (!address || typeof address === "string") { listener.close(); reject(new Error("no port")); return; }
      listener.close((error) => error ? reject(error) : resolve(address.port));
    });
  });
}

// Adapted from OpenCodeRuntime.ts:559-680,791-825 at 916b5ccc1b2. In external-server mode,
// connects directly to `serverUrl` without spawning a child process and never terminates it on
// close(). In local mode, the child inherits the helper process group for cleanup.
export async function startServer(
  module: Sdk,
  cwd: string,
  launch: LaunchSpec | null,
  target?: OpenCodeServerTarget,
): Promise<Server> {
  const extUrl = externalServerUrl(target);
  if (extUrl) {
    const parsed = URL.parse(extUrl);
    if (!parsed || (parsed.protocol !== "http:" && parsed.protocol !== "https:")) {
      throw new HelperError("start_failed", "The OpenCode server URL is not a valid http:// or https:// URL.");
    }
    // Never fall back to inherited OPENCODE_SERVER_PASSWORD in external mode (v1 OpenCodeRuntime.ts:79-81).
    const password = target?.serverPassword ?? "";
    return {
      url: extUrl,
      password,
      external: true,
      onExit() { /* external server lifecycle is not owned by GOAT */ },
      async close() { /* never terminate an external server */ },
    };
  }
  if (fakeSdkPath("opencode") && module.startFakeServer) {
    const server = await module.startFakeServer();
    return { url: server.url, password: server.password ?? "", close: async () => server.close(), onExit: (callback) => server.onExit?.(callback) };
  }
  const environment = mergePlatformEnv(process.env, launch?.env);
  const password = environment.OPENCODE_SERVER_PASSWORD || randomBytes(32).toString("base64url");
  const childEnv = mergePlatformEnv(environment, {
    OPENCODE_SERVER_PASSWORD: password,
    OPENCODE_CONFIG_CONTENT: resolveOpenCodeConfigContent(launch?.env, process.env, target?.skills?.skillDirs),
  });
  const maxAttempts = 3;
  for (let attempt = 0; attempt < maxAttempts; attempt++) {
    const port = await freePort().catch(() => { throw new HelperError("start_failed", "OpenCode could not select a loopback port"); });
    let resolved: ReturnType<typeof resolveOpenCodeLaunch>;
    try {
      resolved = resolveOpenCodeLaunch(
        launch?.binary || "opencode",
        [...(launch?.args ?? []), "serve", "--hostname=127.0.0.1", `--port=${port}`],
        childEnv,
      );
    } catch {
      throw new HelperError("start_failed", "OpenCode server could not start");
    }
    const child: ChildProcess = spawn(resolved.command, [...resolved.args], {
      cwd,
      env: childEnv,
      windowsHide: true,
      windowsVerbatimArguments: Boolean(resolved.windowsVerbatimArguments),
      stdio: ["ignore", "pipe", "pipe"],
    });
    let closing = false;
    let exited = false;
    let stderrBuf = "";
    let onExit: (() => void) | undefined;
    child.on("exit", () => { exited = true; if (!closing) onExit?.(); });
    child.on("error", () => { if (!closing) onExit?.(); });
    const stderrStream = child.stderr;
    const stderrEnded = stderrStream
      ? new Promise<void>((resolve) => {
          stderrStream.once("end", resolve);
          stderrStream.once("close", resolve);
        })
      : Promise.resolve();
    const collectStderr = (chunk: Buffer) => {
      stderrBuf = (stderrBuf + chunk.toString("utf8")).slice(-4096);
    };
    stderrStream?.on("data", collectStderr);
    try {
      const url = await new Promise<string>((resolve, reject) => {
        let buffer = "";
        const timer = setTimeout(() => reject(new Error("timeout")), 15_000);
        const done = (error?: Error, value?: string) => {
          clearTimeout(timer);
          child.stdout?.off("data", read);
          child.off("error", failed);
          child.off("exit", ended);
          if (error || !value) reject(error); else resolve(value);
        };
        const read = (chunk: Buffer) => {
          buffer = (buffer + chunk.toString()).slice(-16_384);
          const match = /opencode server listening[^\r\n]*\bon\s+(https?:\/\/[^\s]+)(?=\r?\n)/.exec(buffer);
          if (match?.[1]) done(undefined, match[1]);
        };
        const failed = () => done(new Error("spawn"));
        const ended = () => done(new Error("exit"));
        child.stdout?.on("data", read); child.once("error", failed); child.once("exit", ended);
      });
      stderrStream?.off("data", collectStderr);
      stderrStream?.resume();
      child.stdout?.resume();
      return {
        url, password, external: false,
        onExit(callback) { onExit = callback; if (exited && !closing) callback(); },
        async close() {
          closing = true;
          if (exited) return;
          await new Promise<void>((resolve) => {
            const timer = setTimeout(() => { child.kill("SIGKILL"); }, 2000);
            child.once("exit", () => { clearTimeout(timer); resolve(); });
            const { escalatedImmediately } = terminateChildProcessTree(child);
            if (escalatedImmediately && exited) {
              clearTimeout(timer);
              resolve();
            }
          });
        },
      };
    } catch (error) {
      closing = true;
      if (!exited) terminateChildProcessTree(child, true);
      if (attempt + 1 < maxAttempts && error instanceof Error && error.message === "exit") {
        let drainTimer: ReturnType<typeof setTimeout> | undefined;
        await Promise.race([
          stderrEnded,
          new Promise<void>((resolve) => {
            drainTimer = setTimeout(resolve, 200);
            drainTimer.unref?.();
          }),
        ]);
        if (drainTimer) clearTimeout(drainTimer);
        stderrStream?.off("data", collectStderr);
        if (ADDR_IN_USE_PATTERN.test(stderrBuf)) {
          continue;
        }
      } else {
        stderrStream?.off("data", collectStderr);
      }
      throw new HelperError("start_failed", "OpenCode server could not start");
    }
  }
  throw new HelperError("start_failed", "OpenCode server could not start");
}

export function client(module: Sdk, server: Server, cwd: string) {
  return module.createOpencodeClient({ baseUrl: server.url, directory: cwd, throwOnError: true,
    ...(server.password ? { headers: { Authorization: basicAuthHeader(server.password) } } : {}),
  });
}

function isAuthStatus(error: unknown): boolean {
  if (!error || typeof error !== "object") return false;
  const record = error as { status?: unknown; statusCode?: unknown; response?: { status?: unknown }; cause?: unknown };
  const status = record.status ?? record.statusCode ?? record.response?.status;
  if (status === 401 || status === 403) return true;
  if (record.cause && record.cause !== error) return isAuthStatus(record.cause);
  return false;
}

// OpenCodeRuntime.ts:160-195: trust the running server's health, not only the CLI probe.
export async function verifyServerVersion(api: ReturnType<typeof client>): Promise<string> {
  let health: Awaited<ReturnType<typeof api.global.health>>;
  try {
    health = await api.global.health({ signal: AbortSignal.timeout(5_000) });
  } catch (error) {
    if (isAuthStatus(error)) {
      throw new HelperError("start_failed", "OpenCode server rejected authentication. Check the server URL and password.");
    }
    throw error;
  }
  if (!health.data?.healthy || !/^1\.\d+\.\d+(?:[-+][\w.-]+)?$/.test(health.data.version)) {
    throw new HelperError("start_failed", "OpenCode 1.x server version could not be verified");
  }
  return health.data.version;
}
