#!/usr/bin/env node
// Paired mobile E2E harness (2026-12-10): boots an isolated GOAT Dev host in a scratch data folder, seeds it with a
// project, threads and a GOAT Bot conversation through the Replay (dev) provider, mints a real Pen pairing link, pairs
// the shared iOS Simulator or Android emulator to it, accepts the pairing on the host, opens the screen under test and
// tears everything down on exit. It never reads or writes a live data home (~/.goat2, ~/.goat2-dev, ~/.t3, ...).
//
//   node scripts/mobile-paired-e2e.ts --platform ios                      GOAT Dev iPhone, seeded, held until Ctrl-C
//   node scripts/mobile-paired-e2e.ts --platform android --open-thread simulator
//   node scripts/mobile-paired-e2e.ts --platform ios --open-bot --live-turn
//   node scripts/mobile-paired-e2e.ts --platform none                     host smoke: seed, invite, verify, stop
//
// Options:
//   --platform ios|android|none   required
//   --device <name> | --udid <id> iOS Simulator (default "GOAT Dev iPhone")
//   --serial <id>                 Android device (default: the only one adb lists)
//   --open-thread <key|live>      open a seeded thread (including limit, board or persistence) or the live turn after pairing
//   --open-bot | --open-settings | --route <path>   open another screen after pairing (one target)
//   --live-turn                   start one streaming turn after pairing (Replay (dev) unless --live-model)
//   --live-model <instance:model> e.g. codex:gpt-6-luna (keeps that provider on; its own sign-in is used)
//   --no-seed  --no-accept  --keep (keep the scratch run)  --keep-device (do not shut down a simulator it booted)
//   --exit-after-pair             tear down once paired and the target opened (default for scripted runs: --hold)
//   --host-bin <path>             goat2-host to clone (default target/debug/goat2-host, else goat2-host on PATH)
//   --pen go|rust                 the scratch host's Pen implementation (default go). rust (Phase 4a-2, coordinator item
//                                 C-1) stages goat2-dev-pen-rust beside goat2-host instead of goat2-dev-pen, starts the
//                                 host with GOAT_PEN_IMPL=rust and, before pairing, checks the node's status says
//                                 impl rust and host_status.penImpl says Rust runs
//   --pen-bin <path>              goat2-dev-pen-rust to stage with --pen rust (default: beside the host, else
//                                 target/debug/goat2-dev-pen-rust; build it with cargo build -p goat2-pen-cli --bin goat2-dev-pen-rust)
//   --name <run>                  scratch run folder name (default latest)
//   --timeout-s <n>               per-step timeout (default 180)
//
// stdout gets one JSON line when the phone is paired (or, for --platform none, once the invite is minted):
// { hostUrl, port, dataDir, pairUrl, pid, environmentId, pairQr, pairing, threads, links, device, pen }. Progress goes to
// stderr. SIGINT / SIGTERM tear down: host stopped (SIGTERM, then SIGKILL after its grace), its Pen node gone,
// adb reverses removed, a simulator this run booted shut down, the scratch run removed unless --keep.
import * as cp from "node:child_process";
import * as fs from "node:fs";
import * as net from "node:net";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import type { ThreadCard } from "../packages/contracts-rs/src/generated/ThreadCard.ts";
import type { BoardWsAction } from "../packages/contracts-rs/src/generated/BoardWsAction.ts";
import type { BoardWsActionResult } from "../packages/contracts-rs/src/generated/BoardWsActionResult.ts";

// A relative path: Repo Hygiene runs these scripts with bare Node and no node_modules, so @goat2/client cannot resolve.
import { readyPoolOwner, type HostStatus } from "../packages/goat2-client/src/hostStatus.ts";
import { MOBILE_APP_IDENTITY } from "../packages/goat2-client/src/shared/mobileAppIdentity.ts";
import {
  LIVE_TURN_PROMPT,
  replayScript,
  SEED_BOT_PROMPT,
  SEED_PROJECT_TITLE,
  SEED_THREADS,
} from "./lib/mobile-e2e/fixtures.ts";
import { HostCommandError, HostSocket } from "./lib/mobile-e2e/host-client.ts";
import { isMain, REPLAY_MODEL_ID } from "./lib/mobile-e2e/replay-acp-agent.ts";

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const SCHEME = MOBILE_APP_IDENTITY.development.scheme;
const ANDROID_PACKAGE = MOBILE_APP_IDENTITY.development.androidPackage;
const REPLAY_INSTANCE = "replay-dev";
/** Executables cloned beside goat2-host: the CLI and the MCP bridge every ACP agent (Replay included) needs. */
const HOST_SIBLINGS = ["goat2", "goat2-acp-mcp-bridge"];
/** macOS sun_path is 104 bytes with its NUL; Pen's control socket lives at <dataDir>/pen/control.sock. */
const MAX_SOCKET_PATH = 103;
/** Built-in drivers saved off before the host starts, so none is probed or listed on the scratch host. */
const BUILT_IN_INSTANCES = ["codex", "claudeAgent", "grok", "fx", "antigravity", "pi", "omo", "mhc", "cursor", "opencode", "muse"];

export type Target =
  | { readonly kind: "thread"; readonly key: string }
  | { readonly kind: "bot" }
  | { readonly kind: "settings" }
  | { readonly kind: "route"; readonly path: string };

export interface Options {
  readonly platform: "ios" | "android" | "none";
  readonly device: string;
  readonly udid?: string;
  readonly serial?: string;
  readonly target?: Target;
  readonly seed: boolean;
  readonly accept: boolean;
  readonly liveTurn: boolean;
  readonly liveModel: { readonly instanceId: string; readonly model: string };
  readonly hold: boolean;
  readonly keep: boolean;
  readonly keepDevice: boolean;
  readonly hostBin?: string;
  /** The scratch host's Pen implementation (GOAT_PEN_IMPL); rust stages goat2-dev-pen-rust (coordinator item C-1). */
  readonly pen: PenImplName;
  readonly penBin?: string;
  readonly runDir: string;
  readonly timeoutMs: number;
}

export type PenImplName = "go" | "rust";

