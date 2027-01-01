// A headless Chrome for tests of the Desktop browser code path, driven over its DevTools connection.
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { cleanHostTestEnv } from "../../test-fixtures/cleanTestEnv.ts";

export const CHROME = [
  process.env["GOAT2_TEST_CHROME"],
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/Applications/Chromium.app/Contents/MacOS/Chromium",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
  "/usr/bin/chromium-browser",
].find((path): path is string => typeof path === "string" && path.length > 0 && existsSync(path));

/** One page target's DevTools connection. */
export class Cdp {
  private nextId = 0;
  private readonly pending = new Map<number, { resolve: (v: unknown) => void; reject: (e: Error) => void }>();
  private readonly ws: WebSocket;
  private readonly listeners = new Set<(method: string, params: unknown) => void>();
  constructor(ws: WebSocket) {
    this.ws = ws;
    ws.addEventListener("message", (event) => {
      const msg = JSON.parse(String(event.data)) as { id?: number; result?: unknown; error?: { message?: string }; method?: string; params?: unknown };
      if (typeof msg.method === "string") for (const listener of [...this.listeners]) listener(msg.method, msg.params);
      const waiter = msg.id === undefined ? undefined : this.pending.get(msg.id);
      if (!waiter || msg.id === undefined) return;
      this.pending.delete(msg.id);
      if (msg.error) waiter.reject(new Error(msg.error.message ?? "cdp error"));
      else waiter.resolve(msg.result ?? {});
    });
  }
  static async connect(url: string): Promise<Cdp> {
    const ws = new WebSocket(url);
    await new Promise<void>((resolve, reject) => {
      ws.addEventListener("open", () => resolve(), { once: true });
      ws.addEventListener("error", () => reject(new Error("websocket error")), { once: true });
    });
    return new Cdp(ws);
  }
  send(method: string, params: Record<string, unknown> = {}): Promise<unknown> {
    this.nextId += 1;
    const id = this.nextId;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  onEvent = (listener: (method: string, params: unknown) => void): (() => void) => {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  };
  close(): void {
    this.ws.close();
  }
}

export async function launchChrome(dir: string): Promise<{ child: ChildProcess; browserWs: string }> {
  const executable = CHROME as string;
  const child = spawn(
    executable,
    // Without a basic password store the first request on Linux waits for the desktop's keyring, which may never answer.
    ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${dir}`, "--no-first-run", "--no-default-browser-check", "--password-store=basic", "--disable-gpu", "--disable-extensions", "about:blank"],
    { stdio: ["ignore", "ignore", "pipe"], env: cleanHostTestEnv() },
  );
  // The child proves it started with its DevTools line before anything is timed.
  const browserWs = await new Promise<string>((resolve, reject) => {
    let buffered = "";
    // discipline-allow: test-fixed-sleep upper bound on Chrome printing its ready line; the child proves it started before anything is timed
    const timer = setTimeout(() => reject(new Error("Chrome did not print its DevTools endpoint in 20s")), 20_000);
    child.stderr?.on("data", (chunk: Buffer) => {
      buffered += chunk.toString("utf8");
      const match = /DevTools listening on (ws:\/\/\S+)/.exec(buffered);
      if (match?.[1]) {
        clearTimeout(timer);
        resolve(match[1]);
      }
    });
    child.once("exit", () => reject(new Error("Chrome exited before it was ready")));
  });
  return { child, browserWs };
}

export type ChromePage = Pick<Cdp, "send" | "onEvent" | "close">;
export interface TestChrome {
  /** A new page on about:blank with a connection of its own; close() ends both. */
  readonly newPage: () => Promise<ChromePage>;
  readonly close: () => Promise<void>;
}

/** Starts Chrome with a throw-away profile; close() ends it and removes the profile. */
export async function launchTestChrome(): Promise<TestChrome> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-desktop-chrome-"));
  const { child, browserWs } = await launchChrome(dir);
  const http = browserWs.replace(/^ws:\/\//, "http://").replace(/\/devtools\/browser\/.*$/, "");
  return {
    async newPage() {
      const target = (await (await fetch(http + "/json/new?about:blank", { method: "PUT" })).json()) as { id: string; webSocketDebuggerUrl: string };
      const cdp = await Cdp.connect(target.webSocketDebuggerUrl);
      return {
        send: (method, params) => cdp.send(method, params),
        onEvent: cdp.onEvent,
        close: () => {
          cdp.close();
          void fetch(http + "/json/close/" + target.id).catch(() => undefined);
        },
      };
    },
    async close() {
      const gone = new Promise<void>((resolve) => child.once("exit", () => resolve()));
      child.kill("SIGKILL");
      await gone;
      await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
    },
  };
}
