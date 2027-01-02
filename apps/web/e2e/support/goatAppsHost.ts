// discipline-allow: test-bloat-ratio The rig of the real-host suite. It starts, kills and quits crates/goat2-host, apps/web and apps/desktop together and ends what they leave behind, so no one production file is beside it.
// A real goat2-host on a scratch data folder for the GOAT Apps suite, the built web app in front of it, and an agent whose
// every tool call the test names. Nothing here is a mock of the host, of an app or of its bridge.
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { closeSync, cpSync, existsSync, mkdirSync, openSync, readFileSync, readlinkSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { createRequire } from "node:module";
import { createServer as createTcpServer, type AddressInfo } from "node:net";
import { homedir } from "node:os";
import { basename, dirname, extname, join, normalize, resolve } from "node:path";
import { createInterface } from "node:readline";
import { _electron, expect, type ElectronApplication } from "@playwright/test";
import { HostSocket } from "../../../../scripts/lib/mobile-e2e/host-client.ts";
import { assertIsolatedDataDir, hostEnv, replayProviderInstance, scratchProviderInstances } from "../../../../scripts/mobile-paired-e2e.ts";

const root = resolve(import.meta.dirname, "../../../..");
const hostBin = process.env.GOAT2_REAL_HOST_BIN ?? join(root, "target/debug/goat2-host");
const ENDS = [basename(hostBin), "goat2-dev-pen-rust", "goat2-pen-rust"];
const scratch = join(homedir(), ".cache/goat2/scratch");
const TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".css": "text/css", ".json": "application/json",
  ".svg": "image/svg+xml", ".wasm": "application/wasm", ".woff2": "font/woff2", ".ico": "image/x-icon", ".png": "image/png",
};

/** The dev origins from which a debug host lets frames be shown. The second one is for a run beside another. */
const WEB_PORT = 5733;
const WEB = process.env.GOAT2_E2E_BESIDE ? { listen: "::1", name: "localhost" } : { listen: "127.0.0.1", name: "127.0.0.1" };

export const AGENT = { instanceId: "replay-dev", model: "replay-dev" } as const;

type Rpc = { readonly status: number; readonly json: Record<string, any> };

async function freePort(): Promise<number> {
  const server = createTcpServer();
  await new Promise<void>(done => server.listen(0, "127.0.0.1", done));
  const { port } = server.address() as AddressInfo;
  await new Promise(done => server.close(done));
  return port;
}

function programOf(pid: number): string {
  try {
    // Linux says so when the program was built again meanwhile.
    return process.platform === "linux" ? readlinkSync("/proc/" + pid + "/exe").replace(/ \(deleted\)$/, "") : execFileSync("/bin/ps", ["-o", "comm=", "-p", String(pid)], { encoding: "utf8", windowsHide: true }).trim();
  } catch {
    return "";
  }
}

/** A run that is stopped ends its rig, and the case that was under way can still start a host after that. */
const atExit: (() => void)[] = [];
process.once("exit", () => { for (const end of atExit) end(); });

export class AppsRig {
  readonly dir: string;
  readonly dataDir: string;
  readonly log: string;
  webUrl = "";
  ws!: HostSocket;
  private host: ChildProcess | undefined;
  private web: Server | undefined;
  private port = 0;
  /** Of the listener that a host opens for webhooks from elsewhere. */
  private webhookPort = 0;
  /** The same after a restart: a desktop window is told the new one, and this page is not. */
  private token = randomUUID() as string;
  /** The desktop app, when its window is the one under test. */
  desktop: ElectronApplication | undefined;

  /** The hosts of this run and their network helpers, which go on when their host is killed. */
  private readonly started = new Set<number>();
  private readonly endStarted = () => {
    this.noteStarted();
    // A number can belong to another program by now.
    for (const pid of this.started) {
      const program = programOf(pid);
      if (dirname(program) === dirname(hostBin) && ENDS.includes(basename(program))) try { process.kill(pid, "SIGKILL"); } catch { /* it ended by itself */ }
    }
    this.started.clear();
  };
  /** Names the worker that uses this folder. Two at once would each end the host of the other. */
  private readonly owner: string;
  private ownerPid() { return existsSync(this.owner) ? Number(readFileSync(this.owner, "utf8")) : 0; }

