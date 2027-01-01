// Real Chromium --load-extension=dist E2E harness driving the production extension bundle
// over Chrome Native Messaging and the production Rust broker (examples/chrome_bridge_driver.rs).
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

import { NATIVE_HOST_NAME, isRecord } from "../src/protocol.ts";

const E2E_DIR = fileURLToPath(new URL(".", import.meta.url));
const EXTENSION_ROOT = path.resolve(E2E_DIR, "..");
const DIST_DIR = path.join(EXTENSION_ROOT, "dist");
const REPO_ROOT = path.resolve(EXTENSION_ROOT, "../..");

export interface BridgeResponse {
  readonly ok: boolean;
  readonly value?: unknown;
  readonly result?: unknown;
  readonly error?: {
    readonly code: string;
    readonly message: string;
    readonly nothingSent: boolean;
    readonly cdpCode?: number;
    readonly nextStep?: string;
  };
}

export function computeUnpackedExtensionId(absPath: string): string {
  const realPath = fs.realpathSync(absPath);
  const digest = crypto.createHash("sha256").update(realPath, "utf8").digest();
  let id = "";
  for (let i = 0; i < 16; i++) {
    const byte = digest[i] ?? 0;
    id += String.fromCharCode(97 + ((byte >>> 4) & 0x0f));
    id += String.fromCharCode(97 + (byte & 0x0f));
  }
  return id;
}

function collectPlaywrightChromiumCandidates(cacheRoot: string): string[] {
  if (!fs.existsSync(cacheRoot)) return [];
  const entries = fs
    .readdirSync(cacheRoot, { withFileTypes: true })
    .filter((d) => d.isDirectory() && /^chromium-\d+$/u.test(d.name))
    .sort((a, b) => {
      const na = Number.parseInt(a.name.replace("chromium-", ""), 10);
      const nb = Number.parseInt(b.name.replace("chromium-", ""), 10);
      return nb - na;
    });

  const out: string[] = [];
  for (const entry of entries) {
    const base = path.join(cacheRoot, entry.name);
    for (const rel of [
      "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
      "chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
      "chrome-mac-arm64/Chromium.app/Contents/MacOS/Chromium",
      "chrome-mac-x64/Chromium.app/Contents/MacOS/Chromium",
      "chrome-linux/chrome",
      "chrome-linux64/chrome",
    ]) {
      const full = path.join(base, rel);
      if (fs.existsSync(full)) {
        out.push(full);
      }
    }
  }
  return out;
}

export function findChromiumBinary(): string {
  const override = process.env["GOAT2_CHROME_BIN"];
  if (override && fs.existsSync(override)) {
    return override;
  }

  const home = os.homedir();
  const candidates: string[] = [
    ...collectPlaywrightChromiumCandidates(path.join(home, "Library", "Caches", "ms-playwright")),
    ...collectPlaywrightChromiumCandidates(path.join(home, ".cache", "ms-playwright")),
    "/Applications/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/usr/bin/google-chrome",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  ];

  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }
  throw new Error(
    "No Chromium / Chrome for Testing binary found. Set GOAT2_CHROME_BIN to a Chromium executable.",
  );
}

function scheduleDeadlineTimer(ms: number, onTimeout: () => void): ReturnType<typeof setTimeout> {
  // discipline-allow: test-fixed-sleep bounded deadline guard for live Chromium IPC/CDP operations
  return setTimeout(onTimeout, ms);
}

export async function waitForCondition<T>(
  label: string,
  probe: () => Promise<T | null | undefined | false>,
  timeoutMs: number = 10_000,
  intervalMs: number = 50,
): Promise<T> {
  const deadline = performance.now() + timeoutMs;
  while (performance.now() < deadline) {
    const val = await probe();
    if (val !== null && val !== undefined && val !== false) {
      return val;
    }
    await new Promise<void>((resolve) => {
      scheduleDeadlineTimer(intervalMs, resolve);
    });
  }
  throw new Error(`Timed out after ${timeoutMs}ms waiting for: ${label}`);
}

