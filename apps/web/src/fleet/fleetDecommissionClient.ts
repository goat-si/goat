// Live host HTTP client for the staged machine decommission (#4437): `GET /api/fleet/decommissions` and
// `POST /api/fleet/decommission` (preview, run with the typed confirmation, abort). The UI token is the person.
import type {
  MachineDecommissionOptions,
  MachineDecommissionRecord,
  MachineDecommissionState,
} from "@goat2/contracts-rs";
import type { FleetHostHttpConfig } from "./fleetControlClient.ts";

type FetchLike = typeof fetch;

/** One call to the decommission control: a preview (dry run), a run with the person's typed confirmation, or an abort. */
export type DecommissionAction =
  | { readonly kind: "preview" }
  | { readonly kind: "run"; readonly confirm: string }
  | { readonly kind: "abort" };

/** The safe defaults: nothing is wiped unless picked; uninstall, leave and forget on; no power-off. */
export function defaultDecommissionOptions(): MachineDecommissionOptions {
  return {
    mode: "wait_for_active_runs",
    waitTimeoutSecs: 3600,
    wipe: { goatData: false, worktrees: false, providerAuth: false, caches: false },
    uninstall: true,
    leaveMesh: true,
    forgetAcrossFleet: true,
    powerOff: "none",
  };
}

/** The data folder holds the machine's Pen node files: wiping it needs uninstall and leaving the mesh (as the host checks). */
export function normalizeDecommissionOptions(options: MachineDecommissionOptions): MachineDecommissionOptions {
  if (!options.wipe.goatData) return options;
  return { ...options, uninstall: true, leaveMesh: true };
}

/** Whether a record is still moving (the Fleet view polls while one is). */
export function isDecommissionActive(state: MachineDecommissionState | undefined): boolean {
  return state === "running" || state === "waiting";
}

function headers(token: string, json = false): Record<string, string> {
  const h: Record<string, string> = {};
  if (token.length > 0) h.Authorization = `Bearer ${token}`;
  if (json) h["Content-Type"] = "application/json";
  return h;
}

function errorOf(body: unknown, status: number): string {
  if (body !== null && typeof body === "object") {
    const err = (body as Record<string, unknown>).error;
    if (err !== null && typeof err === "object") {
      const e = err as Record<string, unknown>;
      if (typeof e.message === "string" && e.message.trim().length > 0) return e.message.trim();
      if (typeof e.reason === "string") return e.reason;
    }
  }
  return `HTTP ${status}`;
}

function isRecord(value: unknown): value is MachineDecommissionRecord {
  if (value === null || typeof value !== "object") return false;
  const r = value as Record<string, unknown>;
  return typeof r.nodeId === "string" && typeof r.state === "string" && Array.isArray(r.stages);
}

/** Every decommission the host keeps, by device id; null when the host is not reachable. */
export async function fetchDecommissions(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<Readonly<Record<string, MachineDecommissionRecord>> | null> {
  if (typeof fetchImpl !== "function") return null;
  try {
    const res = await fetchImpl(`${config.baseUrl}/api/fleet/decommissions`, { method: "GET", headers: headers(config.token) });
    if (!res.ok) return null;
    const body = (await res.json()) as { value?: { decommissions?: unknown } };
    const list: unknown[] = Array.isArray(body.value?.decommissions) ? body.value.decommissions : [];
    const out: Record<string, MachineDecommissionRecord> = {};
    for (const item of list) {
      if (isRecord(item)) out[item.nodeId] = item;
    }
    return out;
  } catch {
    return null;
  }
}

/** Previews, runs or aborts `nodeId`'s decommission; resolves with the record, rejects with the host's reason. */
export async function requestDecommission(
  config: FleetHostHttpConfig,
  nodeId: string,
  options: MachineDecommissionOptions,
  action: DecommissionAction,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<MachineDecommissionRecord> {
  if (typeof fetchImpl !== "function") throw new Error("Host HTTP transport unavailable");
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/decommission`, {
    method: "POST",
    headers: headers(config.token, true),
    body: JSON.stringify({
      nodeId,
      options: normalizeDecommissionOptions(options),
      dryRun: action.kind === "preview",
      abort: action.kind === "abort",
      ...(action.kind === "run" ? { confirm: action.confirm } : {}),
    }),
  });
  let body: unknown = null;
  try {
    body = await res.json();
  } catch {
    body = null;
  }
  const record = (body as { value?: { record?: unknown } } | null)?.value?.record;
  if (!res.ok || !isRecord(record)) throw new Error(errorOf(body, res.status));
  return record;
}

/** What a machine's row says about its decommission, or null when there is nothing to say. */
export type DecommissionPill =
  | { readonly key: "fleet.decommission.pill.waiting"; readonly count: number }
  | { readonly key: "fleet.decommission.pill.running" | "fleet.decommission.pill.done" | "fleet.decommission.pill.aborted" }
  | { readonly key: "fleet.decommission.pill.failed"; readonly reason: string };

export function decommissionPill(record: MachineDecommissionRecord | undefined): DecommissionPill | null {
  if (record === undefined || record.dryRun) return null;
  switch (record.state) {
    case "waiting":
      return { key: "fleet.decommission.pill.waiting", count: record.activeRuns ?? 0 };
    case "running":
      return { key: "fleet.decommission.pill.running" };
    case "done":
      return { key: "fleet.decommission.pill.done" };
    case "aborted":
      return { key: "fleet.decommission.pill.aborted" };
    case "failed": {
      const failed = record.stages.find((s) => s.status === "failed");
      return { key: "fleet.decommission.pill.failed", reason: failed?.reason ?? failed?.stage ?? "" };
    }
    default:
      return null;
  }
}
