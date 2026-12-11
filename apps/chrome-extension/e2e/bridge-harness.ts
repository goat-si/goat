// Real Chromium --load-extension=dist E2E harness driving the production extension bundle
// over genuine Chrome Native Messaging stdio + mutual HMAC-SHA256 + 768 KiB chunking.
import { spawn, type ChildProcess } from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as net from "node:net";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

import { ChunkReassembler, encodeOutboundFrames, isChunkFrame, utf8ByteLength } from "../src/framing.ts";
import {
  CHUNK_THRESHOLD_BYTES,
  MAX_HOST_FRAME_BYTES,
  NATIVE_HOST_NAME,
  PROTOCOL_VERSION,
  isRecord,
} from "../src/protocol.ts";

const E2E_DIR = fileURLToPath(new URL(".", import.meta.url));
const EXTENSION_ROOT = path.resolve(E2E_DIR, "..");
const DIST_DIR = path.join(EXTENSION_ROOT, "dist");
const NATIVE_STUB_SCRIPT = path.join(E2E_DIR, "native-host-stub.mjs");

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

export interface ChunkTransferStats {
  inboundChunkCount: number;
  maxInboundChunkBytes: number;
  lastReassembledBytes: number;
  outboundChunkCount: number;
  maxOutboundChunkBytes: number;
}

export interface HandshakeSummary {
  readonly extensionId: string;
  readonly profileKey: string;
  readonly epoch: string;
  readonly instanceId: string;
  readonly capabilities: readonly string[];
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

function base64UrlEncode(bytes: Uint8Array): string {
  return Buffer.from(bytes)
    .toString("base64")
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/g, "");
}