interface PendingCdpCall {
  readonly resolve: (val: Record<string, unknown>) => void;
  readonly reject: (err: Error) => void;
  readonly timer: ReturnType<typeof setTimeout>;
}

export class BrowserCdpOracle {
  private readonly ws: WebSocket;
  private nextId = 1;
  private readonly pending = new Map<number, PendingCdpCall>();
  private readonly opened: Promise<void>;

  constructor(wsUrl: string) {
    this.ws = new WebSocket(wsUrl);
    this.opened = new Promise<void>((resolve, reject) => {
      const timer = scheduleDeadlineTimer(8_000, () => {
        reject(new Error(`Timed out connecting to browser CDP at ${wsUrl}`));
      });
      this.ws.addEventListener("open", () => {
        clearTimeout(timer);
        resolve();
      });
      this.ws.addEventListener("error", () => {
        clearTimeout(timer);
        reject(new Error(`WebSocket error connecting to ${wsUrl}`));
      });
    });

    this.ws.addEventListener("message", (event) => {
      const text = typeof event.data === "string" ? event.data : "";
      if (text.length === 0) return;
      let msg: unknown;
      try {
        msg = JSON.parse(text);
      } catch {
        return;
      }
      if (!isRecord(msg)) return;
      const id = msg["id"];
      if (typeof id !== "number") return;
      const waiter = this.pending.get(id);
      if (!waiter) return;
      this.pending.delete(id);
      clearTimeout(waiter.timer);
      const errObj = isRecord(msg["error"]) ? msg["error"] : undefined;
      if (errObj) {
        waiter.reject(new Error(String(errObj["message"] ?? "Browser CDP error")));
        return;
      }
      const resObj = isRecord(msg["result"]) ? msg["result"] : {};
      waiter.resolve(resObj);
    });
  }

  async ready(): Promise<void> {
    await this.opened;
  }

  async send(
    method: string,
    params: Record<string, unknown> = {},
    sessionId?: string,
    timeoutMs: number = 10_000,
  ): Promise<Record<string, unknown>> {
    await this.opened;
    const id = this.nextId++;
    return new Promise<Record<string, unknown>>((resolve, reject) => {
      const timer = scheduleDeadlineTimer(timeoutMs, () => {
        this.pending.delete(id);
        reject(new Error(`Browser CDP call "${method}" timed out after ${timeoutMs}ms`));
      });
      this.pending.set(id, { resolve, reject, timer });
      const payload: Record<string, unknown> = { id, method, params };
      if (sessionId !== undefined) {
        payload["sessionId"] = sessionId;
      }
      this.ws.send(JSON.stringify(payload));
    });
  }

  async evalInExtensionServiceWorker<T = unknown>(
    extensionId: string,
    expression: string,
  ): Promise<T> {
    const swUrl = `chrome-extension://${extensionId}/background.js`;
    const targetId = await waitForCondition(`extension SW target ${swUrl}`, async () => {
      const { targetInfos } = await this.send("Target.getTargets");
      if (!Array.isArray(targetInfos)) return null;
      for (const info of targetInfos) {
        if (isRecord(info) && info["type"] === "service_worker" && info["url"] === swUrl) {
          return typeof info["targetId"] === "string" ? info["targetId"] : null;
        }
      }
      return null;
    });

    const attached = await this.send("Target.attachToTarget", { targetId, flatten: true });
    const sessionId = typeof attached["sessionId"] === "string" ? attached["sessionId"] : undefined;
    if (!sessionId) {
      throw new Error("Failed to attach to extension service worker target");
    }
    try {
      const evalRes = await this.send(
        "Runtime.evaluate",
        { expression, awaitPromise: true, returnByValue: true },
        sessionId,
      );
      const exc = evalRes["exceptionDetails"];
      if (isRecord(exc)) {
        const text = typeof exc["text"] === "string" ? exc["text"] : "SW evaluate exception";
        throw new Error(text);
      }
      const resultObj = isRecord(evalRes["result"]) ? evalRes["result"] : {};
      return resultObj["value"] as T;
    } finally {
      await this.send("Target.detachFromTarget", { sessionId }).catch(() => {});
    }
  }

