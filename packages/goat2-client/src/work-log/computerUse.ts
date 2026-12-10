import type { ToolActivityIcon } from "./toolPresentation.ts";

import type { WorkLogToolLifecycleStatus } from "./presentation.ts";

export type ComputerUseRunStatus =
  | "running"
  | "succeeded"
  | "unsettled"
  | "failed"
  | "denied"
  | "stopped";

/** A computer-use call as its run card shows it. */
export interface ComputerUseRun {
  readonly tool: string;
  readonly summary: string;
  /** The app or window the call names in its input; an observation names it better in its output. */
  readonly target: string | null;
  /** How the call names its app, for the app's icon: a bundle id, an app name, or a pid. */
  readonly app: ComputerUseAppRef | null;
}

/** What identifies a call's app well enough to find its icon in the host's app catalog. */
export interface ComputerUseAppRef {
  readonly bundleId?: string;
  readonly name?: string;
  readonly pid?: number;
}

/**
 * The catalog entry a call's app is, matched by bundle id, then by name (case-insensitive); a pid
 * alone matches nothing, since the catalog does not carry pids. Null when nothing matches, so
 * the row keeps its generic icon.
 */
export function computerUseCatalogApp<App extends { readonly id: string; readonly name: string }>(
  ref: ComputerUseAppRef | null,
  catalog: ReadonlyArray<App>,
): App | null {
  if (ref === null) return null;
  if (ref.bundleId !== undefined) {
    const id = ref.bundleId.toLowerCase();
    const byId = catalog.find((app) => app.id.toLowerCase() === id);
    if (byId !== undefined) return byId;
  }
  if (ref.name !== undefined) {
    const name = ref.name.toLowerCase();
    return catalog.find((app) => app.name.toLowerCase() === name) ?? null;
  }
  return null;
}

const APP_ID_PATTERN = /^[A-Za-z0-9._-]+$/u;

/**
 * The icon a computer use row shows for its app, through the same native app icon asset the
 * Codex tool rows use: by bundle id when the call or its observation named one, else by app name.
 * A pid alone, or an id the asset cannot name (an executable path), keeps the generic icon.
 */
export function computerUseAppToolIcon(
  ...refs: ReadonlyArray<ComputerUseAppRef | null>
): Extract<ToolActivityIcon, { readonly _tag: "native-app" }> | undefined {
  for (const ref of refs) {
    const appId = ref?.bundleId;
    if (appId !== undefined && appId.length <= 512 && APP_ID_PATTERN.test(appId))
      return { _tag: "native-app", app: { _tag: "app-id", appId } };
  }
  for (const ref of refs) {
    const displayName = ref?.name;
    if (displayName !== undefined && !/[\\/]/u.test(displayName) && displayName.length <= 160)
      return { _tag: "native-app", app: { _tag: "display-name", displayName } };
  }
  return undefined;
}

/** The app name a row's accessible label adds, from the call or its observation. */
export function computerUseAppName(
  ...refs: ReadonlyArray<ComputerUseAppRef | null>
): string | null {
  for (const ref of refs) if (ref?.name !== undefined) return ref.name;
  for (const ref of refs) if (ref?.bundleId !== undefined) return ref.bundleId;
  return null;
}

/** The app an observation's result names, for a row whose call named only a pid. */
export function computerUseObservedApp(output: unknown): ComputerUseAppRef | null {
  const structured = record(record(output)?.structuredContent) ?? record(output);
  const fields =
    structured?.app_name !== undefined || structured?.bundle_id !== undefined
      ? structured
      : jsonTextFields(output);
  const bundleId = label(fields?.bundle_id, 255);
  const name = label(fields?.app_name, 255);
  if (bundleId === undefined && name === undefined) return null;
  return {
    ...(bundleId === undefined ? {} : { bundleId }),
    ...(name === undefined ? {} : { name }),
  };
}

/** The app and window title an observation's result names; a title that is the app's name once. */
export function computerUseObservedTarget(output: unknown): string | null {
  const structured = record(record(output)?.structuredContent) ?? record(output);
  const fields =
    structured?.app_name !== undefined || structured?.window_title !== undefined
      ? structured
      : jsonTextFields(output);
  const app = label(fields?.app_name);
  const title = label(fields?.window_title);
  return app !== undefined && title !== undefined && title.toLowerCase() !== app.toLowerCase()
    ? `${title} in ${app}`
    : (app ?? title ?? null);
}

/**
 * GOAT folds a screenshot result's structured fields into a JSON text block, because Codex drops
 * the image beside structuredContent, so an observation's names can arrive that way.
 */
function jsonTextFields(output: unknown): Record<string, unknown> | undefined {
  const blocks = Array.isArray(output) ? output : record(output)?.content;
  if (!Array.isArray(blocks)) return undefined;
  for (const block of blocks) {
    const text = record(block)?.type === "text" ? record(block)?.text : undefined;
    if (typeof text !== "string" || !text.startsWith("{") || text.length > 65_536) continue;
    try {
      const parsed = record(JSON.parse(text));
      if (
        parsed?.app_name !== undefined ||
        parsed?.window_title !== undefined ||
        parsed?.bundle_id !== undefined
      )
        return parsed;
    } catch {
      // Plain text that only looks like JSON.
    }
  }
  return undefined;
}

export function computerUseRunStatus(
  status: WorkLogToolLifecycleStatus | undefined,
): ComputerUseRunStatus | null {
  switch (status) {
    case "inProgress":
      return "running";
    case "completed":
      return "succeeded";
    case "failed":
      return "failed";
    case "declined":
      return "denied";
    case "stopped":
      return "stopped";
    default:
      return null;
  }
}

export const COMPUTER_USE_RUN_STATUS_LABELS: Readonly<Record<ComputerUseRunStatus, string>> = {
  running: "Running",
  succeeded: "Done",
  unsettled: "Not settled",
  failed: "Failed",
  denied: "Denied",
  stopped: "Stopped",
};


function record(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>) : undefined;
}
function label(value: unknown, max = 60): string | undefined {
  if (typeof value !== "string" && typeof value !== "number") return undefined;
  const text = String(value).trim();
  if (text.length === 0) return undefined;
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}
