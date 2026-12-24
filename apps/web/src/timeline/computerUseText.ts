// The words of a computer-use run card in the person's language. @goat2/client's work log builds the summary, target and
// settle note in English from a fixed vocabulary (runtime/work-log/computerUse.ts) and the clients share it, so the web
// names the same texts from its catalog here. Text outside that vocabulary (an app's own name, an unknown tool) is kept.
import type { ComputerUseRun } from "@goat2/client/work-log";
import { webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import "../i18n/groups/workerSteps.ts";

const SUMMARY_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  Click: "workerSteps.computer.click",
  "Double-click": "workerSteps.computer.doubleClick",
  "Right-click": "workerSteps.computer.rightClick",
  Drag: "workerSteps.computer.drag",
  "Move the pointer": "workerSteps.computer.movePointer",
  "Set a value": "workerSteps.computer.setValue",
  "Choose a menu item": "workerSteps.computer.chooseMenuItem",
  "Choose an option": "workerSteps.computer.chooseOption",
  "Bring a window to the front": "workerSteps.computer.bringToFront",
  "Force quit an app": "workerSteps.computer.forceQuit",
  "Move a window": "workerSteps.computer.moveWindow",
  "Look at a window": "workerSteps.computer.lookAtWindow",
  "Wait for a window to settle": "workerSteps.computer.waitForWindow",
  "Look at the desktop": "workerSteps.computer.lookAtDesktop",
  "Zoom in": "workerSteps.computer.zoomIn",
  "Check a window": "workerSteps.computer.checkWindow",
  "List apps": "workerSteps.computer.listApps",
  "List windows": "workerSteps.computer.listWindows",
  "Read the accessibility tree": "workerSteps.computer.readTree",
  "Read the screen size": "workerSteps.computer.readScreenSize",
  "Read the pointer position": "workerSteps.computer.readPointer",
  "Check permissions": "workerSteps.computer.checkPermissions",
  "Run steps": "workerSteps.computer.runSteps",
  "Run a script": "workerSteps.computer.runScript",
  "Type text": "workerSteps.computer.typeText",
  "Press a key": "workerSteps.computer.pressKey",
  "Press a shortcut": "workerSteps.computer.pressShortcut",
  Scroll: "workerSteps.computer.scroll",
  "Scroll up": "workerSteps.computer.scrollUp",
  "Scroll down": "workerSteps.computer.scrollDown",
  "Scroll left": "workerSteps.computer.scrollLeft",
  "Scroll right": "workerSteps.computer.scrollRight",
  "Open an app": "workerSteps.computer.openAnApp",
  "Screen tool": "workerSteps.screen.tool",
};

type Pattern = readonly [tools: readonly string[], pattern: RegExp, key: WebTranslationKey];

const SUMMARY_PATTERNS: readonly Pattern[] = [
  [["click"], /^Click element (?<element>.+)$/u, "workerSteps.computer.clickElement"],
  [["double_click"], /^Double-click element (?<element>.+)$/u, "workerSteps.computer.doubleClickElement"],
  [["right_click"], /^Right-click element (?<element>.+)$/u, "workerSteps.computer.rightClickElement"],
  [["click"], /^Click at (?<x>.+), (?<y>.+)$/u, "workerSteps.computer.clickAt"],
  [["double_click"], /^Double-click at (?<x>.+), (?<y>.+)$/u, "workerSteps.computer.doubleClickAt"],
  [["right_click"], /^Right-click at (?<x>.+), (?<y>.+)$/u, "workerSteps.computer.rightClickAt"],
  [["type_text"], /^Type (?<count>1) character$/u, "workerSteps.computer.typeCharactersOne"],
  [["type_text"], /^Type (?<count>\d+) characters$/u, "workerSteps.computer.typeCharactersOther"],
  [["press_key", "hotkey"], /^Press (?<keys>.+)$/u, "workerSteps.computer.pressKeys"],
  [["launch_app"], /^Open (?<app>.+)$/u, "workerSteps.computer.openApp"],
];

/** What a call did ("Click element 3"), as its run card and row show it. */
export function computerUseSummaryLabel(run: Pick<ComputerUseRun, "tool" | "summary">, locale?: WebLocale): string {
  const summary = run.summary.trim();
  const key = Object.hasOwn(SUMMARY_KEYS, summary) ? SUMMARY_KEYS[summary] : undefined;
  if (key !== undefined) return webT(key, undefined, locale);
  for (const [tools, pattern, patternKey] of SUMMARY_PATTERNS) {
    const match = tools.includes(run.tool) ? pattern.exec(summary) : null;
    if (match) return webT(patternKey, match.groups, locale);
  }
  return summary;
}

/** The target a card names: an app's or window's own name, or the process a call addressed. */
export function computerUseTargetLabel(target: string, locale?: WebLocale): string {
  const match = /^Process (?<pid>\d+)(?:, window (?<window>\d+))?$/u.exec(target);
  if (!match?.groups?.pid) return target;
  const { pid, window } = match.groups;
  return window === undefined
    ? webT("workerSteps.computer.process", { pid }, locale)
    : webT("workerSteps.computer.processWindow", { pid, window }, locale);
}

const SETTLE_REASON_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  "focus is private or unknown": "workerSteps.computer.settle.privateFocus",
  "Accessibility access is not granted": "workerSteps.computer.settle.noAccessibility",
  "the app is not approved": "workerSteps.computer.settle.notApproved",
  "the final read was incomplete": "workerSteps.computer.settle.incompleteRead",
};

/** The note under a card whose window did not settle. The failed check in parentheses is the driver's own text. */
export function computerUseNoteLabel(note: string, locale?: WebLocale): string {
  if (note === "Window did not settle before the deadline") return webT("workerSteps.computer.settle.deadline", undefined, locale);
  if (note === "Window closed before it settled") return webT("workerSteps.computer.settle.closed", undefined, locale);
  const match = /^Window did not settle: (?<known>[^(]*?)(?<check> \(.*\))?$/u.exec(note);
  if (!match?.groups) return note;
  const { known = "", check = "" } = match.groups;
  const key = Object.hasOwn(SETTLE_REASON_KEYS, known) ? SETTLE_REASON_KEYS[known] : undefined;
  const reason = key === undefined ? known : webT(key, undefined, locale);
  return webT("workerSteps.computer.settle.reason", { reason: reason + check }, locale);
}