  async evalInExtensionPage<T = unknown>(pageUrl: string, expression: string): Promise<T> {
    const created = await this.send("Target.createTarget", { url: pageUrl });
    const targetId = typeof created["targetId"] === "string" ? created["targetId"] : undefined;
    if (!targetId) {
      throw new Error(`Failed to open extension page ${pageUrl}`);
    }
    const attached = await this.send("Target.attachToTarget", { targetId, flatten: true });
    const sessionId = typeof attached["sessionId"] === "string" ? attached["sessionId"] : undefined;
    if (!sessionId) {
      await this.send("Target.closeTarget", { targetId }).catch(() => {});
      throw new Error("Failed to attach to extension page target");
    }
    try {
      await waitForCondition(`extension page ready ${pageUrl}`, async () => {
        const res = await this.send(
          "Runtime.evaluate",
          { expression: `location.href === ${JSON.stringify(pageUrl)} && document.readyState`, returnByValue: true },
          sessionId,
        );
        const resultObj = isRecord(res["result"]) ? res["result"] : {};
        return resultObj["value"] === "complete" ? true : null;
      });
      const evalRes = await this.send(
        "Runtime.evaluate",
        { expression, awaitPromise: true, returnByValue: true },
        sessionId,
      );
      const exc = evalRes["exceptionDetails"];
      if (isRecord(exc)) {
        const text = typeof exc["text"] === "string" ? exc["text"] : "Extension page evaluate exception";
        throw new Error(text);
      }
      const resultObj = isRecord(evalRes["result"]) ? evalRes["result"] : {};
      return resultObj["value"] as T;
    } finally {
      await this.send("Target.detachFromTarget", { sessionId }).catch(() => {});
      await this.send("Target.closeTarget", { targetId }).catch(() => {});
    }
  }

  close(): void {
    for (const waiter of this.pending.values()) {
      clearTimeout(waiter.timer);
      waiter.reject(new Error("BrowserCdpOracle closed"));
    }
    this.pending.clear();
    try {
      this.ws.close();
    } catch {
      // Ignore close error.
    }
  }
}

interface EventWaiter {
  readonly predicate: (frame: Record<string, unknown>) => boolean;
  readonly resolve: (frame: Record<string, unknown>) => void;
}

/** Chrome with the built extension, connected to the production Rust broker and Chrome engine. */
export class ChromeExtensionE2EHarness {
  readonly chromeBin: string;
  readonly extensionId: string;
  readonly oracle: BrowserCdpOracle;
  readonly profileKey: string;
  private readonly children: readonly ChildProcess[];
  private readonly scratchDir: string;
  private readonly driver: BridgeDriver;

  private constructor(fields: {
    chromeBin: string;
    extensionId: string;
    oracle: BrowserCdpOracle;
    profileKey: string;
    children: readonly ChildProcess[];
    scratchDir: string;
    driver: BridgeDriver;
  }) {
    this.chromeBin = fields.chromeBin;
    this.extensionId = fields.extensionId;
    this.oracle = fields.oracle;
    this.profileKey = fields.profileKey;
    this.children = fields.children;
    this.scratchDir = fields.scratchDir;
    this.driver = fields.driver;
  }