export function parseArgs(argv: ReadonlyArray<string>, home: string = os.homedir()): Options {
  let platform: Options["platform"] | undefined;
  let device = "GOAT Dev iPhone";
  let udid: string | undefined;
  let serial: string | undefined;
  const targets: Target[] = [];
  let seed = true;
  let accept = true;
  let liveTurn = false;
  let liveModel = { instanceId: REPLAY_INSTANCE, model: REPLAY_MODEL_ID };
  let exitAfterPair = false;
  let keep = false;
  let keepDevice = false;
  let hostBin: string | undefined;
  let pen: PenImplName = "go";
  let penBin: string | undefined;
  let name = "latest";
  let timeoutS = 180;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i] as string;
    const value = () => {
      const next = argv[++i];
      if (next === undefined || next.startsWith("--")) throw new Error(arg + " needs a value");
      return next;
    };
    switch (arg) {
      case "--platform": {
        const p = value();
        if (p !== "ios" && p !== "android" && p !== "none") throw new Error("--platform must be ios, android or none");
        platform = p;
        break;
      }
      case "--device": device = value(); break;
      case "--udid": udid = value(); break;
      case "--serial": serial = value(); break;
      case "--open-thread": targets.push({ kind: "thread", key: value() }); break;
      case "--open-bot": targets.push({ kind: "bot" }); break;
      case "--open-settings": targets.push({ kind: "settings" }); break;
      case "--route": targets.push({ kind: "route", path: value() }); break;
      case "--no-seed": seed = false; break;
      case "--no-accept": accept = false; break;
      case "--live-turn": liveTurn = true; break;
      case "--live-model": {
        const m = /^([a-zA-Z0-9_-]+):(\S+)$/.exec(value());
        if (!m) throw new Error("--live-model needs instance:model, e.g. codex:gpt-6-luna");
        liveModel = { instanceId: m[1] as string, model: m[2] as string };
        break;
      }
      case "--exit-after-pair": exitAfterPair = true; break;
      case "--keep": keep = true; break;
      case "--keep-device": keepDevice = true; break;
      case "--host-bin": hostBin = value(); break;
      case "--pen": {
        const p = value();
        if (p !== "go" && p !== "rust") throw new Error("--pen must be go or rust");
        pen = p;
        break;
      }
      case "--pen-bin": penBin = value(); break;
      case "--name": {
        name = value();
        if (!/^[a-zA-Z0-9_-]{1,32}$/.test(name)) throw new Error("--name: letters, digits, - and _ only (at most 32)");
        break;
      }
      case "--timeout-s": {
        timeoutS = Number(value());
        if (!Number.isFinite(timeoutS) || timeoutS < 10) throw new Error("--timeout-s needs a number of seconds >= 10");
        break;
      }
      default:
        throw new Error("unknown argument " + arg);
    }
  }
  if (platform === undefined) throw new Error("--platform ios|android|none is required");
  if (targets.length > 1) throw new Error("pick one target: --open-thread, --open-bot, --open-settings or --route");
  if (targets[0]?.kind === "thread" && targets[0].key === "persistence" &&
      (!seed || liveTurn || argv.includes("--live-model"))) {
    throw new Error("--open-thread persistence requires seeding and cannot use a live provider");
  }
  if (!seed && targets[0]?.kind === "thread" && targets[0].key === "limit") throw new Error("--open-thread limit requires seeding");
  if (!seed && targets[0]?.kind === "thread" && targets[0].key === "board") throw new Error("--open-thread board requires seeding");
  if (targets[0]?.kind === "thread" && targets[0].key === "limit" && liveTurn && liveModel.instanceId === "codex") throw new Error("--open-thread limit cannot share the Codex instance with a live turn");
  if (penBin !== undefined && pen !== "rust") throw new Error("--pen-bin needs --pen rust");
  return {
    platform,
    device,
    ...(udid === undefined ? {} : { udid }),
    ...(serial === undefined ? {} : { serial }),
    ...(targets[0] === undefined ? {} : { target: targets[0] }),
    seed,
    accept,
    liveTurn,
    liveModel,
    hold: platform !== "none" && !exitAfterPair,
    keep,
    keepDevice,
    ...(hostBin === undefined ? {} : { hostBin }),
    pen,
    ...(penBin === undefined ? {} : { penBin }),
    runDir: path.join(home, ".cache", "goat2", "scratch", "mobile-paired-e2e", name),
    timeoutMs: timeoutS * 1000,
  };
}

/** Seed and verify a real board through the same commands as a paired client. */
export async function seedBoard(
  ws: { command(frame: { type: string; action: BoardWsAction }): Promise<Record<string, unknown>> },
  threads: ReadonlyArray<{ key: string; threadId: string }>,
) {
  const thread = (key: string) => {
    const found = threads.find((item) => item.key === key);
    if (!found) throw new Error("board seed missing thread: " + key);
    return found.threadId;
  };
  const boardId = "brd_" + thread("board");
  const action = async (request: BoardWsAction): Promise<BoardWsActionResult> => {
    const value = await ws.command({ type: "board_action", action: request });
    const result = value.boardAction as BoardWsActionResult | undefined;
    if (!result || result.action !== request.action) throw new Error("board seed: invalid " + request.action + " response");
    return result;
  };
  for (const key of ["fix", "simulator"]) await action({ action: "join_thread", boardId, threadId: thread(key) });
  const outcomes = [
    { id: "o1", text: "CI green on the release branch" },
    { id: "o2", text: "Signed iOS and Android builds uploaded" },
    { id: "o3", text: "Release notes reviewed" },
  ];
  await action({ action: "plan_update", input: { boardId, expectedRevision: 0, goal: { title: "Ship release 2.4", line: "Green CI, signed builds and release notes by Friday." }, outcomes } });
  const posts = [
    { kind: "progress", text: "Release branch CI is running." },
    { kind: "done", text: "Release notes are ready for review." },
    { kind: "blocked", text: "The Android signing key is awaiting access." },
    { kind: "ask", text: "Who can approve the release notes?" },
  ] as const;
  for (const post of posts) await action({ action: "post", input: { boardId, ...post, clientRequestId: "mobile-board-seed-" + post.kind } });
  const read = await action({ action: "read", input: { boardId } });
  const plan = await action({ action: "plan_read", input: { boardId } });
  const members = await action({ action: "members", input: { boardId } });
  if (read.action !== "read" || plan.action !== "plan_read" || members.action !== "members") throw new Error("board seed: invalid verification responses");
  const eventSeqs: Record<string, number> = {};
  let previous = 0;
  for (const post of posts) {
    const event = read.result.events.find((item) => item.kind === post.kind && item.text === post.text);
    if (!event || event.seq <= previous) throw new Error("board seed: missing or out-of-order " + post.kind + " event");
    previous = event.seq;
    eventSeqs[post.kind] = event.seq;
  }
  const actualPlan = plan.result.plan;
  const outcomeIds = actualPlan.outcomes.map((outcome) => outcome.id);
  if (actualPlan.revision < 1 || actualPlan.goal?.title !== "Ship release 2.4" || outcomeIds.join(",") !== "o1,o2,o3") throw new Error("board seed: plan or outcomes missing");
  const activeMembers = members.result.members.filter((member) => member.active).length;
  if (activeMembers < 2 || !["fix", "simulator"].every((key) => members.result.members.some((member) => member.active && member.threadKey === thread(key)))) throw new Error("board seed: fewer than 2 active joined members");
  return { boardId, epoch: read.result.epoch, highWater: read.result.highWater, eventSeqs, outcomeIds, activeMembers };
}

