import type { OrchestrationV2TurnItem, ToolActivityIcon } from "@goat2/contracts";
import {
  COMPUTER_USE_TOOL_SOURCE,
  computerUseTypedTextLength,
  cuaDriverToolName,
  replaceComputerUseTypedText,
} from "@goat2/shared/toolActivity";
import { toolOutputSettle } from "@goat2/shared/toolOutput";
import { resolveGoatMcpShippedToolId } from "@goat2/shared/goatMcpToolPresentation";
import { goatCallTarget } from "@goat2/contracts/agentSurface/callArguments";
import { resolveAgentSurfaceEntry } from "@goat2/contracts/agentSurface/resolve";
import type {
  ComputerUseAppRef,
  ComputerUseRun,
  ComputerUseRunStatus,
  ToolActivityIcon as ClientToolActivityIcon,
} from "@goat2/client/work-log";

// Moved to @goat2/client (Cut 3A): the run types, app refs, observed target and run status; v1 callers keep this path.
export {
  COMPUTER_USE_RUN_STATUS_LABELS,
  computerUseAppName,
  computerUseAppToolIcon,
  computerUseCatalogApp,
  computerUseObservedApp,
  computerUseObservedTarget,
  computerUseRunStatus,
  type ComputerUseAppRef,
  type ComputerUseRun,
  type ComputerUseRunStatus,
} from "@goat2/client/work-log";

// Fail typecheck when the client's icon copy stops fitting v1's contract icon.
type Assert<T extends true> = T;
export type ComputerUseIconFitsV1 = Assert<
  ClientToolActivityIcon extends ToolActivityIcon ? true : false
>;

function inputApp(input: Record<string, unknown>): ComputerUseAppRef | null {
  const bundleId = label(input.bundle_id, 255);
  const name = label(input.name, 255) ?? label(input.app_name, 255);
  const pid = typeof input.pid === "number" && Number.isInteger(input.pid) ? input.pid : undefined;
  if (bundleId === undefined && name === undefined && pid === undefined) return null;
  return {
    ...(bundleId === undefined ? {} : { bundleId }),
    ...(name === undefined ? {} : { name }),
    ...(pid === undefined ? {} : { pid }),
  };
}

const SUMMARIES: Readonly<Record<string, string>> = {
  click: "Click",
  double_click: "Double-click",
  right_click: "Right-click",
  drag: "Drag",
  move_cursor: "Move the pointer",
  set_value: "Set a value",
  invoke_menu: "Choose a menu item",
  select_option: "Choose an option",
  bring_to_front: "Bring a window to the front",
  kill_app: "Force quit an app",
  set_window_frame: "Move a window",
  get_window_state: "Look at a window",
  wait_for_window_settle: "Wait for a window to settle",
  get_desktop_state: "Look at the desktop",
  zoom: "Zoom in",
  verify_state: "Check a window",
  list_apps: "List apps",
  list_windows: "List windows",
  get_accessibility_tree: "Read the accessibility tree",
  get_screen_size: "Read the screen size",
  get_cursor_position: "Read the pointer position",
  check_permissions: "Check permissions",
  run_steps: "Run steps",
  run_script: "Run a script",
};