  static async launch(): Promise<ChromeExtensionE2EHarness> {
    if (!fs.existsSync(path.join(DIST_DIR, "manifest.json"))) {
      throw new Error(`Missing built extension at ${DIST_DIR}. Run build before test:e2e.`);
    }
    execFileSync("cargo", ["build", "--locked", "-q", "-p", "goat2-host-screen", "--example", "chrome_bridge_driver"], { cwd: REPO_ROOT, stdio: "inherit", windowsHide: true });
    const driverBin = path.join(REPO_ROOT, "target", "debug", "examples", "chrome_bridge_driver");
    const chromeBin = findChromiumBinary();
    const realDistDir = fs.realpathSync(DIST_DIR);
    const extensionId = computeUnpackedExtensionId(realDistDir);

    const scratchDir = path.join(os.homedir(), ".cache", "goat2", "scratch", "chrome-e4-e2e", crypto.randomBytes(3).toString("hex"));
    const hostDir = path.join(scratchDir, "h");
    const nativeHostsDir = path.join(scratchDir, "NativeMessagingHosts");
    fs.mkdirSync(nativeHostsDir, { recursive: true });
    fs.mkdirSync(hostDir, { recursive: true, mode: 0o700 });

    const wrapperPath = path.join(scratchDir, "native-host.sh");
    fs.writeFileSync(wrapperPath, `#!/bin/sh\nexec "${driverBin}" --chrome-native-host --data-dir "${hostDir}" "$@"\n`, { mode: 0o755 });
    fs.writeFileSync(
      path.join(nativeHostsDir, `${NATIVE_HOST_NAME}.json`),
      JSON.stringify({
        name: NATIVE_HOST_NAME,
        description: "GOAT Browser Bridge E2E Local Native Host",
        path: wrapperPath,
        type: "stdio",
        allowed_origins: [`chrome-extension://${extensionId}/`],
      }),
    );

    const host = spawn(driverBin, [hostDir], { stdio: ["pipe", "pipe", "inherit"], windowsHide: true });
    const driver = new BridgeDriver(host);
    const chrome = spawn(
      chromeBin,
      [
        "--headless=new",
        `--user-data-dir=${scratchDir}`,
        `--load-extension=${realDistDir}`,
        `--disable-extensions-except=${realDistDir}`,
        "--remote-debugging-port=0",
        "--no-first-run",
        "--no-default-browser-check",
        // A new browser waits for the macOS keychain before its first request.
        "--use-mock-keychain",
        "--disable-background-timer-throttling",
        "--disable-renderer-backgrounding",
        "--disable-backgrounding-occluded-windows",
        "--window-size=1280,900",
        "about:blank",
      ],
      { stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
    );

    let stderrText = "";
    chrome.stderr?.on("data", (d: Buffer) => {
      stderrText += d.toString("utf8");
    });
    try {
      const wsUrl = await waitForCondition(
        "Chromium DevTools WebSocket URL",
        async () => /DevTools listening on (ws:\/\/[^\s]+)/u.exec(stderrText)?.[1] ?? null,
        15_000,
      );
      const oracle = new BrowserCdpOracle(wsUrl);
      await oracle.ready();
      const connected = await driver.waitForEvent((frame) => frame["t"] === "connected", 15_000);
      const profile = isRecord(connected["profile"]) ? connected["profile"] : {};
      if (profile["extensionId"] !== extensionId) throw new Error(`Unexpected extension ${String(profile["extensionId"])}`);
      const profileKey = String(profile["profileKey"] ?? "");
      return new ChromeExtensionE2EHarness({ chromeBin, extensionId, oracle, profileKey, children: [chrome, host], scratchDir, driver });
    } catch (err) {
      for (const child of [chrome, host]) child.kill("SIGKILL");
      fs.rmSync(scratchDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
      throw err;
    }
  }

  getEvents(): readonly Record<string, unknown>[] {
    return this.driver.events;
  }

  clearEvents(): void {
    this.driver.events.length = 0;
  }

  waitForEvent(predicate: EventWaiter["predicate"], timeoutMs: number = 10_000): Promise<Record<string, unknown>> {
    return this.driver.waitForEvent(predicate, timeoutMs);
  }

  lifecycleReq(op: string, payload: Record<string, unknown> = {}, budgetMs: number = 15_000): Promise<BridgeResponse> {
    return this.driver.ask({ kind: "lifecycle", op, payload, budgetMs });
  }

  async cdpCall(
    tabId: number,
    method: string,
    params: Record<string, unknown> = {},
    sessionId?: string,
    budgetMs: number = 15_000,
  ): Promise<BridgeResponse> {
    const reply = await this.driver.ask({ kind: "cdp", tabId, method, params, sessionId, budgetMs });
    return { ok: reply.ok, result: reply.value, ...(reply.error ? { error: reply.error } : {}) };
  }

  /** One agent request through the host's Chrome engine, as a cell's screen.tab() sends it. */
  async tab(threadKey: string, request: Record<string, unknown>, budgetMs: number = 15_000): Promise<Record<string, unknown>> {
    const reply = await this.driver.ask({ kind: "tab", threadKey, request, budgetMs });
    return isRecord(reply.value) ? reply.value : { kind: "failed", error: reply.error };
  }

  turnEnded(threadKey: string): Promise<BridgeResponse> {
    return this.driver.ask({ kind: "turn_ended", threadKey, budgetMs: 15_000 });
  }

  async close(): Promise<void> {
    this.oracle.close();
    await Promise.all(
      this.children.map(async (child) => {
        if (child.exitCode !== null || child.signalCode !== null) return;
        const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()));
        child.kill("SIGTERM");
        const killTimer = scheduleDeadlineTimer(2_000, () => child.kill("SIGKILL"));
        await exited;
        clearTimeout(killTimer);
      }),
    );
    fs.rmSync(this.scratchDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  }
}

/** The driver process: one JSON request or event per line. */
class BridgeDriver {
  readonly events: Record<string, unknown>[] = [];
  private readonly child: ChildProcess;
  private readonly asked = new Map<number, (reply: BridgeResponse) => void>();
  private readonly waiters = new Set<EventWaiter>();
  private nextId = 1;