function deriveHmacTag(
  pairKeyBytes: Uint8Array,
  ctx: {
    readonly extensionId: string;
    readonly instanceId: string;
    readonly clientNonce: string;
    readonly serverNonce: string;
    readonly epoch: string;
  },
  role: "session" | "client" | "server",
): string {
  const message = `goat2-chrome-bridge-v1|${ctx.extensionId}|${ctx.instanceId}|${ctx.clientNonce}|${ctx.serverNonce}|${ctx.epoch}|${role}`;
  const digest = crypto.createHmac("sha256", pairKeyBytes).update(message, "utf8").digest();
  return base64UrlEncode(digest);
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
          { expression: "document.readyState", returnByValue: true },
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

interface PendingBridgeRpc {
  readonly resolve: (res: BridgeResponse) => void;
  readonly reject: (err: Error) => void;
  readonly timer: ReturnType<typeof setTimeout>;
}

interface EventWaiter {
  readonly predicate: (frame: Record<string, unknown>) => boolean;
  readonly resolve: (frame: Record<string, unknown>) => void;
  readonly reject: (err: Error) => void;
  readonly timer: ReturnType<typeof setTimeout>;
}

export class ChromeExtensionE2EHarness {
  readonly chromeBin: string;
  readonly distDir: string;
  readonly extensionId: string;
  readonly scratchDir: string;
  readonly oracle: BrowserCdpOracle;
  readonly handshake: HandshakeSummary;

  private readonly child: ChildProcess;
  private readonly ctrlServer: net.Server;
  private ctrlSocket: net.Socket | null = null;
  private readonly pairKeyBytes: Uint8Array;
  private readonly reassembler = new ChunkReassembler();
  private readonly pendingRpcs = new Map<string, PendingBridgeRpc>();
  private readonly inboundEvents: Record<string, unknown>[] = [];
  private readonly eventWaiters = new Set<EventWaiter>();
  private nextReqNum = 1;
  private readonly chunkStats: ChunkTransferStats = {
    inboundChunkCount: 0,
    maxInboundChunkBytes: 0,
    lastReassembledBytes: 0,
    outboundChunkCount: 0,
    maxOutboundChunkBytes: 0,
  };

  private constructor(params: {
    chromeBin: string;
    distDir: string;
    extensionId: string;
    scratchDir: string;
    child: ChildProcess;
    ctrlServer: net.Server;
    ctrlSocket: net.Socket;
    pairKeyBytes: Uint8Array;
    oracle: BrowserCdpOracle;
    handshake: HandshakeSummary;
  }) {
    this.chromeBin = params.chromeBin;
    this.distDir = params.distDir;
    this.extensionId = params.extensionId;
    this.scratchDir = params.scratchDir;
    this.child = params.child;
    this.ctrlServer = params.ctrlServer;
    this.ctrlSocket = params.ctrlSocket;
    this.pairKeyBytes = params.pairKeyBytes;
    this.oracle = params.oracle;
    this.handshake = params.handshake;
  }

  static async launch(): Promise<ChromeExtensionE2EHarness> {
    if (!fs.existsSync(path.join(DIST_DIR, "manifest.json"))) {
      throw new Error(`Missing built extension at ${DIST_DIR}. Run build before test:e2e.`);
    }
    const chromeBin = findChromiumBinary();
    const realDistDir = fs.realpathSync(DIST_DIR);
    const extensionId = computeUnpackedExtensionId(realDistDir);

    const runId = `run-${crypto.randomBytes(6).toString("hex")}`;
    const scratchDir = path.join(os.homedir(), ".cache", "goat2", "scratch", "chrome-e4-e2e", runId);
    fs.rmSync(scratchDir, { recursive: true, force: true });
    const nativeHostsDir = path.join(scratchDir, "NativeMessagingHosts");
    fs.mkdirSync(nativeHostsDir, { recursive: true });

    const ctrlToken = crypto.randomBytes(16).toString("hex");
    const pairKeyBytes = crypto.randomBytes(32);
    const pairKeyEncoded = base64UrlEncode(pairKeyBytes);

    let activeSocket: net.Socket | null = null;
    let resolveHandshake: ((h: HandshakeSummary) => void) | null = null;
    let rejectHandshake: ((e: Error) => void) | null = null;
    const handshakePromise = new Promise<HandshakeSummary>((resolve, reject) => {
      resolveHandshake = resolve;
      rejectHandshake = reject;
    });

    let activeHarness: ChromeExtensionE2EHarness | null = null;
    let hsCtx: {
      extensionId: string;
      instanceId: string;
      clientNonce: string;
      serverNonce: string;
      epoch: string;
      capabilities: string[];
    } | null = null;

    const sendLineToStub = (sock: net.Socket, rawJson: string): void => {
      sock.write(`${rawJson}\n`);
    };

    const ctrlServer = net.createServer((socket) => {
      socket.setNoDelay(true);
      let lineBuf = "";
      let verifiedToken = false;

      socket.on("data", (chunk) => {
        lineBuf += chunk.toString("utf8");
        let nl = lineBuf.indexOf("\n");
        while (nl !== -1) {
          const line = lineBuf.slice(0, nl);
          lineBuf = lineBuf.slice(nl + 1);
          nl = lineBuf.indexOf("\n");
          if (line.length === 0) continue;

          let parsed: unknown;
          try {
            parsed = JSON.parse(line);
          } catch {
            continue;
          }
          if (!isRecord(parsed)) continue;

          if (!verifiedToken) {
            if (parsed["kind"] === "hello" && parsed["token"] === ctrlToken) {
              verifiedToken = true;
              activeSocket = socket;
              if (activeHarness !== null) {
                activeHarness.ctrlSocket = socket;
              }
            } else {
              socket.destroy();
              return;
            }
            continue;
          }

          if (activeHarness !== null) {
            activeHarness.handleInboundRawLine(line, parsed);
            continue;
          }

          // Handle initial 4-step mutual HMAC-SHA256 handshake directly before harness finishes boot.
          if (parsed["t"] === "hello") {
            const incomingExtId = String(parsed["extensionId"] ?? "");
            const instanceId = String(parsed["instanceId"] ?? "");
            const clientNonce = String(parsed["clientNonce"] ?? "");
            const capabilities = Array.isArray(parsed["capabilities"])
              ? parsed["capabilities"].filter((c): c is string => typeof c === "string")
              : [];
            if (incomingExtId !== extensionId) {
              rejectHandshake?.(
                new Error(`Extension ID mismatch: expected ${extensionId}, got ${incomingExtId}`),
              );
              continue;
            }
            const serverNonce = base64UrlEncode(crypto.randomBytes(32));
            const epoch = "1";
            hsCtx = {
              extensionId: incomingExtId,
              instanceId,
              clientNonce,
              serverNonce,
              epoch,
              capabilities,
            };
            sendLineToStub(
              socket,
              JSON.stringify({
                v: PROTOCOL_VERSION,
                t: "auth.challenge",
                hostVersion: "0.1.0-e2e",
                epoch,
                serverNonce,
                issuedAtMs: Date.now(),
                expiresInMs: 10_000,
                negotiatedCapabilities: capabilities,
                bootstrapPairKey: pairKeyEncoded,
              }),
            );
            continue;
          }

          if (parsed["t"] === "auth.response" && hsCtx !== null) {
            const expectedSession = deriveHmacTag(pairKeyBytes, hsCtx, "session");
            const expectedClient = deriveHmacTag(pairKeyBytes, hsCtx, "client");
            if (parsed["sessionId"] !== expectedSession || parsed["clientProof"] !== expectedClient) {
              rejectHandshake?.(new Error("Mutual HMAC clientProof/sessionId verification failed"));
              continue;
            }
            const serverProof = deriveHmacTag(pairKeyBytes, hsCtx, "server");
            const profileKey = `e2e-${hsCtx.instanceId.slice(0, 8)}`;
            sendLineToStub(
              socket,
              JSON.stringify({
                v: PROTOCOL_VERSION,
                t: "auth.ok",
                epoch: hsCtx.epoch,
                sessionId: expectedSession,
                profileKey,
                serverProof,
                maxHostFrameBytes: MAX_HOST_FRAME_BYTES,
                chunkThresholdBytes: CHUNK_THRESHOLD_BYTES,
              }),
            );
            resolveHandshake?.({
              extensionId: hsCtx.extensionId,
              profileKey,
              epoch: hsCtx.epoch,
              instanceId: hsCtx.instanceId,
              capabilities: hsCtx.capabilities,
            });
          }
        }
      });
    });

    const ctrlPort = await new Promise<number>((resolve, reject) => {
      ctrlServer.once("error", reject);
      ctrlServer.listen(0, "127.0.0.1", () => {
        ctrlServer.removeListener("error", reject);
        const addr = ctrlServer.address();
        if (addr === null || typeof addr === "string") {
          reject(new Error("Failed to bind E2E control server"));
          return;
        }
        resolve(addr.port);
      });
    });

    const wrapperPath = path.join(scratchDir, "goat-native-host-wrapper.sh");
    const wrapperBody = [
      "#!/bin/sh",
      `export GOAT2_E2E_CTRL_PORT=${ctrlPort}`,
      `export GOAT2_E2E_CTRL_TOKEN=${ctrlToken}`,
      `exec "${process.execPath}" "${NATIVE_STUB_SCRIPT}" "$@"`,
      "",
    ].join("\n");
    fs.writeFileSync(wrapperPath, wrapperBody, { mode: 0o755 });

    const manifestPath = path.join(nativeHostsDir, `${NATIVE_HOST_NAME}.json`);
    fs.writeFileSync(
      manifestPath,
      `${JSON.stringify(
        {
          name: NATIVE_HOST_NAME,
          description: "GOAT Browser Bridge E2E Local Native Host",
          path: wrapperPath,
          type: "stdio",
          allowed_origins: [`chrome-extension://${extensionId}/`],
        },
        null,
        2,
      )}\n`,
    );

    const child = spawn(
      chromeBin,
      [
        "--headless=new",
        `--user-data-dir=${scratchDir}`,
        `--load-extension=${realDistDir}`,
        `--disable-extensions-except=${realDistDir}`,
        "--remote-debugging-port=0",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-timer-throttling",
        "--disable-renderer-backgrounding",
        "--disable-backgrounding-occluded-windows",
        "--window-size=1280,900",
        "about:blank",
      ],
      { stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
    );

    let stderrText = "";
    child.stderr?.on("data", (d: Buffer) => {
      stderrText += d.toString("utf8");
    });

    try {
      const wsUrl = await waitForCondition(
        "Chromium DevTools WebSocket URL",
        async () => {
          const match = /DevTools listening on (ws:\/\/[^\s]+)/u.exec(stderrText);
          return match?.[1] ?? null;
        },
        15_000,
        50,
      );

      const oracle = new BrowserCdpOracle(wsUrl);
      await oracle.ready();

      const hsTimer = scheduleDeadlineTimer(15_000, () => {
        rejectHandshake?.(new Error("Timed out waiting for Native Messaging mutual HMAC handshake"));
      });
      let handshake: HandshakeSummary;
      try {
        handshake = await handshakePromise;
      } finally {
        clearTimeout(hsTimer);
      }

      if (activeSocket === null) {
        throw new Error("Native Messaging control socket closed unexpectedly after handshake");
      }

      const harness = new ChromeExtensionE2EHarness({
        chromeBin,
        distDir: realDistDir,
        extensionId,
        scratchDir,
        child,
        ctrlServer,
        ctrlSocket: activeSocket,
        pairKeyBytes,
        oracle,
        handshake,
      });
      activeHarness = harness;
      return harness;
    } catch (err) {
      child.kill("SIGKILL");
      ctrlServer.close();
      fs.rmSync(scratchDir, { recursive: true, force: true });
      throw err;
    }
  }

  resetChunkStats(): void {
    this.chunkStats.inboundChunkCount = 0;
    this.chunkStats.maxInboundChunkBytes = 0;
    this.chunkStats.lastReassembledBytes = 0;
    this.chunkStats.outboundChunkCount = 0;
    this.chunkStats.maxOutboundChunkBytes = 0;
  }

  getChunkStats(): Readonly<ChunkTransferStats> {
    return { ...this.chunkStats };
  }

  getEvents(): readonly Record<string, unknown>[] {
    return this.inboundEvents;
  }

  clearEvents(): void {
    this.inboundEvents.length = 0;
  }

  waitForEvent(
    predicate: (frame: Record<string, unknown>) => boolean,
    timeoutMs: number = 10_000,
  ): Promise<Record<string, unknown>> {
    for (const existing of this.inboundEvents) {
      if (predicate(existing)) {
        return Promise.resolve(existing);
      }
    }
    return new Promise<Record<string, unknown>>((resolve, reject) => {
      const waiter: EventWaiter = {
        predicate,
        resolve: (frame) => {
          clearTimeout(waiter.timer);
          this.eventWaiters.delete(waiter);
          resolve(frame);
        },
        reject: (err) => {
          clearTimeout(waiter.timer);
          this.eventWaiters.delete(waiter);
          reject(err);
        },
        timer: scheduleDeadlineTimer(timeoutMs, () => {
          this.eventWaiters.delete(waiter);
          reject(new Error(`Timed out after ${timeoutMs}ms waiting for bridge event`));
        }),
      };
      this.eventWaiters.add(waiter);
    });
  }

  private sendBridgeFrame(frame: Record<string, unknown>): void {
    if (this.ctrlSocket === null || this.ctrlSocket.destroyed) {
      throw new Error("Native Messaging control socket is not connected");
    }
    const serialized = JSON.stringify(frame);
    const wireFrames = encodeOutboundFrames(
      serialized,
      CHUNK_THRESHOLD_BYTES,
      MAX_HOST_FRAME_BYTES,
    );
    if (wireFrames.length > 1) {
      this.chunkStats.outboundChunkCount += wireFrames.length;
      for (const chunkJson of wireFrames) {
        const size = utf8ByteLength(chunkJson);
        if (size > this.chunkStats.maxOutboundChunkBytes) {
          this.chunkStats.maxOutboundChunkBytes = size;
        }
      }
    }
    for (const raw of wireFrames) {
      this.ctrlSocket.write(`${raw}\n`);
    }
  }

  private handleInboundRawLine(rawLine: string, parsed: Record<string, unknown>): void {
    if (isChunkFrame(parsed)) {
      this.chunkStats.inboundChunkCount += 1;
      const chunkBytes = utf8ByteLength(rawLine);
      if (chunkBytes > this.chunkStats.maxInboundChunkBytes) {
        this.chunkStats.maxInboundChunkBytes = chunkBytes;
      }
      const reassembled = this.reassembler.feed(parsed, Date.now());
      if (reassembled === null) {
        return;
      }
      this.chunkStats.lastReassembledBytes = utf8ByteLength(reassembled);
      const decoded: unknown = JSON.parse(reassembled);
      if (isRecord(decoded)) {
        this.routeInboundFrame(decoded);
      }
      return;
    }
    this.routeInboundFrame(parsed);
  }

  private routeInboundFrame(frame: Record<string, unknown>): void {
    const t = frame["t"];
    if (t === "ping") {
      this.sendBridgeFrame({
        v: PROTOCOL_VERSION,
        t: "pong",
        ts: typeof frame["ts"] === "number" ? frame["ts"] : Date.now(),
        epoch: this.handshake.epoch,
      });
      return;
    }

    if (t === "lifecycle.res" || t === "cdp.res") {
      const reqId = typeof frame["reqId"] === "string" ? frame["reqId"] : "";
      const waiter = this.pendingRpcs.get(reqId);
      if (waiter) {
        this.pendingRpcs.delete(reqId);
        clearTimeout(waiter.timer);
        const errRaw = isRecord(frame["error"]) ? frame["error"] : undefined;
        const response: BridgeResponse = {
          ok: frame["ok"] === true,
          ...(frame["value"] !== undefined ? { value: frame["value"] } : {}),
          ...(frame["result"] !== undefined ? { result: frame["result"] } : {}),
          ...(errRaw !== undefined
            ? {
                error: {
                  code: String(errRaw["code"] ?? "unknown"),
                  message: String(errRaw["message"] ?? ""),
                  nothingSent: errRaw["nothingSent"] === true,
                  ...(typeof errRaw["cdpCode"] === "number" ? { cdpCode: errRaw["cdpCode"] } : {}),
                  ...(typeof errRaw["nextStep"] === "string" ? { nextStep: errRaw["nextStep"] } : {}),
                },
              }
            : {}),
        };
        waiter.resolve(response);
      }
      return;
    }

    this.inboundEvents.push(frame);
    for (const waiter of [...this.eventWaiters]) {
      if (waiter.predicate(frame)) {
        waiter.resolve(frame);
      }
    }
  }

  lifecycleReq(
    op: string,
    payload: Record<string, unknown> = {},
    budgetMs: number = 15_000,
  ): Promise<BridgeResponse> {
    const reqId = `e2e-lc-${this.nextReqNum++}`;
    return new Promise<BridgeResponse>((resolve, reject) => {
      const timer = scheduleDeadlineTimer(budgetMs + 2_000, () => {
        this.pendingRpcs.delete(reqId);
        reject(new Error(`lifecycle.req(${op}) timed out after ${budgetMs}ms`));
      });
      this.pendingRpcs.set(reqId, { resolve, reject, timer });
      this.sendBridgeFrame({
        v: PROTOCOL_VERSION,
        t: "lifecycle.req",
        reqId,
        deadlineMs: Date.now() + budgetMs,
        budgetMs,
        op,
        payload,
      });
    });
  }

  cdpCall(
    tabId: number,
    method: string,
    params?: Record<string, unknown>,
    sessionId?: string,
    budgetMs: number = 15_000,
  ): Promise<BridgeResponse> {
    const reqId = `e2e-cdp-${this.nextReqNum++}`;
    return new Promise<BridgeResponse>((resolve, reject) => {
      const timer = scheduleDeadlineTimer(budgetMs + 2_000, () => {
        this.pendingRpcs.delete(reqId);
        reject(new Error(`cdp.call(${method}) on tab ${tabId} timed out after ${budgetMs}ms`));
      });
      this.pendingRpcs.set(reqId, { resolve, reject, timer });
      const frame: Record<string, unknown> = {
        v: PROTOCOL_VERSION,
        t: "cdp.call",
        reqId,
        deadlineMs: Date.now() + budgetMs,
        budgetMs,
        tabId,
        method,
      };
      if (params !== undefined) {
        frame["params"] = params;
      }
      if (sessionId !== undefined) {
        frame["sessionId"] = sessionId;
      }
      this.sendBridgeFrame(frame);
    });
  }

  async close(): Promise<void> {
    for (const waiter of this.pendingRpcs.values()) {
      clearTimeout(waiter.timer);
      waiter.reject(new Error("Harness closed"));
    }
    this.pendingRpcs.clear();
    for (const waiter of this.eventWaiters) {
      waiter.reject(new Error("Harness closed"));
    }
    this.eventWaiters.clear();
    this.oracle.close();

    if (this.ctrlSocket !== null) {
      try {
        this.ctrlSocket.destroy();
      } catch {
        // Ignore socket destroy errors.
      }
      this.ctrlSocket = null;
    }

    await new Promise<void>((resolve) => {
      this.ctrlServer.close(() => resolve());
    });

    if (this.child.exitCode === null && !this.child.killed) {
      const exited = new Promise<void>((resolve) => {
        this.child.once("exit", () => resolve());
      });
      this.child.kill("SIGTERM");
      const killTimer = scheduleDeadlineTimer(2_000, () => {
        if (this.child.exitCode === null) {
          this.child.kill("SIGKILL");
        }
      });
      await Promise.race([
        exited,
        new Promise<void>((resolve) => {
          scheduleDeadlineTimer(3_000, resolve);
        }),
      ]);
      clearTimeout(killTimer);
    }

    fs.rmSync(this.scratchDir, { recursive: true, force: true });
    // Remove unused pairKeyBytes reference cleanly by zeroing in memory
    this.pairKeyBytes.fill(0);
  }
}
