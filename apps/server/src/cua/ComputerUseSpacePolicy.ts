/** Foreground actions that can be attributed to the exact window the driver will activate. */
import type { ComputerUseCallReservation } from "@goat/contracts";
import { backgroundBatch } from "./ComputerUseBatchScope.ts";
import { requiresForeground } from "./ComputerUseCallReservations.ts";
import type { Envelope } from "./ComputerUseLeaseProtocol.ts";
import { targetOf } from "./computerUseTarget.ts";

type Call = Pick<Extract<ComputerUseCallReservation, { action: "reserve" }>, "name" | "args">;
const singleWindow = new Set([
  "bring_to_front",
  "invoke_menu",
  "press_key",
  "hotkey",
  "click",
  "double_click",
  "right_click",
  "scroll",
  "drag",
  "type_text",
  "type_text_chars",
]);

const object = (value: unknown): Record<string, unknown> | undefined =>
  typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;

// A menu command may raise its window even without a delivery mode. Composite tools can resolve
// another window after their first step; a snapshot of the outer target cannot authorize that.
export const needsSpaceCheck = (call: Call) =>
  call.name === "invoke_menu" ||
  call.name === "browser_prepare" ||
  call.name === "run_actions" ||
  (call.name === "run_steps" && !backgroundBatch(call.name, call.args)) ||
  requiresForeground(call);

export function spaceCheckTarget(call: Call) {
  if (!singleWindow.has(call.name)) return undefined;
  const args = object(call.args);
  const target = object(args?.target);
  if (
    target &&
    (target.kind !== "window" ||
      (call.name === "bring_to_front" || call.name === "invoke_menu"
        ? target.pid !== args?.pid || target.window_id !== args?.window_id
        : args?.pid !== undefined || args?.window_id !== undefined))
  )
    return undefined;
  const window = targetOf(args);
  return window &&
    window.pid > 0 &&
    window.windowId > 0 &&
    Number.isSafeInteger(window.pid) &&
    Number.isSafeInteger(window.windowId)
    ? window
    : undefined;
}

export function readSpaceWindow(
  reply: Envelope | undefined,
  target: { pid: number; windowId: number },
) {
  if (reply?.error !== undefined || reply?.result?.isError === true) return undefined;
  const windows = object(reply?.result?.structuredContent)?.windows;
  if (!Array.isArray(windows)) return undefined;
  const matches = windows
    .map(object)
    .filter((row) => row?.pid === target.pid && row.window_id === target.windowId);
  const row = matches.length === 1 ? matches[0] : undefined;
  if (!row || row.layer !== 0 || typeof row.on_current_space !== "boolean") return undefined;
  return row;
}

/** An unreadable Space or process identity never gets a one-shot exception. */
export function switchDestination(row: ReturnType<typeof readSpaceWindow> | void) {
  if (
    !row ||
    row.on_current_space !== false ||
    typeof row.process_instance !== "string" ||
    !row.process_instance ||
    typeof row.current_space_id !== "number" ||
    !Number.isSafeInteger(row.current_space_id) ||
    row.current_space_id <= 0 ||
    !Array.isArray(row.space_ids) ||
    row.space_ids.length === 0 ||
    row.space_ids.length > 32 ||
    !row.space_ids.every(
      (n): n is number => typeof n === "number" && Number.isSafeInteger(n) && n > 0,
    ) ||
    row.space_ids.includes(row.current_space_id)
  )
    return undefined;
  return {
    processInstance: row.process_instance,
    currentSpace: row.current_space_id,
    targetSpaces: [...new Set(row.space_ids)].sort((a, b) => a - b),
  };
}