/** The path with its existing part resolved through symlinks (the rest appended as written). */
function resolveExisting(p: string): string {
  let head = p;
  const rest: string[] = [];
  while (!fs.existsSync(head)) {
    const parent = path.dirname(head);
    if (parent === head) break;
    rest.unshift(path.basename(head));
    head = parent;
  }
  return path.join(fs.existsSync(head) ? fs.realpathSync(head) : head, ...rest);
}

const inside = (child: string, parent: string) => child === parent || child.startsWith(parent + path.sep);

/**
 * Refuses any data dir that is, or resolves into, a live GOAT data home (~/.goat2, ~/.goat2-dev, ~/.goat2-release,
 * ~/.goat, ~/.t3, the CLIsu volume), lies outside the scratch roots, is not named .goat2-dev (the Dev Pen channel the
 * Dev app pairs with) or would give Pen a control socket path macOS cannot bind. Returns the dir as given.
 */
export function assertIsolatedDataDir(dataDir: string, opts: { readonly home: string; readonly scratchRoots: ReadonlyArray<string> }): string {
  if (!path.isAbsolute(dataDir)) throw new Error("refusing data dir " + dataDir + ": it must be an absolute path");
  if (path.basename(dataDir) !== ".goat2-dev") {
    throw new Error("refusing data dir " + dataDir + ": its folder must be named .goat2-dev (the Dev Pen channel)");
  }
  const live = [".goat2", ".goat2-dev", ".goat2-release", ".goat", ".t3"].map((d) => path.join(opts.home, d));
  live.push("/Volumes/CLIsu");
  const written = path.normalize(dataDir);
  const resolved = resolveExisting(written);
  for (const root of live) {
    for (const candidate of [root, resolveExisting(root)]) {
      if (inside(written, candidate) || inside(resolved, candidate)) {
        throw new Error("refusing data dir " + dataDir + ": it is inside live GOAT data (" + root + ")");
      }
    }
  }
  const roots = opts.scratchRoots.map((r) => resolveExisting(path.normalize(r)));
  if (!roots.some((r) => inside(resolved, r) && resolved !== r)) {
    throw new Error("refusing data dir " + dataDir + ": it is outside the scratch root (" + opts.scratchRoots.join(", ") + ")");
  }
  const socket = path.join(resolved, "pen", "control.sock");
  if (Buffer.byteLength(socket) > MAX_SOCKET_PATH) {
    throw new Error("refusing data dir " + dataDir + ": the Pen control socket path would be " + Buffer.byteLength(socket) + " bytes (max " + MAX_SOCKET_PATH + "); use a shorter --name");
  }
  return dataDir;
}