  constructor(name: string) {
    this.dir = join(scratch, "goat-apps-e2e", name);
    this.dataDir = assertIsolatedDataDir(join(this.dir, ".goat2-dev"), { home: homedir(), scratchRoots: [scratch] });
    this.log = join(this.dir, "host.log");
    this.owner = this.dir + ".worker";
    atExit.push(this.endStarted);
  }

  private noteStarted() {
    // Without one this is a case that was stopped, and still started a host after its rig had ended.
    if (![0, process.pid].includes(this.ownerPid())) return;
    for (const file of ["host.json", "pen/daemon.json"]) {
      const path = join(this.dataDir, file);
      // A host that was killed while it wrote can leave half a record.
      const pid = existsSync(path) ? /"pid": ?(\d+)/.exec(readFileSync(path, "utf8"))?.[1] : undefined;
      if (pid) this.started.add(Number(pid));
    }
  }

  /** An empty data folder with the agent of this suite. */
  async prepare() {
    // A worker that was killed while it wrote can leave an empty one.
    const isLeft = existsSync(this.owner), other = this.ownerPid();
    if (other > 0 && other !== process.pid && basename(programOf(other)) === "node") throw new Error("Another run uses " + this.dir + ". Its worker is process " + other + ".");
    mkdirSync(dirname(this.owner), { recursive: true });
    if (isLeft) rmSync(this.owner, { force: true });
    writeFileSync(this.owner, String(process.pid), { flag: "wx" });
    // A run that was killed with its worker could end nothing.
    this.endStarted();
    rmSync(this.dir, { recursive: true, force: true });
    mkdirSync(this.dataDir, { recursive: true, mode: 0o700 });
    const agent = replayProviderInstance(process.execPath, join(import.meta.dirname, "toolCallAgent.ts"), "none");
    writeFileSync(join(this.dataDir, "provider-instances.json"), JSON.stringify(scratchProviderInstances(agent)));
    this.port = await freePort();
    this.webhookPort = await freePort();
  }

  async start() {
    await this.prepare();
    cpSync(join(root, "apps/web/dist"), join(this.dir, "web"), { recursive: true });
    this.serveWeb();
    await this.startHost();
    await this.ws.command({ type: "client_settings_update", patch: { onboardingCompletedAt: new Date().toISOString() } });
  }

  /** The desktop app, which starts a host of its own in the data folder. */
  async startDesktop(env: Record<string, string> = {}) {
    await this.prepare();
    const desktop = join(root, "apps/desktop");
    // The cases look for English labels, and GOAT follows the language of the system.
    this.desktop = await _electron.launch({ executablePath: createRequire(join(desktop, "package.json"))("electron") as string, args: [desktop, "--lang=en-US"], env: { ...this.desktopEnv(), ...env } });
    const page = await this.desktop.firstWindow();
    // The window is there before its host listens.
    await expect.poll(() => fetch(this.base).then(() => true, () => false)).toBe(true);
    await page.getByRole("button", { name: /Continue without signing in|로그인 없이/ }).waitFor();
    const { token } = await page.evaluate(() => (window as unknown as { goat2Host: { getHostEndpoint(): { token: string } } }).goat2Host.getHostEndpoint());
    this.token = token;
    this.ws = await HostSocket.connect(this.port, token);
    await this.ws.command({ type: "client_settings_update", patch: { onboardingCompletedAt: new Date().toISOString() } });
    return page;
  }

  private desktopEnv() { return { ...hostEnv(process.env, this.dataDir), GOAT2_HOST_PORT: String(this.port), GOAT2_SHELL_PROBE: "0", ...(process.env.DISPLAY && { DISPLAY: process.env.DISPLAY }) } as Record<string, string>; }

  /** Ends the host of the desktop app, which then starts another one. */
  killDesktopHost() {
    this.noteStarted();
    const { pid } = JSON.parse(readFileSync(join(this.dataDir, "host.json"), "utf8")) as { pid: number };
    process.kill(pid, "SIGKILL");
  }

