// A headless Chrome page for tests, spoken to over its DevTools websocket with flattened child sessions.
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { cleanHostTestEnv } from "../../../test-fixtures/cleanTestEnv.ts";

/** An installed Chrome or Chromium (GOAT2_TEST_CHROME points at one elsewhere), or undefined. */
export const TEST_CHROME = [
  process.env["GOAT2_TEST_CHROME"],
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/Applications/Chromium.app/Contents/MacOS/Chromium",
  "/usr/bin/google-chrome",
  "/usr/local/bin/google-chrome",
  "/usr/bin/chromium",
  "/usr/bin/chromium-browser",
].find((path): path is string => typeof path === "string" && path.length > 0 && existsSync(path));

type MessageListener = (event: unknown, method: string, params: unknown, sessionId?: string) => void;

/** The page target with the shape of Electron's debugger (OopifRouting.ts FlattenedDebugger). */
export interface HeadlessPage {
  sendCommand(method: string, params?: Record<string, unknown>, sessionId?: string): Promise<unknown>;
  on(event: "message", listener: MessageListener): void;
  off(event: "message", listener: MessageListener): void;
  close(): Promise<void>;
}

async function readDevToolsUrl(child: ChildProcess): Promise<string> {
  return new Promise<string>((resolve, reject) => {
    let buffered = "";
    // discipline-allow: test-fixed-sleep upper bound on Chrome printing its ready line; the child proves it started before anything is timed
    const timer = setTimeout(() => reject(new Error("Chrome did not print its DevTools endpoint in 20s")), 20_000);
    child.stderr?.on("data", (chunk: Buffer) => {
      buffered += chunk.toString("utf8");
      const match = /DevTools listening on (ws:\/\/\S+)/.exec(buffered);
      if (!match?.[1]) return;
      clearTimeout(timer);
      resolve(match[1]);
    });
    child.once("exit", () => {
      clearTimeout(timer);
      reject(new Error("Chrome exited before it was ready"));
    });
  });
}

export async function openHeadlessPage(): Promise<HeadlessPage> {
  if (TEST_CHROME === undefined) throw new Error("no Chrome or Chromium installed");
  const dir = await mkdtemp(join(tmpdir(), "goat2-headless-chrome-"));
  const child = spawn(
    TEST_CHROME,
    // Without a basic password store the first request on Linux waits for the desktop's keyring, which may never answer.
    ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${dir}`, "--no-first-run", "--no-default-browser-check", "--password-store=basic", "--disable-gpu", "--disable-extensions", "--site-per-process", "--window-size=900,900", "about:blank"],
    { stdio: ["ignore", "ignore", "pipe"], env: cleanHostTestEnv() },
  );
  const stop = async (): Promise<void> => {
    const exited = child.exitCode !== null || child.signalCode !== null ? Promise.resolve() : new Promise<void>((resolve) => child.once("exit", () => resolve()));
    child.kill("SIGKILL");
    await exited;
    await rm(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  };
  try {
    const endpoint = new URL(await readDevToolsUrl(child));
    const targets = (await (await fetch(`http://${endpoint.host}/json/list`)).json()) as Array<{ type: string; webSocketDebuggerUrl: string }>;
    const page = targets.find((target) => target.type === "page");
    if (!page) throw new Error("Chrome has no page target");
    const socket = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise<void>((resolve, reject) => {
      socket.addEventListener("open", () => resolve(), { once: true });
      socket.addEventListener("error", () => reject(new Error("websocket error")), { once: true });
    });
    const pending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void }>();
    const listeners = new Set<MessageListener>();
    let nextId = 0;
    socket.addEventListener("message", (event) => {
      const message = JSON.parse(String(event.data)) as { id?: number; method?: string; params?: unknown; sessionId?: string; result?: unknown; error?: { message?: string } };
      if (message.id === undefined) {
        for (const listener of [...listeners]) listener({}, message.method ?? "", message.params, message.sessionId);
        return;
      }
      const waiter = pending.get(message.id);
      pending.delete(message.id);
      if (message.error) waiter?.reject(new Error(message.error.message ?? "cdp error"));
      else waiter?.resolve(message.result ?? {});
    });
    return {
      sendCommand(method, params = {}, sessionId) {
        nextId += 1;
        const id = nextId;
        return new Promise((resolve, reject) => {
          pending.set(id, { resolve, reject });
          socket.send(JSON.stringify({ id, method, params, ...(sessionId !== undefined ? { sessionId } : {}) }));
        });
      },
      on: (_event, listener) => void listeners.add(listener),
      off: (_event, listener) => void listeners.delete(listener),
      close: async () => {
        socket.close();
        await stop();
      },
    };
  } catch (error) {
    await stop();
    throw error;
  }
}