  constructor(child: ChildProcess) {
    this.child = child;
    if (!child.stdout) throw new Error("The bridge driver has no output");
    createInterface({ input: child.stdout }).on("line", (line) => {
      const frame: unknown = JSON.parse(line);
      if (!isRecord(frame)) return;
      if (frame["t"] === "reply") {
        const id = Number(frame["id"]);
        this.asked.get(id)?.(frame as unknown as BridgeResponse);
        this.asked.delete(id);
        return;
      }
      this.events.push(frame);
      for (const waiter of [...this.waiters]) if (waiter.predicate(frame)) waiter.resolve(frame);
    });
  }

  ask(request: { readonly budgetMs: number } & Record<string, unknown>): Promise<BridgeResponse> {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timer = scheduleDeadlineTimer(request.budgetMs + 2_000, () => {
        this.asked.delete(id);
        reject(new Error(`No answer from the bridge driver: ${JSON.stringify(request).slice(0, 200)}`));
      });
      this.asked.set(id, (reply) => {
        clearTimeout(timer);
        resolve(reply);
      });
      this.child.stdin?.write(`${JSON.stringify({ id, ...request })}\n`);
    });
  }

  waitForEvent(predicate: EventWaiter["predicate"], timeoutMs: number): Promise<Record<string, unknown>> {
    const seen = this.events.find(predicate);
    if (seen) return Promise.resolve(seen);
    return new Promise((resolve, reject) => {
      const timer = scheduleDeadlineTimer(timeoutMs, () => {
        this.waiters.delete(waiter);
        reject(new Error(`Timed out after ${timeoutMs}ms waiting for bridge event`));
      });
      const waiter: EventWaiter = {
        predicate,
        resolve: (frame) => {
          clearTimeout(timer);
          this.waiters.delete(waiter);
          resolve(frame);
        },
      };
      this.waiters.add(waiter);
    });
  }
}
