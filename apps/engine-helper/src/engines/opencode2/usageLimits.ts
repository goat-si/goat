// OpenCode 2 server usage limits reader (`/api/experimental/usage/limits`).
// Ported from GOAT v1 packages/provider-opencode/src/server/v2/usageLimits.ts:1-185 (@916b5ccc1b2).

import type { ProviderUsageWindow, UsageWindowKind } from "@goat2/contracts-rs";
import type { OpenCodeUsageOutcome } from "../opencode/usageLimits.ts";

export const OPENCODE2_USAGE_TIMEOUT_MS = 5_000;
const MAX_USAGE_BODY_BYTES = 1 * 1024 * 1024;
const MAX_DATE_MS = 8_640_000_000_000_000;

const WINDOW_KIND_ORDER: Record<string, number> = {
  session: 0,
  weekly: 1,
  monthly: 2,
  other: 3,
};

export type OpenCode2ServerFetcher = (
  pathAndQuery: string,
  options?: { signal?: AbortSignal },
) => Promise<Response>;

export interface ReadOpenCode2UsageOptions {
  readonly fetchServer: OpenCode2ServerFetcher;
  readonly directory: string | undefined;
  readonly providerInstanceId: string;
  readonly checkedAt: string;
  readonly timeoutMs?: number;
}

interface Meter {
  readonly percent: number;
  readonly limited: boolean;
  readonly resetsAt: number;
}

interface BudgetModel {
  readonly providerID: string;
  readonly modelID: string;
  readonly name: string;
  readonly spent?: number;
}