/** The scratch host's whole environment: an allowlist from the parent plus the scratch host settings. */
export function hostEnv(parent: NodeJS.ProcessEnv, dataDir: string, pen: PenImplName = "go"): Record<string, string> {
  const env: Record<string, string> = {};
  for (const key of ["HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "TMPDIR", "SHELL"]) {
    const v = parent[key];
    if (v !== undefined && v !== "") env[key] = v;
  }
  env.PATH = "/usr/bin:/bin:/usr/sbin:/sbin";
  env.GOAT2_DATA_DIR = dataDir;
  env.GOAT2_HOST_PORT = "0";
  env.GOAT2_HOST_OWNER = "service";
  // The parent's GOAT_PEN_IMPL never leaks in (allowlist above); the run's --pen choice is set explicitly.
  if (pen === "rust") env.GOAT_PEN_IMPL = "rust";
  return env;
}

/**
 * Why the scratch host's Pen is not the implementation the run asked for, or undefined when it is: the node's own
 * `status` (a Rust daemon answers with "impl":"rust", Go with no impl) and the host's `host_status.penImpl` (active,
 * and no `blocked`: Rust runs, CONTRACT Phase 4a-2).
 */
export function penImplProblem(want: PenImplName, nodeStatus: Record<string, unknown>, hostPenImpl: unknown): string | undefined {
  const nodeImpl = nodeStatus["impl"];
  if (want === "rust" && nodeImpl !== "rust") return "the scratch Pen node's status says impl " + JSON.stringify(nodeImpl ?? null) + ", not rust";
  if (want === "go" && nodeImpl !== undefined) return "the scratch Pen node's status says impl " + JSON.stringify(nodeImpl) + ", not Go";
  const host = (hostPenImpl ?? {}) as { active?: unknown; blocked?: unknown };
  if (want === "rust" && host.active !== "rust") return "host_status.penImpl.active is " + JSON.stringify(host.active ?? null) + ", not rust";
  if (want === "rust" && host.blocked !== undefined) return "host_status.penImpl.blocked is " + JSON.stringify(host.blocked);
  if (want === "go" && host.active !== undefined && host.active !== "go") return "host_status.penImpl.active is " + JSON.stringify(host.active) + ", not go";
  return undefined;
}

/** The provider-instances.json entry for Replay (dev): a local ACP command, no network and no sign-in. */
export function replayProviderInstance(node: string, agent: string, script: string) {
  return {
    instanceId: REPLAY_INSTANCE,
    driver: "acpRegistry",
    acpAgentId: REPLAY_INSTANCE,
    displayName: "Replay (dev)",
    enabled: true,
    config: { source: "local", commandPath: node, commandArgs: JSON.stringify([agent, "--script", script]) },
  };
}

/** provider-instances.json for the scratch host: Replay (dev) on, every built-in off except `keepOn`. */
export function scratchProviderInstances(replay: ReturnType<typeof replayProviderInstance>, keepOn?: string) {
  return [
    replay,
    ...BUILT_IN_INSTANCES.filter((id) => id !== keepOn).map((id) => ({ instanceId: id, driver: id, enabled: false })),
  ];
}

/**
 * The id a paired phone knows this machine by (phone_machine / phone_hello environmentId): the device id the host
 * writes once to <dataDir>/environment-id. Thread links must use it; the Pen node id is a different id.
 */
export function readEnvironmentId(dataDir: string): string | undefined {
  try {
    const id = fs.readFileSync(path.join(dataDir, "environment-id"), "utf8").trim();
    return id === "" ? undefined : id;
  } catch {
    return undefined;
  }
}

/** Error text with every Pen pair link's invite payload masked (a child's stderr can echo the link). */
export function redactPairLinks(text: string): string {
  return text.replace(/([a-z0-9-]+:\/\/pair\?pen=)[A-Za-z0-9_-]+/g, "$1<redacted>");
}


export function iosCommands(udid: string, url: string) {
  return {
    boot: ["xcrun", "simctl", "boot", udid],
    waitBooted: ["xcrun", "simctl", "bootstatus", udid, "-b"],
    open: ["xcrun", "simctl", "openurl", udid, url],
    shutdown: ["xcrun", "simctl", "shutdown", udid],
  };
}

const shellQuote = (s: string) => "'" + s.replaceAll("'", "'\\''") + "'";

/** adb lines: Metro (8081) and the host port reversed, the link opened in the Dev app, the reverses removed. */
export function androidCommands(serial: string, url: string, hostPort: number, pkg: string = ANDROID_PACKAGE) {
  const adb = (...a: string[]) => ["adb", "-s", serial, ...a];
  const ports = [8081, hostPort];
  return {
    reverse: ports.map((p) => adb("reverse", "tcp:" + p, "tcp:" + p)),
    open: adb("shell", "am start -W -a android.intent.action.VIEW -d " + shellQuote(url) + " " + pkg),
    unreverse: ports.map((p) => adb("reverse", "--remove", "tcp:" + p)),
  };
}

export type LinkTarget =
  | { readonly kind: "thread"; readonly environmentId: string; readonly threadId: string }
  | { readonly kind: "bot" }
  | { readonly kind: "settings" }
  | { readonly kind: "route"; readonly path: string };

/** A link into the Dev app (apps/mobile/src/Stack.tsx linking paths). */
export function deepLink(scheme: string, target: LinkTarget): string {
  switch (target.kind) {
    case "thread":
      return scheme + "://threads/" + encodeURIComponent(target.environmentId) + "/" + encodeURIComponent(target.threadId);
    case "bot":
      return scheme + "://bot";
    case "settings":
      return scheme + "://settings";
    case "route":
      return scheme + "://" + target.path.replace(/^\/+/, "");
  }
}

function formatV6(bytes: Buffer): string {
  const groups = Array.from({ length: 8 }, (_, i) => bytes.readUInt16BE(i * 2));
  let best = { at: -1, len: 0 };
  for (let i = 0; i < 8; ) {
    if (groups[i] !== 0) { i++; continue; }
    let j = i;
    while (j < 8 && groups[j] === 0) j++;
    if (j - i > best.len && j - i > 1) best = { at: i, len: j - i };
    i = j;
  }
  const hex = groups.map((g) => g.toString(16));
  if (best.at < 0) return hex.join(":");
  return hex.slice(0, best.at).join(":") + "::" + hex.slice(best.at + best.len).join(":");
}

/**
 * What a Pen pairing link offers (CONTRACT v1.7 "Pairing QR"): version, expiry, relays and direct addresses. The
 * node key and invite secret are skipped, so the result is safe to print.
 */
export function decodePairLink(link: string) {
  const m = /^([a-z0-9-]+):\/\/pair\?pen=([A-Za-z0-9_-]+)$/.exec(link.trim());
  if (!m) throw new Error("not a Pen pair link");
  const b = Buffer.from(m[2] as string, "base64url");
  if (b.length < 86) throw new Error("pair link is too short");
  const version = b[0] as number;
  const expiresAt = new Date(b.readUInt32BE(81) * 1000).toISOString();
  let at = 85;
  const relays: string[] = [];
  const count = b[at++] as number;
  for (let i = 0; i < count; i++) {
    const len = b[at++] as number;
    relays.push(b.subarray(at, at + len).toString("ascii"));
    at += len;
  }
  const direct: string[] = [];
  if (version >= 2 && at < b.length) {
    const n = b[at++] as number;
    for (let i = 0; i < n; i++) {
      const family = b[at++];
      const size = family === 6 ? 16 : 4;
      const ip = b.subarray(at, at + size);
      at += size;
      const port = b.readUInt16BE(at);
      at += 2;
      direct.push(family === 6 ? "[" + formatV6(ip) + "]:" + port : [...ip].join(".") + ":" + port);
    }
  }
  return { scheme: m[1] as string, version, expiresAt, relays, direct };
}

/** SIGTERM, then SIGKILL after `graceMs`, each to its process group when it leads one. Returns what ended it. */
export async function stopProcess(child: cp.ChildProcess, graceMs: number): Promise<"exited" | "SIGTERM" | "SIGKILL"> {
  if (child.exitCode !== null || child.signalCode !== null) return "exited";
  const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()));
  try {
    process.kill(-(child.pid as number), "SIGTERM");
  } catch {
    child.kill("SIGTERM");
  }
  // Cleared once the child is gone: a pending grace timer would hold this process (and node --test) open for graceMs.
  let grace: ReturnType<typeof setTimeout> | undefined;
  const timer = new Promise<"late">((resolve) => {
    grace = setTimeout(() => resolve("late"), graceMs);
  });
  const first = await Promise.race([exited.then(() => "ok" as const), timer]);
  clearTimeout(grace);
  if (first === "ok") return "SIGTERM";
  try {
    process.kill(-(child.pid as number), "SIGKILL");
  } catch {
    child.kill("SIGKILL");
  }
  await exited;
  return "SIGKILL";
}

// ---------------------------------------------------------------------------------------------------------------
// The run.

const log = (msg: string) => process.stderr.write("mobile-paired-e2e: " + msg + "\n");
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function run(argv: ReadonlyArray<string>, opts: { readonly allowFail?: boolean; readonly env?: NodeJS.ProcessEnv } = {}): string {
  const res = cp.spawnSync(argv[0] as string, argv.slice(1), { encoding: "utf8", env: opts.env ?? process.env, timeout: 120_000 });
  if (res.status !== 0 && !opts.allowFail) {
    throw new Error(argv.slice(0, 3).join(" ") + " failed (" + (res.status ?? res.signal) + "): " + redactPairLinks((res.stderr || res.stdout).trim()).slice(0, 400));
  }
  return res.stdout ?? "";
}

function cloneFile(from: string, to: string) {
  fs.rmSync(to, { force: true });
  fs.copyFileSync(from, to, fs.constants.COPYFILE_FICLONE);
  fs.chmodSync(to, 0o755);
}

function which(name: string): string | undefined {
  for (const dir of (process.env.PATH ?? "").split(path.delimiter)) {
    const p = path.join(dir, name);
    if (dir && fs.existsSync(p)) return p;
  }
  return undefined;
}

/**
 * Clones goat2-host and its siblings into the scratch bin and makes sure the Dev Pen node sits beside them: goat2-dev-pen,
 * or with --pen rust goat2-dev-pen-rust (and no goat2-dev-pen, so a Go node can never stand in for it).
 */