function record(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function label(value: unknown, max = 60): string | undefined {
  if (typeof value !== "string" && typeof value !== "number") return undefined;
  const text = String(value).trim();
  if (text.length === 0) return undefined;
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}

function keys(value: unknown): ReadonlyArray<string> {
  return Array.isArray(value) ? value.flatMap((key) => label(key, 20) ?? []) : [];
}

const characters = (length: number) => `${length} character${length === 1 ? "" : "s"}`;

/**
 * A computer-use call's input with its typed text replaced by the text's length. The text can be
 * a password, so the expanded row, its copy text and every client show only how long it was. The
 * server sends a redacted marker; raw text from a server that did not redact gets the same label.
 */
export function computerUseDisplayInput(
  toolName: string | null | undefined,
  input: unknown,
): unknown {
  return replaceComputerUseTypedText(toolName, input, characters);
}

function summary(tool: string, input: Record<string, unknown>, appName?: string): string {
  switch (tool) {
    case "click":
    case "double_click":
    case "right_click": {
      const verb = SUMMARIES[tool];
      const element = label(input.element_index);
      if (element !== undefined) return `${verb} element ${element}`;
      const x = label(input.x);
      const y = label(input.y);
      return x !== undefined && y !== undefined ? `${verb} at ${x}, ${y}` : `${verb}`;
    }
    case "type_text": {
      // Typed text can be a password, so the card shows only how long it was.
      const length = computerUseTypedTextLength("cua-driver.type_text", input) ?? 0;
      return length === 0 ? "Type text" : `Type ${characters(length)}`;
    }
    case "press_key": {
      const key = label(input.key, 20);
      return key === undefined
        ? "Press a key"
        : `Press ${[...keys(input.modifiers), key].join("+")}`;
    }
    case "hotkey": {
      const combo = keys(input.keys);
      return combo.length === 0 ? "Press a shortcut" : `Press ${combo.join("+")}`;
    }
    case "scroll": {
      const direction = label(input.direction, 10);
      return direction === undefined ? "Scroll" : `Scroll ${direction}`;
    }
    case "launch_app":
      return `Open ${label(input.name) ?? appName ?? label(input.bundle_id) ?? "an app"}`;
    default:
      return SUMMARIES[tool] ?? tool.replaceAll("_", " ");
  }
}

function inputTarget(input: Record<string, unknown>, appName: string | undefined): string | null {
  const app = label(input.name) ?? appName ?? label(input.bundle_id);
  if (app !== undefined) return app;
  const pid = label(input.pid, 12);
  if (pid === undefined) return null;
  const window = label(input.window_id, 12);
  return window === undefined ? `Process ${pid}` : `Process ${pid}, window ${window}`;
}

export function hasComputerUseHistory(item: OrchestrationV2TurnItem | undefined): boolean {
  if (item?.type !== "dynamic_tool" || item.toolName === null) return false;
  if (cuaDriverToolName(item.toolName) !== undefined || item.toolName === "cua_repl.js")
    return true;
  const name = item.toolName.toLowerCase();
  const tool = resolveGoatMcpShippedToolId(name);
  if (tool === "goat_call") {
    const envelope = record(item.input);
    const input =
      envelope?.server === "goat" && envelope.tool === "goat_call"
        ? envelope.arguments
        : item.input;
    const target = goatCallTarget(input).path;
    if (typeof target !== "string") return false;
    const path = resolveAgentSurfaceEntry(target)?.path ?? target;
    return (
      path.startsWith("preview.") || path.startsWith("screen.") || path === "surface.screen_run"
    );
  }
  if (
    tool === "goat_screen_run" ||
    tool?.startsWith("preview_") ||
    tool?.startsWith("goat_preview_")
  )
    return true;
  return /^(?:(?:mcp[-_]{1,2})?goat(?:__|[-_.:/ ])|goat-\S+_)?(?:(?:goat_)?screen[._]run|(?:goat_)?preview[._].+)$/u.test(
    name,
  );
}

export function computerUseRun(
  item: OrchestrationV2TurnItem | undefined,
): ComputerUseRun | undefined {
  if (item?.type !== "dynamic_tool") return undefined;
  const tool = cuaDriverToolName(item.toolName);
  if (tool === undefined) return undefined;
  const raw = record(item.input);
  // ACP children keep the call in its {server, tool, arguments} envelope.
  const input = (raw?.server === "cua-driver" ? record(raw.arguments) : raw) ?? {};
  // The server names a pid-only call's app on the item, as a launch by bundle id learns it too.
  const appName =
    item.toolSource?.kind === "computer" && item.toolSource.key !== COMPUTER_USE_TOOL_SOURCE.key
      ? item.toolSource.name
      : undefined;
  return {
    tool,
    summary: summary(tool, input, appName),
    target: inputTarget(input, appName),
    app: inputApp(input),
  };
}

const SETTLE_REASONS: Readonly<Record<string, string>> = {
  private_or_unknown_focus: "focus is private or unknown",
  accessibility_not_granted: "Accessibility access is not granted",
  app_not_approved: "the app is not approved",
  degraded_final_sample: "the final read was incomplete",
};

/**
 * The status a card shows for a finished call, and a note when the result contradicts it: a
 * settle wait completes as a tool call whether or not the window settled (#1585).
 */
export function computerUseResult(
  run: ComputerUseRun | undefined,
  status: ComputerUseRunStatus | null,
  output: unknown,
): { readonly status: ComputerUseRunStatus | null; readonly note: string | null } {
  if (status !== "succeeded" || run?.tool !== "wait_for_window_settle")
    return { status, note: null };
  // The wire keeps the outcome in compact output, so a row that never fetched detail reads it too.
  const settle = toolOutputSettle(output);
  if (settle === undefined || settle.outcome === "settled") return { status, note: null };
  const note =
    settle.outcome === "pending"
      ? "Window did not settle before the deadline"
      : settle.outcome === "destroyed"
        ? "Window closed before it settled"
        : `Window did not settle: ${settleReason(settle.reason) || settle.outcome}`;
  return { status: "unsettled", note };
}

/** A known reason reads as words; a privacy refusal adds the check that failed, as in "(tree children unsupported: AXGroup)". */
function settleReason(reason: string): string {
  const known = SETTLE_REASONS[reason];
  if (known !== undefined) return known;
  const split = reason.indexOf(":");
  const head = split < 0 ? undefined : SETTLE_REASONS[reason.slice(0, split)];
  if (head === undefined) return reason.replaceAll("_", " ");
  const detail = reason
    .slice(split + 1)
    .split(",")
    // "seen:" entries summarize the helper's reads for diagnosis; the card shows only the problems.
    .filter((problem) => !problem.startsWith("seen:"))
    .map((problem) => {
      const [check = "", ...names] = problem.split(":");
      return [check.replaceAll("_", " "), ...names].join(": ");
    })
    .join("; ");
  return `${head} (${detail})`;
}

/**
 * A card's status from its row: the wire item's compact output keeps the settle outcome even when
 * fetched detail was cut at its byte limit, so it is read first and the detail only fills a gap.
 */
export function computerUseItemResult(
  run: ComputerUseRun | undefined,
  status: ComputerUseRunStatus | null,
  wireOutput: unknown,
  fetchedOutput: unknown,
): { readonly status: ComputerUseRunStatus | null; readonly note: string | null } {
  const fromWire = computerUseResult(run, status, wireOutput);
  return fromWire.note !== null || fetchedOutput === undefined
    ? fromWire
    : computerUseResult(run, status, fetchedOutput);
}

/**
 * Whether a card must fetch detail for its status even with screenshots hidden: a settle row whose
 * wire output carries no outcome, as from a server before compact settle outcomes.
 */
export function computerUseNeedsResultDetail(
  run: ComputerUseRun | undefined,
  wireOutput: unknown,
): boolean {
  return run?.tool === "wait_for_window_settle" && toolOutputSettle(wireOutput) === undefined;
}
