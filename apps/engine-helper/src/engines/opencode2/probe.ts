import { execFile } from "node:child_process";
import { promisify } from "node:util";
import type { ServerProviderModel } from "@goat2/contracts-rs";
import type { EngineHost } from "../../engine.ts";
import type { ProbeParams, ProbeResult } from "../../protocol.ts";
import { capabilitiesForOpenCode2 } from "./capabilities.ts";
import { modelVariantCapabilities } from "./modelRef.ts";
import { externalServerUrl } from "../opencode/runtime.ts";
import { mergePlatformEnv, resolveOpenCodeLaunch } from "../opencode/windowsBinary.ts";
import { startOpenCode2Runtime, type OpenCode2Runtime } from "./runtime.ts";
import { classifyOpenCodeCliVersion, selectOpenCodeRuntime, type ProbedOpenCode } from "./select.ts";
import {
  OPENCODE_USAGE_TIMEOUT_MS,
  readOpenCodeGoUsageLimits,
  type OpenCodeUsageOutcome,
  type ReadOpenCodeGoUsageOptions,
} from "../opencode/usageLimits.ts";
import { OPENCODE2_USAGE_TIMEOUT_MS, readOpenCode2ServerUsageLimits } from "./usageLimits.ts";
import { COMPACT_SLASH_COMMAND, probeCatalogFields, type ProbeCatalog } from "../../catalog.ts";
import { entries, openCode2Commands, openCode2Skills } from "../opencode/catalog.ts";

const exec = promisify(execFile);
type ProbeRuntime = Pick<OpenCode2Runtime, "client" | "version" | "close" | "fetchServer"> & Partial<Pick<OpenCode2Runtime, "events">>;
export interface OpenCode2ProbeDependencies {
  select?: (params: ProbeParams) => Promise<ProbedOpenCode>;
  startRuntime?: (options: {
    cwd: string;
    launch: ProbeParams["launch"];
    serverUrl?: string | null;
    serverPassword?: string | null;
  }) => Promise<ProbeRuntime>;
  readGoUsage?: (options: ReadOpenCodeGoUsageOptions) => Promise<OpenCodeUsageOutcome>;
  now?: () => number;
  sleep?: (milliseconds: number, signal: AbortSignal) => Promise<void>;
  startedAt?: number;
}
const sleep = (milliseconds: number, signal: AbortSignal) => new Promise<void>((resolve, reject) => {
  const timer = setTimeout(() => { signal.removeEventListener("abort", cancel); resolve(); }, milliseconds);
  const cancel = () => { clearTimeout(timer); signal.removeEventListener("abort", cancel); reject(new Error("cancelled")); };
  signal.addEventListener("abort", cancel, { once: true }); if (signal.aborted) cancel();
});

async function selectBinary(params: ProbeParams): Promise<ProbedOpenCode> {
  const probeEnv = mergePlatformEnv(process.env, params.launch?.env);
  const resolved = resolveOpenCodeLaunch(params.launch?.binary || "opencode", [...(params.launch?.args ?? []), "--version"], probeEnv);
  const result = await exec(resolved.command, [...resolved.args], {
    cwd: params.cwd ?? undefined,
    env: probeEnv,
    timeout: 10_000,
    maxBuffer: 64 * 1024,
    windowsHide: true,
    windowsVerbatimArguments: Boolean(resolved.windowsVerbatimArguments),
  });
  const selected = classifyOpenCodeCliVersion(result.stdout) ?? classifyOpenCodeCliVersion(result.stderr);
  if (!selected) throw new Error("Invalid version");
  return selected;
}

// Bound native reads even if a transport fails to honor cancellation.
async function bounded<T>(ms: number, parent: AbortSignal, read: (signal: AbortSignal) => Promise<T>): Promise<T> {
  const controller = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let cancel: (() => void) | undefined;
  const deadline = new Promise<never>((_, reject) => {
    cancel = () => { controller.abort(); reject(new Error("Inventory read cancelled")); };
    parent.addEventListener("abort", cancel, { once: true });
    if (parent.aborted) cancel();
    timer = setTimeout(() => { controller.abort(); reject(new Error("Inventory read timed out")); }, ms);
  });
  try { return await Promise.race([read(controller.signal), deadline]); }
  finally { clearTimeout(timer); if (cancel) parent.removeEventListener("abort", cancel); controller.abort(); }
}