  get base() { return "http://127.0.0.1:" + this.port; }
  get webhookBase() { return "http://127.0.0.1:" + this.webhookPort; }

  async startHost() {
    this.webUrl = "http://" + WEB.name + ":" + WEB_PORT;
    const env = {
      ...hostEnv(process.env, this.dataDir), GOAT2_HOST_PORT: String(this.port), GOAT2_HOST_TOKEN: this.token, GOAT2_WEB_URL: this.webUrl, GOAT2_SHELL_PROBE: "0",
      GOAT2_WEBHOOK_LISTEN_ADDR: "127.0.0.1:" + this.webhookPort,
    };
    const err = openSync(this.log, "a");
    const host = spawn(hostBin, ["serve"], { env, stdio: ["ignore", "pipe", err], windowsHide: true });
    closeSync(err);
    this.host = host;
    // The host writes its addresses in one line once it listens.
    await new Promise<void>((ready, failed) => {
      createInterface({ input: host.stdout }).on("line", line => { if (line.includes('"wsUrl"')) ready(); });
      host.once("exit", () => failed(new Error("goat2-host ended early, see " + this.log)));
    });
    this.ws = await HostSocket.connect(this.port, this.token);
  }

  /** Ends the host. SIGKILL gives it no time for anything, as a crash does. */
  async stopHost(signal: "SIGTERM" | "SIGKILL" = "SIGTERM") {
    const host = this.host;
    if (!host || host.exitCode !== null || host.signalCode !== null) return;
    this.noteStarted();
    const gone = once(host, "exit");
    if (signal === "SIGTERM") this.ws.close();
    host.kill(signal);
    await gone;
    this.ws.close();
  }

  /** Quits the desktop app. It asks first while a thread is busy, and one is for a moment after its last answer. */
  async quitDesktop() {
    const busy = () => fetch(this.base + "/lifecycle", { headers: { authorization: "Bearer " + this.token } })
      .then(async (answer) => (await answer.json() as { busyThreads?: number }).busyThreads ?? 0)
      // A host that was started again has another token.
      .catch(() => 0);
    await expect.poll(busy, { intervals: [15] }).toBe(0);
    this.ws.close();
    await this.desktop?.close();
    this.desktop = undefined;
  }

  async stop() {
    try {
      if (this.desktop) await this.quitDesktop();
      await this.stopHost();
    } finally {
      this.endStarted();
      rmSync(this.owner, { force: true });
      this.web?.closeAllConnections();
      await new Promise<void>(done => this.web ? this.web.close(() => done()) : done());
    }
  }

  /** What the desktop preload tells a window about its host. */
  get windowConfig() { return { wsUrl: "ws://127.0.0.1:" + this.port + "/ws", token: this.token }; }

  /** The built app, with the headers of its frame page. */
  private serveWeb() {
    const dist = join(this.dir, "web"), start = join(dist, "index.html");
    const shellPolicy = /\/artifact-shell\.html\n((?: {2}.*\n)+)/.exec(readFileSync(join(dist, "_headers"), "utf8"))?.[1] ?? "";
    this.web = createServer((request, response) => {
      const path = normalize(new URL(request.url ?? "/", "http://local").pathname);
      const file = join(dist, path);
      const known = path !== "/" && file.startsWith(dist) && existsSync(file) && extname(file) !== "";
      response.setHeader("content-type", known ? TYPES[extname(file)] ?? "application/octet-stream" : "text/html; charset=utf-8");
      if (path === "/artifact-shell.html") {
        for (const line of shellPolicy.trim().split("\n").filter(line => !line.trim().startsWith("!"))) {
          const at = line.indexOf(":");
          response.setHeader(line.slice(0, at).trim(), line.slice(at + 1).trim());
        }
      }
      response.end(readFileSync(known ? file : start));
    });
    this.web.listen(WEB_PORT, WEB.listen);
  }

  async rpc(op: string, body: Record<string, unknown> = {}): Promise<Rpc> {
    const response = await fetch(this.base + "/api/apps/rpc/" + op, {
      method: "POST", headers: { authorization: "Bearer " + this.token, "content-type": "application/json" }, body: JSON.stringify(body),
    });
    return { status: response.status, json: await response.json() as Record<string, any> };
  }

