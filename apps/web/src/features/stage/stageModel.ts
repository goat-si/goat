// Pure Stage Mode logic (Part 15 P15-4): who booted a device, the action timeline and keystroke chip from the thread's
// host-sanitised screen receipts, the AppLock key rule and which surface the stage shows.
import type { DeviceServiceState, DeviceSummary } from "@goat2/contracts";
import { isKnownTurnItem, type LogLine, type ScreenRunMeta, type TurnItem } from "@goat2/contracts-rs";
import type { StageActionRow, StageDeviceOwnership, StageKeystroke, StageSurface } from "./stageTypes.ts";

/** The live surface's share of the main well; the transcript column takes the rest (38%). */
export const STAGE_SURFACE_SHARE = 0.62;
/** Newest action rows the rail keeps. */
export const STAGE_ACTION_LIMIT = 20;

const SCREEN_TOOL = /(?:^|__)goat_screen_run$/i;
const FAILED_OUTCOMES = new Set(["failed", "refused", "unknown_outcome"]);

type BootDevice = Pick<DeviceSummary, "hostId" | "id" | "name" | "platform" | "physical" | "booted">;

/**
 * Whose running device this is, when GOAT will never shut it down: a physical phone is the person's own (GOAT never
 * powers one off, prepare_shutdown_device in crates/goat2-host-device/src/device/service_ops.rs); a running simulator
 * or emulator that GOAT did not boot and is not booting was booted by the person (the shutdown policy OwnedOnly refuses
 * it). Mirrors the host's is_booted_by_goat (crates/goat2-host-device/src/device/service_state.rs): same host, and the
 * same id, or for an Android emulator the same AVD name. A device GOAT is booting right now is nobody's yet: no badge.
 */
export function stageDeviceOwnership(
  device: BootDevice | undefined,
  state: Pick<DeviceServiceState, "bootedBy" | "bootingDevices">,
): StageDeviceOwnership | null {
  if (!device) return null;
  if (device.physical) return "yourDevice";
  if (!device.booted) return null;
  const same = (hostId: string, id: string, name: string) =>
    hostId === device.hostId && (id === device.id || (device.platform === "android" && device.name !== "" && name === device.name));
  if ((state.bootingDevices ?? []).some((entry) => same(entry.hostId, entry.id, entry.name))) return null;
  return (state.bootedBy ?? []).some((entry) => same(entry.hostId, entry.deviceId, entry.deviceName)) ? null : "bootedByYou";
}

function screenRunOf(item: TurnItem): ScreenRunMeta | null {
  if (!isKnownTurnItem(item) || item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) return null;
  return item.outputMeta?.screenRun ?? null;
}

function rowsOf(key: string, screenRun: ScreenRunMeta, running: boolean): StageActionRow[] {
  const calls = screenRun.calls ?? [];
  const bound = screenRun.targets?.at(-1);
  const target = bound ? { kind: bound.kind, label: bound.label, tabId: bound.tabId ?? null } : null;
  return calls.map((call, index) => ({
    key: key + "/" + index,
    method: call.method,
    verb: call.verb,
    subject: call.subject?.label ?? null,
    shortcut: call.method === "press_key" && call.shortcut ? call.shortcut : null,
    target,
    state: running && index === calls.length - 1 ? "running" : FAILED_OUTCOMES.has(call.outcome) ? "failed" : "done",
  }));
}

/**
 * The thread's screen operations, oldest first, at most `limit`: every receipt of each finished screen_run cell in
 * `lines`, then the receipts a still running cell already carries. Only the host's whitelisted receipt fields are read
 * (method, verb, bound target label, press_key chord, outcome), never arguments or typed text.
 */
export function stageActionRows(
  lines: ReadonlyArray<LogLine>,
  running: Readonly<Record<string, TurnItem>> = {},
  limit = STAGE_ACTION_LIMIT,
): StageActionRow[] {
  const rows: StageActionRow[] = [];
  const finished = new Set<string>();
  for (const line of lines) {
    if (line.type !== "item.completed") continue;
    const screenRun = screenRunOf(line.item);
    if (!screenRun) continue;
    const key = (line.runId ?? "") + "/" + line.item.id;
    finished.add(line.item.id);
    rows.push(...rowsOf(key, screenRun, false));
  }
  for (const item of Object.values(running)) {
    if (finished.has(item.id)) continue;
    const screenRun = screenRunOf(item);
    if (screenRun) rows.push(...rowsOf((item.runId ?? "") + "/" + item.id, screenRun, true));
  }
  return rows.length > limit ? rows.slice(rows.length - limit) : rows;
}