type CatalogModel = { providerID: string; id: string; name: string; variants: string[]; family?: string; released: number; deprecated: boolean; price?: string };
const object = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const nonempty = (value: unknown): value is string => typeof value === "string" && value.trim().length > 0;

function readModels(value: unknown): CatalogModel[] {
  if (!object(value) || !Array.isArray(value.data)) throw new Error("Invalid model catalog");
  return value.data.map((model: unknown) => {
    if (!object(model) || !nonempty(model.providerID) || !nonempty(model.id) || !nonempty(model.name) ||
      !Array.isArray(model.variants) || !model.variants.every((variant: unknown) => object(variant) && nonempty(variant.id)) ||
      !object(model.time) || typeof model.time.released !== "number" || !Number.isFinite(model.time.released) ||
      !Array.isArray(model.cost) || !model.cost.every((cost: unknown) => object(cost) && typeof cost.input === "number" && Number.isFinite(cost.input) && typeof cost.output === "number" && Number.isFinite(cost.output)) ||
      !["active", "alpha", "beta", "deprecated"].includes(String(model.status)) || (model.family !== undefined && typeof model.family !== "string")) throw new Error("Invalid model catalog");
    const baseCost = model.cost.find((cost: Record<string, unknown>) => cost.tier === undefined);
    return {
      providerID: model.providerID, id: model.id, name: model.name,
      variants: model.variants.map((variant: { id: string }) => variant.id),
      ...(model.family === undefined ? {} : { family: model.family }), released: model.time.released,
      deprecated: model.status === "deprecated", ...(baseCost ? { price: `${baseCost.input}/${baseCost.output}` } : {}),
    };
  });
}

function providerNames(value: unknown): Map<string, string> {
  if (!object(value) || !Array.isArray(value.data) || !value.data.every((provider: unknown) => object(provider) && nonempty(provider.id) && typeof provider.name === "string")) throw new Error("Invalid provider catalog");
  return new Map(value.data.map((provider: { id: string; name: string }) => [provider.id, provider.name]));
}

// status.ts:385-503: compare two non-empty catalog reads before reporting inventory.
function fingerprint(models: CatalogModel[], names: Map<string, string>): string | undefined {
  if (!models.length) return undefined;
  return models.map((model) => JSON.stringify([model.providerID, model.id, model.name, names.get(model.providerID), [...model.variants].toSorted()])).toSorted().join("\n");
}
function activating(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  const value = error as { name?: unknown; _tag?: unknown; service?: unknown };
  return (value.name === "ServiceUnavailableError" || value._tag === "ServiceUnavailableError") && value.service === "plugin";
}

interface CatalogTiming {
  readonly now: () => number;
  readonly wait: (milliseconds: number, signal: AbortSignal) => Promise<void>;
  readonly deadline: number;
  readonly signal: AbortSignal;
}

// v1 status.ts:544-569: a location's scan has ended once command.updated and skill.updated name it.
function followScans(events: AsyncIterable<unknown> | undefined, signal: AbortSignal) {
  const seen = new Map<string, Set<string>>();
  const done = new Set<string>();
  const waiters = new Set<() => void>();
  if (events) void (async () => {
    for await (const event of events) {
      if (signal.aborted) return;
      if (!object(event) || (event.type !== "command.updated" && event.type !== "skill.updated")) continue;
      const directory = object(event.location) && typeof event.location.directory === "string" ? event.location.directory : undefined;
      if (directory === undefined) continue;
      const types = seen.get(directory) ?? new Set<string>();
      seen.set(directory, types.add(event.type));
      if (types.size < 2) continue;
      seen.delete(directory);
      done.add(directory);
      for (const wake of [...waiters]) wake();
    }
  })().catch(() => {});
  return {
    seen: (directory: string) => done.has(directory),
    scanned: (directory: string) => new Promise<void>((resolve) => {
      const check = () => { if (done.has(directory)) { waiters.delete(check); resolve(); } };
      waiters.add(check);
      check();
    }),
  };
}