function prepareBin(bin: string, hostBin: string | undefined, pen: PenImplName, penBin: string | undefined): string {
  const candidate = hostBin ?? [path.join(REPO, "target", "debug", "goat2-host")].find((p) => fs.existsSync(p)) ?? which("goat2-host");
  if (candidate === undefined || !fs.existsSync(candidate)) throw new Error("no goat2-host found: build it (cargo build -p goat2-host) or pass --host-bin");
  const source = fs.realpathSync(candidate);
  fs.mkdirSync(bin, { recursive: true });
  cloneFile(source, path.join(bin, "goat2-host"));
  for (const sibling of HOST_SIBLINGS) {
    const from = path.join(path.dirname(source), sibling);
    if (!fs.existsSync(from)) throw new Error(sibling + " is missing beside " + source + " (build it with cargo build -p goat2-host)");
    cloneFile(from, path.join(bin, sibling));
  }
  if (pen === "rust") {
    fs.rmSync(path.join(bin, "goat2-dev-pen"), { force: true });
    const rustPen = penBin ?? [path.join(path.dirname(source), "goat2-dev-pen-rust"), path.join(REPO, "target", "debug", "goat2-dev-pen-rust")].find((p) => fs.existsSync(p));
    if (rustPen === undefined || !fs.existsSync(rustPen)) {
      throw new Error("no goat2-dev-pen-rust found: build it (cargo build -p goat2-pen-cli --bin goat2-dev-pen-rust) or pass --pen-bin");
    }
    cloneFile(fs.realpathSync(rustPen), path.join(bin, "goat2-dev-pen-rust"));
    log("pen goat2-dev-pen-rust " + fs.realpathSync(rustPen) + " (GOAT_PEN_IMPL=rust)");
  } else {
    fs.rmSync(path.join(bin, "goat2-dev-pen-rust"), { force: true });
    const goPen = path.join(bin, "goat2-dev-pen");
    if (!fs.existsSync(goPen)) {
      log("building goat2-dev-pen into " + bin + " (once)");
      run([path.join(REPO, "pen", "scripts", "devbuild.sh"), goPen]);
    }
  }
  log("host " + source);
  return path.join(bin, "goat2-host");
}

/** One `{"op":"status"}` on the Pen node's control socket: read-only, answered to any client by Go and Rust alike. */
function controlStatus(socket: string, timeoutMs = 5000): Promise<Record<string, unknown>> {
  return new Promise((resolve, reject) => {
    const c = net.createConnection(socket);
    let data = "";
    const timer = setTimeout(() => { c.destroy(); reject(new Error("no status from " + socket + " within " + timeoutMs + " ms")); }, timeoutMs);
    const done = (f: () => void) => { clearTimeout(timer); c.destroy(); f(); };
    c.setEncoding("utf8");
    c.once("connect", () => c.write('{"op":"status"}\n'));
    c.on("data", (chunk: string) => {
      data += chunk;
      const nl = data.indexOf("\n");
      if (nl < 0) return;
      try {
        const reply = JSON.parse(data.slice(0, nl)) as Record<string, unknown>;
        done(() => resolve(reply));
      } catch (e) {
        done(() => reject(e as Error));
      }
    });
    c.once("error", (e) => done(() => reject(e)));
  });
}

/** The fixture repository the seeded project opens. */
function makeRepo(dir: string) {
  fs.mkdirSync(path.join(dir, "src"), { recursive: true });
  fs.writeFileSync(path.join(dir, "README.md"), "# goat-mobile-demo\n\nFixture project for paired mobile E2E runs.\n");
  fs.writeFileSync(path.join(dir, "src", "pairing.ts"), "export const RETRY_WINDOW_MS = 2_000;\n");
  const git = (...a: string[]) => run(["git", "-C", dir, "-c", "user.email=e2e@goat.invalid", "-c", "user.name=GOAT E2E", ...a]);
  git("init", "-q", "-b", "main");
  git("add", ".");
  git("commit", "-qm", "Fixture project");
}

/** True while something answers on the unix socket. */
function socketAnswers(socket: string): Promise<boolean> {
  return new Promise((resolve) => {
    const c = net.createConnection(socket);
    c.once("connect", () => { c.destroy(); resolve(true); });
    c.once("error", () => resolve(false));
  });
}

/** Only seed the fresh local main once both roster and answering lease are published. */
export function seedOwner(frame: Record<string, unknown>) {
  const status = frame as HostStatus;
  const owner = readyPoolOwner(status);
  if (!owner || owner === "waiting" || status.poolMain || status.poolBrain?.answering !== owner.nodeId
    || owner.roster[owner.nodeId + "/goat"] !== "goat") return undefined;
  const { clusterId, nodeId, generation, rosterRevision } = owner;
  return { clusterId, nodeId, generation, rosterRevision };
}

async function waitUntil<T>(what: string, timeoutMs: number, probe: () => Promise<T | undefined> | T | undefined, everyMs = 250): Promise<T> {
  const end = Date.now() + timeoutMs;
  for (;;) {
    const got = await probe();
    if (got !== undefined) return got;
    if (Date.now() > end) throw new Error("timed out after " + timeoutMs + " ms waiting for " + what);
    await sleep(everyMs);
  }
}

/** Confirm the actual host transitions in the headless smoke. Device runs leave the same turn open for the UI. */
async function verifyPersistence(
  ws: HostSocket, threadId: string, firstRun: string, cards: ReadonlyMap<string, ThreadCard>, timeoutMs: number,
) {
  const control = (action: "pause" | "resume", expectedRunId: string) =>
    ws.command({ type: "persistence_control", threadId, action, expectedRunId });
  await control("pause", firstRun);
  await waitUntil("the confirmed pause", timeoutMs, () => {
    const card = cards.get(threadId);
    return card?.persistencePausedRunId === firstRun && !card.activeRunId && card.status === "idle" ? true : undefined;
  });
  await control("resume", firstRun);
  const nextRun = await waitUntil("a new persistent run", timeoutMs, () => {
    const card = cards.get(threadId);
    return card?.activeRunId && card.activeRunId !== firstRun && !card.persistencePausedRunId ? card.activeRunId : undefined;
  });
  try {
    await control("pause", firstRun);
    throw new Error("Stale pause was accepted");
  } catch (error) {
    if (!(error instanceof HostCommandError) || error.reason !== "not_allowed") throw error;
  }
  if (cards.get(threadId)?.activeRunId !== nextRun) throw new Error("Stale pause changed the active run");
  await ws.command({ type: "stop_thread", threadId });
  await waitUntil("the stopped turn without a resume option", timeoutMs, () => {
    const card = cards.get(threadId);
    return card?.latestRunOutcome === "stopped_by_person" && !card.activeRunId && !card.persistencePausedRunId ? true : undefined;
  });
  log("verified pause, resume, stale guard and stop");
}