interface Budget {
  readonly id: string;
  readonly limit: number;
  readonly spent: number;
  readonly scope: "each" | "combined";
  readonly per: "set" | "model";
  readonly coverage: "all" | "models";
  readonly models: ReadonlyArray<BudgetModel>;
  readonly shared: boolean;
  readonly resetsAt: number;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isInstant(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && Math.abs(value) <= MAX_DATE_MS;
}

function clampPercent(value: number): number {
  return Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : 0;
}

function budgetPercent(spent: number, limit: number): number {
  return limit <= 0 ? 100 : clampPercent((spent / limit) * 100);
}

function resetTime(ms: number): string {
  return new Date(ms).toISOString();
}

function parseMeter(raw: unknown): Meter | undefined {
  if (!isRecord(raw)) return undefined;
  if (
    typeof raw.percent !== "number" ||
    !Number.isFinite(raw.percent) ||
    typeof raw.limited !== "boolean" ||
    !isInstant(raw.resetsAt)
  ) {
    return undefined;
  }
  return { percent: raw.percent, limited: raw.limited, resetsAt: raw.resetsAt };
}

function parseBudgetModel(raw: unknown): BudgetModel | undefined {
  if (!isRecord(raw)) return undefined;
  if (
    typeof raw.providerID !== "string" ||
    typeof raw.modelID !== "string" ||
    typeof raw.name !== "string"
  ) {
    return undefined;
  }
  if (raw.spent !== undefined && (typeof raw.spent !== "number" || !Number.isFinite(raw.spent))) {
    return undefined;
  }
  return {
    providerID: raw.providerID,
    modelID: raw.modelID,
    name: raw.name,
    ...(raw.spent === undefined ? {} : { spent: raw.spent }),
  };
}

function parseBudget(raw: unknown): Budget | undefined {
  if (!isRecord(raw)) return undefined;
  if (
    typeof raw.id !== "string" ||
    typeof raw.limit !== "number" ||
    !Number.isFinite(raw.limit) ||
    typeof raw.spent !== "number" ||
    !Number.isFinite(raw.spent) ||
    (raw.scope !== "each" && raw.scope !== "combined") ||
    (raw.per !== "set" && raw.per !== "model") ||
    (raw.coverage !== "all" && raw.coverage !== "models") ||
    !Array.isArray(raw.models) ||
    typeof raw.shared !== "boolean" ||
    !isInstant(raw.resetsAt)
  ) {
    return undefined;
  }
  const models: BudgetModel[] = [];
  for (const entry of raw.models) {
    const parsed = parseBudgetModel(entry);
    if (!parsed) return undefined;
    models.push(parsed);
  }
  return {
    id: raw.id,
    limit: raw.limit,
    spent: raw.spent,
    scope: raw.scope,
    per: raw.per,
    coverage: raw.coverage,
    models,
    shared: raw.shared,
    resetsAt: raw.resetsAt,
  };
}

function sortWindows(windows: ProviderUsageWindow[]): ProviderUsageWindow[] {
  return [...windows].sort(
    (left, right) =>
      (WINDOW_KIND_ORDER[left.kind] ?? 99) - (WINDOW_KIND_ORDER[right.kind] ?? 99) ||
      left.id.localeCompare(right.id),
  );
}

function unavailableSnapshot(providerInstanceId: string, checkedAt: string): OpenCodeUsageOutcome {
  return {
    kind: "snapshot",
    usage: {
      providerInstanceId,
      checkedAt,
      windows: [],
      status: "unavailable",
    },
  };
}

/**
 * Query OpenCode 2's `/api/experimental/usage/limits`.
 * Returns `undefined` ONLY on 404 / 405 / `text/html` (which alone permits the legacy Go credential fallback).
 * `data === null` is authoritative and returns `{ kind: "clear" }` without falling back.
 */
export async function readOpenCode2ServerUsageLimits(
  options: ReadOpenCode2UsageOptions,
): Promise<OpenCodeUsageOutcome | undefined> {
  const timeoutMs = Math.min(options.timeoutMs ?? OPENCODE2_USAGE_TIMEOUT_MS, OPENCODE2_USAGE_TIMEOUT_MS);
  if (timeoutMs <= 0) {
    return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
  }
  const query =
    options.directory === undefined
      ? ""
      : `?${new URLSearchParams({ "location[directory]": options.directory }).toString()}`;
  const pathAndQuery = `/api/experimental/usage/limits${query}`;

  try {
    const response = await options.fetchServer(pathAndQuery, {
      signal: AbortSignal.timeout(timeoutMs),
    });

    const contentType = response.headers.get("content-type")?.split(";")[0]?.trim().toLowerCase();
    if (
      response.status === 404 ||
      response.status === 405 ||
      (response.status === 200 && contentType === "text/html")
    ) {
      await response.body?.cancel().catch(() => {});
      return undefined;
    }

    if (response.status < 200 || response.status >= 300) {
      await response.body?.cancel().catch(() => {});
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }

    const length = Number(response.headers.get("content-length") ?? 0);
    if (Number.isFinite(length) && length > MAX_USAGE_BODY_BYTES) {
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }
    const rawText = await response.text();
    if (Buffer.byteLength(rawText) > MAX_USAGE_BODY_BYTES) {
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }
    const body: unknown = JSON.parse(rawText);
    if (!isRecord(body) || !isRecord(body.location) || typeof body.location.directory !== "string") {
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }

    // Authoritative null: OpenCode has no Console workspace; do not fall back to legacy Go credentials.
    if (body.data === null) {
      return { kind: "clear" };
    }
    if (!isRecord(body.data) || !isRecord(body.data.workspace) || typeof body.data.workspace.id !== "string") {
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }
    if (!Array.isArray(body.data.budgets)) {
      return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
    }

    let go: { rolling: Meter; weekly: Meter; monthly: Meter } | undefined;
    if (body.data.go !== undefined) {
      if (!isRecord(body.data.go)) {
        return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
      }
      const rolling = parseMeter(body.data.go.rolling);
      const weekly = parseMeter(body.data.go.weekly);
      const monthly = parseMeter(body.data.go.monthly);
      if (!rolling || !weekly || !monthly) {
        return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
      }
      go = { rolling, weekly, monthly };
    }

    const budgets: Budget[] = [];
    for (const rawBudget of body.data.budgets) {
      const parsed = parseBudget(rawBudget);
      if (!parsed) return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
      budgets.push(parsed);
    }

    // A Zen-only workspace has neither a Go subscription nor spend limits.
    if (!go && budgets.length === 0) {
      return { kind: "clear" };
    }

    const windows: ProviderUsageWindow[] = [];
    if (go) {
      const goSpecs: ReadonlyArray<readonly ["rolling" | "weekly" | "monthly", UsageWindowKind, string, number | undefined]> = [
        ["rolling", "session", "Session", 300],
        ["weekly", "weekly", "Weekly", 10_080],
        ["monthly", "monthly", "Monthly", undefined],
      ];
      for (const [key, kind, label, duration] of goSpecs) {
        const meter = go[key];
        windows.push({
          id: `go_${key}`,
          kind,
          label: `Go · ${label}`,
          usedPercent: meter.limited ? 100 : clampPercent(meter.percent),
          resetsAt: resetTime(meter.resetsAt),
          ...(duration === undefined ? {} : { windowDurationMins: duration }),
        });
      }
    }

    for (const budget of budgets) {
      const scope = budget.shared || budget.scope === "combined" ? "Shared" : "Individual";
      const covered =
        budget.coverage === "all"
          ? "All spend"
          : budget.models.map((model) => model.name).join(", ") || "Models";
      if (
        budget.per === "model" &&
        budget.coverage === "models" &&
        budget.models.length > 0 &&
        budget.models.every((model) => model.spent !== undefined)
      ) {
        for (const model of budget.models) {
          windows.push({
            id: `budget_${budget.id}_${model.providerID}_${model.modelID}`,
            kind: "other",
            label: `Console · ${scope} · ${model.name}`,
            modelIds: [`${model.providerID}/${model.modelID}`],
            usedPercent: budgetPercent(model.spent ?? budget.spent, budget.limit),
            resetsAt: resetTime(budget.resetsAt),
          });
        }
      } else {
        windows.push({
          id: `budget_${budget.id}`,
          kind: "other",
          label: `Console · ${scope} · ${covered}${budget.per === "model" ? " · Most used model" : ""}`,
          ...(budget.per === "model"
            ? { modelIds: [] }
            : budget.coverage === "models"
              ? {
                  modelIds: budget.models.map((model) => `${model.providerID}/${model.modelID}`),
                }
              : {}),
          usedPercent: budgetPercent(budget.spent, budget.limit),
          resetsAt: resetTime(budget.resetsAt),
        });
      }
    }

    return {
      kind: "snapshot",
      usage: {
        providerInstanceId: options.providerInstanceId,
        checkedAt: options.checkedAt,
        windows: sortWindows(windows),
      },
    };
  } catch {
    return unavailableSnapshot(options.providerInstanceId, options.checkedAt);
  }
}