const MODIFIER_SYMBOLS: Readonly<Record<string, string>> = { cmd: "⌘", ctrl: "⌃", alt: "⌥", shift: "⇧" };
const KEY_NAMES: Readonly<Record<string, string>> = { Return: "Enter", Escape: "Esc", Up: "↑", Down: "↓", Left: "←", Right: "→" };

/** "cmd+shift+s" as "⌘⇧S"; named keys keep their name ("Enter", "Tab"). */
export function formatStageShortcut(shortcut: string): string {
  const parts = shortcut.split("+");
  const key = parts.pop() ?? "";
  const mods = parts.map((part) => MODIFIER_SYMBOLS[part] ?? part).join("");
  const name = KEY_NAMES[key] ?? (key.length === 1 ? key.toUpperCase() : key);
  return mods + name;
}

/**
 * The keystroke chip: what the newest screen operation pressed. A press_key chord shows as keys, typing shows as typing
 * (never the text); anything else, or no operation, shows no chip.
 */
export function stageKeystroke(rows: ReadonlyArray<StageActionRow>): StageKeystroke | null {
  const last = rows.at(-1);
  if (!last || last.state === "failed") return null;
  if (last.shortcut) return { kind: "shortcut", text: formatStageShortcut(last.shortcut) };
  if (last.method === "type_text" || last.method === "phone_type" || last.method === "set_value") return { kind: "typing" };
  return null;
}

const EDIT_KEYS = new Set([
  "Enter", "Backspace", "Delete", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown", "Process",
]);

/**
 * AppLock's key rule: typing into the stage yields. Printable keys, editing and arrow keys and IME input count; a
 * Cmd/Ctrl/Alt chord (an app shortcut such as the command palette), Tab (focus moves on), Escape (the stage's stop) and
 * a lone modifier do not.
 */
export function stageKeyYields(event: Pick<KeyboardEvent, "key" | "metaKey" | "ctrlKey" | "altKey" | "isComposing">): boolean {
  if (event.metaKey || event.ctrlKey || event.altKey) return false;
  // An IME composition is typing too (its keys report "Process" or carry isComposing).
  if (event.isComposing) return true;
  return event.key.length === 1 || EDIT_KEYS.has(event.key);
}

/**
 * Whether the person's press or key on `surface` should send cua.yield now: the agent drives it, nobody holds it yet,
 * and the stage takes it on a press (a co-driven physical phone yields on the host when the press reaches it).
 */
export function stageSurfaceYields(surface: StageSurface | null, appLock: boolean, pending: boolean): boolean {
  if (!appLock || pending || !surface || surface.yielded || surface.yieldMode !== "hold") return false;
  return surface.status === "working" || surface.status === "waiting";
}

const isActiveSurface = (surface: StageSurface) => surface.status === "working" || surface.status === "waiting";

/**
 * The surface the stage shows: the chosen one while it lasts, else the first one the agent is working on, else the
 * first. A surface the person picked (`chosenByPerson`, the default) stays, stopped or not. A preference the person
 * did not pick (the right panel's tab as the stage opened) that stopped on its own (not one the person holds) hands
 * off to the surface the agent moved on to, so the stage follows the agent's new tab instead of a dead one.
 */
export function pickStageSurface(
  surfaces: ReadonlyArray<StageSurface>,
  selectedId: string | null,
  chosenByPerson = true,
): StageSurface | null {
  const chosen = selectedId === null ? undefined : surfaces.find((surface) => surface.id === selectedId);
  const active = surfaces.find(isActiveSurface);
  if (chosen && (chosenByPerson || !(chosen.status === "stopped" && !chosen.yielded && active))) return chosen;
  return active ?? surfaces[0] ?? null;
}