/**
 * Skills and slash commands next to the models. Machine probe (v1 status.ts:592-606,684-704,728-746):
 * skills without a location, read 250 ms apart until a finished scan lists the built-ins (5 s at most;
 * a failure or timeout lists none), and /compact. A folder (driver.ts:910-936, status.ts:571-590,
 * openCode2Workspace.ts:88-130): its skills and commands, read again once its scan ends (10 s at most);
 * any failure fails that folder's lists.
 */
async function readOpenCode2Catalog(runtime: ProbeRuntime, cwd: string | null, timing: CatalogTiming, scans: ReturnType<typeof followScans>): Promise<ProbeCatalog> {
  const { client } = runtime;
  const left = (cap: number) => Math.max(0, Math.min(cap, timing.deadline - timing.now()));
  const data = (value: unknown) => (object(value) ? entries(value.data) : []);
  if (cwd === null) {
    const until = timing.now() + left(5_000);
    try {
      for (;;) {
        const skills = data(await bounded(until - timing.now(), timing.signal, (signal) => client.skill.list(undefined, { signal })));
        if (skills.length > 0) return { skills: openCode2Skills(skills), slashCommands: [COMPACT_SLASH_COMMAND] };
        if (timing.now() + 250 >= until) break;
        await timing.wait(250, timing.signal);
      }
    } catch { /* status.ts:697-699: logged in v1; the machine lists no skills */ }
    return { skills: [], slashCommands: [COMPACT_SLASH_COMMAND] };
  }
  const until = timing.now() + left(20_000);
  const input = { location: { directory: cwd } };
  const read = async () => {
    const [skills, commands] = await Promise.all([
      bounded(until - timing.now(), timing.signal, (signal) => client.skill.list(input, { signal })),
      bounded(until - timing.now(), timing.signal, (signal) => client.command.list(input, { signal })),
    ]);
    if (!object(skills) || !Array.isArray(skills.data) || !object(commands) || !Array.isArray(commands.data)) throw new Error("Invalid skill or command list");
    // OpenCode names a location by its resolved path (openCode2Workspace.ts:88).
    const directory = object(skills.location) && typeof skills.location.directory === "string" ? skills.location.directory : cwd;
    return { skills: skills.data as unknown[], commands: commands.data as unknown[], directory };
  };
  try {
    const first = await read();
    // status.ts:576-584: a scan already seen ending needs no second read.
    if (scans.seen(first.directory)) return { skills: openCode2Skills(first.skills), slashCommands: openCode2Commands(first.commands) };
    const waiting = new AbortController();
    try {
      await Promise.race([scans.scanned(first.directory), timing.wait(Math.min(10_000, Math.max(0, until - timing.now())), waiting.signal)]);
    } finally { waiting.abort(); }
    const second = await read();
    return { skills: openCode2Skills(second.skills), slashCommands: openCode2Commands(second.commands) };
  } catch {
    return { catalogError: `Failed to list OpenCode commands and skills for '${cwd}'` };
  }
}

// status.ts:145-210, 366-380, 647-675 at 916b5ccc1b.
function projectModels(catalog: CatalogModel[], names: Map<string, string>): ServerProviderModel[] {
  const releaseLine = (id: string) => id.toLowerCase().split(/[-_]/).map((token) => /^\d+(\.\d+)?[bm]$/.test(token) ? token : token.replace(/[\d.]+/g, "")).join("");
  return catalog.map((entry) => {
    const label = names.get(entry.providerID)?.trim() || entry.providerID;
    const superseded = !!entry.family && catalog.some((other) => other.providerID === entry.providerID && other.family === entry.family && !other.deprecated && other.released > entry.released && (releaseLine(other.id) === releaseLine(entry.id) || (entry.price !== undefined && other.price === entry.price)));
    return {
      slug: `${entry.providerID}/${entry.id}`, name: entry.name,
      ...(label.toLowerCase() === "opencode" ? {} : { subProvider: label }),
      isCustom: false, ...(entry.deprecated || superseded ? { isLegacy: true } : {}),
      capabilities: modelVariantCapabilities(entry.providerID, entry.variants),
    };
  }).toSorted((a, b) => a.name.localeCompare(b.name));
}