async function main(argv: ReadonlyArray<string>) {
  const o = parseArgs(argv);
  const home = os.homedir();
  const scratchRoot = path.join(home, ".cache", "goat2", "scratch");
  const dataDir = assertIsolatedDataDir(path.join(o.runDir, ".goat2-dev"), { home, scratchRoots: [scratchRoot] });
  const bin = path.join(path.dirname(o.runDir), "bin");
  const cleanup: Array<() => Promise<void> | void> = [];
  let tornDown = false;
  const teardown = async (code: number) => {
    if (tornDown) return;
    tornDown = true;
    for (const step of cleanup.reverse()) {
      try {
        await step();
      } catch (e) {
        log("cleanup: " + (e as Error).message);
      }
    }
    process.exit(code);
  };
  process.on("SIGINT", () => void teardown(130));
  process.on("SIGTERM", () => void teardown(143));

  try {
    // Scratch: the previous run's folder is replaced; only this run's folder under the scratch root is touched.
    fs.rmSync(o.runDir, { recursive: true, force: true });
    fs.mkdirSync(dataDir, { recursive: true, mode: 0o700 });
    fs.chmodSync(o.runDir, 0o700);
    if (!o.keep) {
      cleanup.push(() => {
        // Checked again at delete time: the folder must still resolve inside the scratch root.
        assertIsolatedDataDir(path.join(o.runDir, ".goat2-dev"), { home, scratchRoots: [scratchRoot] });
        fs.rmSync(o.runDir, { recursive: true, force: true });
      });
    }
    const hostExe = prepareBin(bin, o.hostBin, o.pen, o.penBin);
    const cliEnv = { HOME: home, PATH: "/usr/bin:/bin" };
    const cli = (...a: string[]) => JSON.parse(run([path.join(bin, "goat2"), "--json", "--data-dir", dataDir, ...a], { env: cliEnv }) || "{}");

    const replayFile = path.join(o.runDir, "replay.json");
    fs.writeFileSync(replayFile, JSON.stringify(replayScript()));
    const seedLimit = o.target?.kind === "thread" && o.target.key === "limit";
    const seedPersistence = o.target?.kind === "thread" && o.target.key === "persistence";
    const fixtureCodex = seedLimit || seedPersistence;
    const codexBin = path.join(o.runDir, "fixture-codex");
    if (fixtureCodex) {
      // The wrapper embeds only paths controlled by this run; no inherited provider or credentials.
      const quote = (s: string) => "'" + s.replace(/'/g, "'\\''") + "'";
      const agent = path.join(REPO, "scripts/lib/mobile-e2e/usage-limit-codex.ts");
      const scenario = seedPersistence ? " --persistence" : "";
      fs.writeFileSync(codexBin, "#!/bin/sh\nexec " + quote(process.execPath) + " " + quote(agent) + scenario + " \"$@\"\n", { mode: 0o700 });
      fs.mkdirSync(path.join(o.runDir, "codex-home"));
    }
    const instances: Array<Record<string, unknown>> = scratchProviderInstances(
      replayProviderInstance(process.execPath, path.join(REPO, "scripts", "lib", "mobile-e2e", "replay-acp-agent.ts"), replayFile),
      fixtureCodex ? "codex" : o.liveTurn ? o.liveModel.instanceId : undefined,
    );
    if (fixtureCodex) {
      if (o.liveTurn) {
        const disabled = instances.findIndex((instance) => instance.instanceId === o.liveModel.instanceId);
        if (disabled >= 0) instances.splice(disabled, 1);
      }
      instances.push({ instanceId: "codex", driver: "codex", enabled: true, config: { binaryPath: codexBin, homePath: path.join(o.runDir, "codex-home") } });
    }
    fs.writeFileSync(
      path.join(dataDir, "provider-instances.json"),
      JSON.stringify(instances),
    );

    // Host.
    const logFd = fs.openSync(path.join(o.runDir, "host.log"), "w");
    const host = cp.spawn(hostExe, ["serve"], { env: hostEnv(process.env, dataDir, o.pen), stdio: ["ignore", logFd, logFd], detached: true });
    cleanup.push(async () => {
      const how = await stopProcess(host, 20_000);
      log("host stopped (" + how + ")");
      const pen = path.join(dataDir, "pen", "control.sock");
      const penGone = () => waitUntil("the scratch Pen node to stop", 15_000, async () => ((await socketAnswers(pen)) ? undefined : true));
      await penGone().catch(async (e) => {
        log(String(e) + "; killing the host's process group");
        try {
          process.kill(-(host.pid as number), "SIGKILL");
        } catch {}
        await penGone();
      });
    });
    const record = await waitUntil("host.json", o.timeoutMs, () => {
      if (host.exitCode !== null) throw new Error("goat2-host exited (" + host.exitCode + "); see " + path.join(o.runDir, "host.log"));
      try {
        return JSON.parse(fs.readFileSync(path.join(dataDir, "host.json"), "utf8")) as { port: number; token: string; pid: number };
      } catch {
        return undefined;
      }
    });
    const health = (await (await fetch("http://127.0.0.1:" + record.port + "/health")).json()) as { pid: number; dataDir: string };
    if (health.pid !== host.pid || fs.realpathSync(health.dataDir) !== fs.realpathSync(dataDir)) {
      throw new Error("another server answers on the scratch host port");
    }
    log("scratch host pid " + host.pid + " on 127.0.0.1:" + record.port + " (" + dataDir + ")");
    const ws = await HostSocket.connect(record.port, record.token);
    cleanup.push(() => ws.close());

    // Connections on this network on, so the pairing QR names this Mac's LAN address for the phone to dial.
    cli("settings", "set", "lanConnections", "true");
    const cards = new Map<string, ThreadCard>();
    ws.listen((f) => {
      if (f.type === "card_changed") {
        const c = f.card as ThreadCard;
        cards.set(c.id, c);
      }
    });
    await ws.subscribe({ type: "subscribe_cards" }, "cards_caught_up", o.timeoutMs);
    const providers = await waitUntil("Replay (dev) to be probed", o.timeoutMs, async () => {
      const { first, subId } = await ws.subscribe({ type: "subscribe_providers" }, "providers");
      ws.send({ type: "unsubscribe", subId });
      const list = first.providers as Array<{ instanceId: string; probe?: { models?: Array<{ slug: string }> } }>;
      return list.find((p) => p.instanceId === REPLAY_INSTANCE)?.probe?.models?.length ? list : undefined;
    }, 1000);
    // Every other provider off (no real CLI spends anything), except the one a live turn asks for.
    for (const p of providers) {
      if (p.instanceId !== REPLAY_INSTANCE && !(fixtureCodex && p.instanceId === "codex") && !(o.liveTurn && p.instanceId === o.liveModel.instanceId)) cli("provider", "disable", p.instanceId);
    }
    const replay = { instanceId: REPLAY_INSTANCE, model: REPLAY_MODEL_ID };
    let currentOwner: ReturnType<typeof seedOwner>;
    // host_status.penImpl of the latest frame (local UI field: this harness is a local client of its scratch host).
    let hostPenImpl: unknown;
    ws.listen((frame) => {
      if (frame.type === "host_status") {
        currentOwner = seedOwner(frame);
        hostPenImpl = frame["penImpl"];
      }
    });
    await ws.subscribe({ type: "subscribe_host_status" }, "host_status", o.timeoutMs);
    const expectedPoolOwner = await waitUntil("the scratch Hub lease", o.timeoutMs, () => currentOwner);
    cli("bot", "update", "goat", "--provider", REPLAY_INSTANCE, "--model", REPLAY_MODEL_ID);

    // Seed through the host's own commands, so the phone reads ordinary host state.
    const threads: Array<{ key: string; title: string; threadId: string; link?: string }> = [];
    let botThreadId: string | undefined;
    let limitProof: unknown;
    let boardProof: unknown;
    if (o.seed) {
      const repo = path.join(o.runDir, SEED_PROJECT_TITLE);
      makeRepo(repo);
      const project = await ws.command({ type: "create_project", title: SEED_PROJECT_TITLE, workspaceRoot: repo });
      const projectId = (project.projectCreated as { id: string }).id;
      for (const t of SEED_THREADS) {
        const started = await ws.command({ type: "start_thread", kind: "user", title: t.title, modelSelection: replay, text: t.prompt, projectId });
        threads.push({ key: t.key, title: t.title, threadId: String(started.threadId) });
      }
      botThreadId = await waitUntil("the GOAT bot thread", o.timeoutMs, () => [...cards.values()].find((c) => c.kind === "bot")?.id);
      await ws.command({ type: "send_input", threadId: botThreadId, text: SEED_BOT_PROMPT, mode: "followup", expectedPoolOwner });
      const ids = [...threads.map((t) => t.threadId), botThreadId];
      await waitUntil("seeded turns to finish", o.timeoutMs, () => {
        const states = ids.map((id) => cards.get(id));
        const stuck = states.find((c) => c?.status === "needs_you");
        if (stuck) throw new Error("seeded thread " + stuck.title + " stopped: " + (stuck.needsYou?.summary ?? "needs you"));
        const failed = states.find((c) => c?.status === "failed");
        if (failed) throw new Error("seeded thread " + failed.title + " failed");
        return states.every((c) => c?.status === "idle") ? true : undefined;
      }, 500);
      if (o.target?.kind === "thread" && o.target.key === "board") boardProof = await seedBoard(ws, threads);
      log("seeded " + threads.length + " threads and a GOAT Bot conversation on Replay (dev)");
      if (fixtureCodex) {
        await waitUntil("the fake Codex provider to be probed", o.timeoutMs, async () => {
          const { first, subId } = await ws.subscribe({ type: "subscribe_providers" }, "providers");
          ws.send({ type: "unsubscribe", subId });
          const list = first.providers as Array<{ instanceId: string; probe?: { models?: Array<{ slug: string }> } }>;
          return list.find((p) => p.instanceId === "codex")?.probe?.models?.length ? true : undefined;
        }, 1000);
      }
      if (seedPersistence) {
        const title = "Review release notes";
        const started = await ws.command({
          type: "start_thread", kind: "user", title, projectId,
          modelSelection: { instanceId: "codex", model: "gpt-6-luna", options: [{ id: "persistenceMode", value: true }] },
          text: "Check the release notes for missing steps.",
        });
        const threadId = String(started.threadId);
        threads.push({ key: "persistence", title, threadId });
        const firstRun = await waitUntil("the persistent turn to start", o.timeoutMs, () => {
          const card = cards.get(threadId);
          if (card?.status === "failed" || card?.status === "needs_you") throw new Error("Persistence fixture did not start");
          return card?.status === "running" && card.activeRunId &&
            card.engine.modelSelection.options?.some((option) => option.id === "persistenceMode" && option.value === true)
            ? card.activeRunId : undefined;
        });
        log("verified running persistence thread");
        if (o.platform === "none") await verifyPersistence(ws, threadId, firstRun, cards, o.timeoutMs);
      }
      if (seedLimit) {
        const title = "Usage limit recovery";
        const started = await ws.command({ type: "start_thread", kind: "user", title, modelSelection: { instanceId: "codex", model: "gpt-6-luna" }, text: "Check the pairing retry.", projectId });
        const threadId = String(started.threadId);
        threads.push({ key: "limit", title, threadId });
        const lines: Array<Record<string, unknown>> = [];
        const subId = ws.nextId("usage-limit-thread");
        const stopListening = ws.listen((frame) => {
          if (frame.type === "thread_event" && frame.subId === subId) lines.push(frame.line as Record<string, unknown>);
        });
        ws.send({ type: "subscribe_thread", subId, threadId });
        try {
          limitProof = await waitUntil("the usage-limit request and failed run", o.timeoutMs, () => {
            const finished = [...lines].reverse().find((l) => l.type === "run.finished");
            if (!finished || finished.outcome !== "failed") return undefined;
            const request = [...lines].reverse().find((l) => l.type === "request.opened" && l.kind === "usage_limit" && l.requestId === "usage_limit:1:" + finished.runId);
            if (!request || !String(request.summary).includes("429 Too Many Requests")) return undefined;
            if (lines.some((l) => l.type === "request.resolved" && l.requestId === request.requestId)) throw new Error("usage-limit request was already resolved");
            return { runId: finished.runId, outcome: finished.outcome, requestId: request.requestId, kind: request.kind, summary: request.summary };
          });
        } finally {
          stopListening();
          ws.send({ type: "unsubscribe", subId });
        }
      }
    }

    // A real pairing invite (Pen registers a few seconds after the host starts).
    const invite = await waitUntil("a phone invite", o.timeoutMs, async () => {
      try {
        return (await ws.command({ type: "create_phone_invite" })).phoneInvite as { inviteId: string; qr: string; expiresAt: string };
      } catch (e) {
        if (/not_available|unavailable|not running/i.test(String((e as Error).message))) return undefined;
        throw e;
      }
    }, 1000);
    const pairQr = decodePairLink(invite.qr);
    // C-1: the Pen node that minted the invite is the implementation this run asked for (the node says so itself, and
    // the host reports it running), before any phone pairs to it.
    let penProblem = "no status yet";
    const penStatus = await waitUntil("the scratch Pen node to be " + o.pen, o.timeoutMs, async () => {
      const status = await controlStatus(path.join(dataDir, "pen", "control.sock")).catch((e: Error) => {
        penProblem = e.message;
        return undefined;
      });
      if (status === undefined) return undefined;
      penProblem = penImplProblem(o.pen, status, hostPenImpl) ?? "";
      return penProblem === "" ? status : undefined;
    }, 500).catch((e: Error) => {
      throw new Error(e.message + ": " + penProblem);
    });
    log("pen " + o.pen + " (status impl " + String(penStatus["impl"] ?? "go") + ", version " + String(penStatus["version"] ?? "?") + ")");
    const environmentId = await waitUntil("<dataDir>/environment-id", o.timeoutMs, () => readEnvironmentId(dataDir));
    log("pair link minted (QR v" + pairQr.version + ", direct " + (pairQr.direct.join(", ") || "none") + ", relays " + pairQr.relays.length + ")");

    const summary: Record<string, unknown> = {
      hostUrl: "http://127.0.0.1:" + record.port,
      port: record.port,
      dataDir,
      pairUrl: invite.qr,
      pid: host.pid,
      environmentId,
      pairQr,
      threads: threads.map((t) => ({ ...t, link: deepLink(SCHEME, { kind: "thread", environmentId, threadId: t.threadId }) })),
      links: { bot: deepLink(SCHEME, { kind: "bot" }), settings: deepLink(SCHEME, { kind: "settings" }) },
      device: { platform: o.platform },
      pen: { impl: o.pen, version: penStatus["version"] ?? null },
      ...(limitProof === undefined ? {} : { usageLimit: limitProof }),
      ...(boardProof === undefined ? {} : { boardProof }),
    };

    if (o.platform === "none") {
      process.stdout.write(JSON.stringify(summary) + "\n");
      return teardown(0);
    }

    // The device: open the pair link there.
    let open: (url: string) => void;
    if (o.platform === "ios") {
      const udid = o.udid ?? simulatorUdid(o.device);
      const c = iosCommands(udid, invite.qr);
      const booted = run(["xcrun", "simctl", "list", "devices", "booted"]).includes(udid);
      if (!booted) {
        run(c.boot, { allowFail: true });
        if (!o.keepDevice) cleanup.push(() => void run(c.shutdown, { allowFail: true }));
      }
      run(c.waitBooted);
      open = (url) => void run(iosCommands(udid, url).open);
      summary.device = { platform: "ios", udid, name: o.device };
    } else {
      const serial = o.serial ?? androidSerial();
      const c = androidCommands(serial, invite.qr, record.port);
      c.reverse.forEach((line, i) => {
        run(line);
        const undo = c.unreverse[i] as string[];
        cleanup.push(() => void run(undo, { allowFail: true }));
      });
      open = (url) => void run(androidCommands(serial, url, record.port).open);
      summary.device = { platform: "android", serial };
    }

    const phones = await ws.subscribe({ type: "subscribe_phones" }, "phones");
    const before = (phones.first.phones as unknown[]).length;
    const pairing = ws.waitFor((f) => f.type === "phone_pairing" && f.subId === phones.subId, o.timeoutMs, "the phone to ask to pair");
    open(invite.qr);
    log("pair link opened on the " + o.platform + " device; waiting for the phone");
    const asked = await pairing;
    summary.pairing = { code: asked.code, name: asked.name, platform: asked.platform, accepted: o.accept };
    log("phone \"" + String(asked.name) + "\" asks to pair, code " + String(asked.code));
    if (o.accept) {
      const paired = ws.waitFor((f) => f.type === "phones" && f.subId === phones.subId && (f.phones as unknown[]).length > before, o.timeoutMs, "the phone list to include the phone");
      // The host refuses with a passing not_available until its machine identity is known; the pairing stays open.
      await waitUntil("the host to take the pairing answer", o.timeoutMs, async () => {
        try {
          await ws.command({ type: "answer_phone_pairing", pairingId: asked.pairingId, accept: true });
          return true;
        } catch (e) {
          if (/not_available/i.test(String((e as Error).message))) return undefined;
          throw e;
        }
      }, 1000);
      await paired;
      log("paired");
    }

    // Live turn, then the screen under test.
    if (o.liveTurn) {
      const live = await ws.command({
        type: "start_thread",
        kind: "user",
        title: "Live turn",
        modelSelection: o.liveModel,
        text: o.liveModel.instanceId === REPLAY_INSTANCE ? LIVE_TURN_PROMPT : "In two short sentences, explain what pairing a phone to a GOAT machine proves.",
      });
      threads.push({ key: "live", title: "Live turn", threadId: String(live.threadId) });
      (summary.threads as unknown[]).push({ key: "live", title: "Live turn", threadId: String(live.threadId), link: deepLink(SCHEME, { kind: "thread", environmentId, threadId: String(live.threadId) }) });
      log("live turn started on " + o.liveModel.instanceId + ":" + o.liveModel.model);
    }
    const target = o.target ?? (o.liveTurn ? { kind: "thread" as const, key: "live" } : undefined);
    if (target) {
      let link: string;
      if (target.kind === "thread") {
        const t = threads.find((x) => x.key === target.key) ?? (target.key === "first" ? threads[0] : undefined);
        if (!t) throw new Error("--open-thread " + target.key + ": no such thread (seeded: " + threads.map((x) => x.key).join(", ") + ")");
        link = deepLink(SCHEME, { kind: "thread", environmentId, threadId: t.threadId });
      } else {
        link = deepLink(SCHEME, target);
      }
      await sleep(1500); // let the phone's first session settle before navigating
      open(link);
      summary.opened = link;
      log("opened " + link);
    }

    process.stdout.write(JSON.stringify(summary) + "\n");
    if (!o.hold) return teardown(0);
    log("holding the paired host; Ctrl-C (SIGINT) or SIGTERM tears down");
    await new Promise(() => {});
  } catch (e) {
    if (tornDown) return; // a signal closed the socket under a pending step
    log("failed: " + redactPairLinks((e as Error).message));
    await teardown(1);
  }
}

function simulatorUdid(name: string): string {
  const list = JSON.parse(run(["xcrun", "simctl", "list", "devices", "available", "--json"])) as { devices: Record<string, Array<{ name: string; udid: string }>> };
  const hit = Object.entries(list.devices)
    .filter(([runtime]) => runtime.includes("iOS"))
    .flatMap(([, d]) => d)
    .find((d) => d.name === name);
  if (!hit) throw new Error("no available iOS Simulator named \"" + name + "\"; create the shared one once: xcrun simctl create \"" + name + "\" <device type> <iOS runtime>");
  return hit.udid;
}

function androidSerial(): string {
  const devices = run(["adb", "devices"])
    .split("\n")
    .slice(1)
    .map((l) => l.trim().split(/\s+/))
    .filter((p) => p[1] === "device")
    .map((p) => p[0] as string);
  if (devices.length !== 1) {
    throw new Error("adb lists " + devices.length + " devices; start the shared emulator (emulator -avd goat-dev -no-snapshot-save) or pass --serial");
  }
  return devices[0] as string;
}

if (isMain(import.meta.url, process.argv[1])) void main(process.argv.slice(2));