  /** Stores a value as the app's page does, without a window. */
  async store(appId: string, key: string, value: string) {
    const { json } = await this.rpc("open", { appId, shell: { kind: "web", origin: this.webUrl } });
    const { bridgeHandle, frameGeneration } = (json.render ?? json) as { bridgeHandle: string; frameGeneration: number };
    const answer = await fetch(this.base + "/api/artifacts/storage/set", {
      method: "POST", headers: { authorization: "Bearer " + bridgeHandle, "content-type": "application/json", origin: this.webUrl }, body: JSON.stringify({ frameGeneration, key, value }),
    });
    if (!answer.ok) throw new Error("not stored: " + await answer.text());
  }

  /** What a message to a bot names, so that it reaches the machine whose bot it is. */
  async botHub() {
    const { subId, first } = await this.ws.subscribe({ type: "subscribe_host_status" }, "host_status");
    this.ws.send({ type: "unsubscribe", subId });
    const { nodeId, clusterId, generation, rosterRevision } = first.poolOwner as Record<string, unknown>;
    return { nodeId, clusterId, generation, rosterRevision };
  }

  /** Starts a thread whose agent makes exactly these calls, and gives what the host answered to each. */
  async agent(calls: ReadonlyArray<AgentCall>, options: Record<string, unknown> = {}) {
    const started = await this.ws.command({ type: "start_thread", kind: "user", title: "Apps agent", cwd: this.dir, modelSelection: AGENT, text: prompt(calls), ...options });
    const threadId = String(started.threadId);
    return { threadId, answers: await this.answers(threadId, calls.length) };
  }

  async tell(threadId: string, calls: ReadonlyArray<AgentCall>, options: Record<string, unknown> = {}) {
    return this.answersOf(threadId, calls.length, () => this.ws.command({ type: "send_input", threadId, text: prompt(calls), mode: "followup", ...options }));
  }

  /** What the agent of a thread answers to a run that something else starts. */
  async answersOf(threadId: string, count: number, start: () => Promise<unknown>) {
    const before = (await this.answers(threadId, 0)).map(answer => answer.id);
    await start();
    return this.answers(threadId, count, before);
  }

  /** Waits for the agent's own lines: each call is answered in one message. */
  private async answers(threadId: string, count: number, before: ReadonlyArray<string> = []) {
    const text: string[] = [];
    const found = Promise.withResolvers<void>();
    const fresh = () => answered(text).filter(answer => !before.includes(answer.id));
    const read = (lines: ReadonlyArray<unknown>) => {
      text.push(...lines.map(line => JSON.stringify(line)));
      if (fresh().length >= count) found.resolve();
    };
    const stop = this.ws.listen(frame => {
      if (frame.threadId !== threadId) return;
      if (frame.type === "thread_event") read([frame.line]);
      if (frame.type === "thread_event_batch") read(frame.lines as unknown[]);
    });
    const { subId } = await this.ws.subscribe({ type: "subscribe_thread", threadId, after: null }, "thread_caught_up");
    read([]);
    await found.promise;
    stop();
    this.ws.send({ type: "unsubscribe", subId });
    return fresh();
  }
}

function answered(lines: ReadonlyArray<string>): AgentAnswer[] {
  const found = [...lines.join().matchAll(/E2E_ANSWER ([A-Za-z0-9+/=]+) END/g)].map(match => Buffer.from(match[1] ?? "", "base64").toString("utf8"));
  return [...new Set(found)].map(answer => JSON.parse(answer) as AgentAnswer).sort((a, b) => a.n - b.n);
}

/** `beside` is sent without waiting for the answer to the call before it, as an agent does with several calls at once. */
export type AgentCall = { readonly path: string; readonly args?: Record<string, unknown>; readonly beside?: true };
export type AgentAnswer = { readonly id: string; readonly n: number; readonly path: string; readonly ok: boolean; readonly text: string };

export function prompt(calls: ReadonlyArray<AgentCall>) {
  return "E2E_CALLS " + Buffer.from(JSON.stringify({ at: Date.now() + Math.random(), calls })).toString("base64") + " END";
}