/** Standalone v2 probe. Selection precedes startup; the running server version is authoritative. */
export async function probeOpenCode2(params: ProbeParams, host: Pick<EngineHost, "now">, dependencies: OpenCode2ProbeDependencies = {}): Promise<ProbeResult> {
  const extUrl = externalServerUrl(params);
  let installed = Boolean(extUrl);
  let version: string | null = null;
  const now = dependencies.now ?? Date.now; const budgetDeadline = (dependencies.startedAt ?? now()) + 25_000;
  const pending = (): ProbeResult => {
    // Every caller runs after version is set. A null version used to crash in capabilitiesForOpenCode2 on trim.
    if (version === null) throw new TypeError("Cannot read properties of null (reading 'trim')");
    return { installed, version, status: "warning", auth: { status: "unknown" }, models: [], checkedAt: host.now(), capabilities: capabilitiesForOpenCode2(version), message: "OpenCode is still starting its plugins; models will appear on the next check." };
  };
  try {
    let selected: ProbedOpenCode;
    try {
      selected = await (dependencies.select ?? (extUrl
        ? (p) => selectOpenCodeRuntime({
            serverUrl: extUrl,
            ...(p.serverPassword ? { serverPassword: p.serverPassword } : {}),
          })
        : selectBinary))(params);
    } catch (error) {
      installed = extUrl ? true : (error as NodeJS.ErrnoException)?.code !== "ENOENT";
      throw error;
    }
    installed = true;
    version = selected.version;
    if (selected.generation !== "v2") throw new Error("Not OpenCode 2");
    const cwd = params.cwd ?? process.cwd();
    const remaining = budgetDeadline - now(); if (remaining <= 0) return pending();
    const startup = new AbortController();
    let runtime: ProbeRuntime;
    try {
      runtime = await bounded(remaining, startup.signal, (signal) => {
        const pendingStart = dependencies.startRuntime
          ? dependencies.startRuntime({
              cwd,
              launch: params.launch,
              ...(params.serverUrl !== undefined ? { serverUrl: params.serverUrl } : {}),
              ...(params.serverPassword !== undefined ? { serverPassword: params.serverPassword } : {}),
            })
          : startOpenCode2Runtime({
              cwd,
              launch: params.launch,
              ...(params.serverUrl !== undefined ? { serverUrl: params.serverUrl } : {}),
              ...(params.serverPassword !== undefined ? { serverPassword: params.serverPassword } : {}),
              signal,
              startupTimeoutMs: Math.min(15_000, remaining),
            });
        void pendingStart.then((late) => { if (signal.aborted) void late.close().catch(() => {}); }, () => {});
        return pendingStart;
      });
    } catch (error) { if (error instanceof Error && error.message === "Inventory read timed out") return pending(); throw error; }
    const lists = new AbortController();
    try {
      const actual = classifyOpenCodeCliVersion(runtime.version);
      if (!actual || actual.generation !== "v2" || actual.version !== runtime.version) throw new Error("Invalid running version");
      version = runtime.version;
      const input = { location: { directory: cwd } };
      const wait = dependencies.sleep ?? sleep;
      // Listens before the model reads boot the location, so their scan is not missed (status.ts:574).
      const scans = followScans(runtime.events, lists.signal);
      const read = async (deadline = 20_000) => {
        const reads = new AbortController();
        try {
          const [models, names] = await Promise.all([
            bounded(Math.min(20_000, deadline), reads.signal, (signal) => runtime.client.model.list(input, { signal })).then(readModels),
            bounded(Math.min(3_000, deadline), reads.signal, (signal) => runtime.client.provider.list(input, { signal })).then(providerNames).catch(() => new Map<string, string>()),
          ]);
          return { models, names };
        } finally { reads.abort(); }
      };
      // GOAT 2's host and helper cap probes at 30s. Return a useful warning before that cap.
      const controller = new AbortController();
      let first: Awaited<ReturnType<typeof read>>;
      for (;;) {
        const remaining = budgetDeadline - now(); if (remaining <= 0) return pending();
        try { first = await read(remaining); break; }
        catch (error) {
          if (now() >= budgetDeadline || (error instanceof Error && error.message === "Inventory read timed out")) return pending();
          if (!activating(error)) throw error;
          await wait(Math.min(1_000, budgetDeadline - now()), controller.signal);
        }
      }
      let settled: Awaited<ReturnType<typeof read>> | undefined;
      let previous = fingerprint(first.models, first.names); const deadline = Math.min(now() + 5_000, budgetDeadline);
      while (now() < deadline) {
        await wait(Math.min(250, deadline - now()), controller.signal);
        const remaining = deadline - now(); if (remaining <= 0) break;
        let current: Awaited<ReturnType<typeof read>>;
        try { current = await read(remaining); } catch { break; }
        const next = fingerprint(current.models, current.names);
        if (next !== undefined && next === previous) { settled = current; break; }
        previous = next;
      }
      controller.abort();
      if (!settled) return pending();
      const { models, names } = settled;
      const inventory = projectModels(models, names);
      const ready = inventory.length > 0;
      const catalog = await readOpenCode2Catalog(runtime, params.cwd, { now, wait, deadline: budgetDeadline, signal: lists.signal }, scans);
      const checkedAt = host.now();
      const providerInstanceId = params.instanceId ?? "opencode";
      let usageOutcome: OpenCodeUsageOutcome | undefined;
      const usageRemaining = Math.max(0, budgetDeadline - now());
      if (runtime.fetchServer && usageRemaining > 0) {
        const serverUsage = await readOpenCode2ServerUsageLimits({
          fetchServer: runtime.fetchServer,
          directory: cwd,
          providerInstanceId,
          checkedAt,
          timeoutMs: Math.min(OPENCODE2_USAGE_TIMEOUT_MS, usageRemaining),
        });
        if (serverUsage !== undefined) {
          usageOutcome = serverUsage;
        } else {
          // Only 404/405/text/html falls back to legacy Go credentials (skip in external-server mode).
          const fake2 = (
            params.launch?.env?.GOAT2_ENGINE_HELPER_SDK_OPENCODE2 ??
            process.env.GOAT2_ENGINE_HELPER_SDK_OPENCODE2
          )?.trim();
          const fallbackRemaining = Math.max(0, budgetDeadline - now());
          if (fallbackRemaining > 0 && (dependencies.readGoUsage || (!fake2 && !extUrl))) {
            usageOutcome = await (dependencies.readGoUsage ?? readOpenCodeGoUsageLimits)({
              providerInstanceId,
              checkedAt,
              environment: mergePlatformEnv(process.env, params.launch?.env),
              timeoutMs: Math.min(OPENCODE_USAGE_TIMEOUT_MS, fallbackRemaining),
            });
          }
        }
      } else if (dependencies.readGoUsage && usageRemaining > 0) {
        usageOutcome = await dependencies.readGoUsage({
          providerInstanceId,
          checkedAt,
          environment: mergePlatformEnv(process.env, params.launch?.env),
          timeoutMs: Math.min(OPENCODE_USAGE_TIMEOUT_MS, usageRemaining),
        });
      }
      return {
        installed,
        version,
        status: ready ? "ready" : "warning",
        auth: { status: ready ? "authenticated" : "unknown" },
        models: inventory,
        checkedAt,
        capabilities: capabilitiesForOpenCode2(version),
        ...probeCatalogFields(catalog),
        message: ready ? `OpenCode ${version} lists ${inventory.length} model${inventory.length === 1 ? "" : "s"}.` : "OpenCode 2 is running, but it did not list any models yet.",
        ...(usageOutcome === undefined
          ? {}
          : usageOutcome.kind === "snapshot"
            ? { usage: usageOutcome.usage }
            : { usageClear: true }),
      };
    } finally { lists.abort(); await bounded(3_000, startup.signal, () => runtime.close()); }
  } catch (error) {
    if (extUrl) {
      const detail = error instanceof Error ? error.message.toLowerCase() : "";
      const unauthorized = detail.includes("401") || detail.includes("unauthorized") || detail.includes("rejected the password");
      return {
        installed: true,
        version,
        status: "error",
        auth: { status: unauthorized ? "unauthenticated" : "unknown" },
        models: [],
        checkedAt: host.now(),
        message: unauthorized
          ? "OpenCode server rejected authentication. Check the server URL and password."
          : "Couldn't reach the configured OpenCode server. Check that the server is running and the URL is correct.",
      };
    }
    return { installed, version, cli: installed ? "present" : "missing", status: "error", auth: { status: "unknown" }, models: [], checkedAt: host.now(), message: "OpenCode could not be probed", ...(installed ? {} : { usageClear: true }) };
  }
}
