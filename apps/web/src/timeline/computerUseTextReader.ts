// The words of a computer-use run card in the person's language. @goat2/client's work log builds the summary, target and
// settle note in English from a fixed vocabulary (runtime/work-log/computerUse.ts) and the clients share it, so the web
// names the same texts from its catalog here. Text outside that vocabulary (an app's own name, an unknown tool) is kept.
import type { ComputerUseRun } from "@goat2/client/work-log";
import { webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import "../i18n/groups/workerSteps.ts";
import "../i18n/groups/computerSteps.ts";

const SUMMARY_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  Click: "computerSteps.click",
  "Double-click": "computerSteps.doubleClick",
  "Right-click": "computerSteps.rightClick",
  Drag: "computerSteps.drag",
  "Move the pointer": "computerSteps.movePointer",
  "Set a value": "computerSteps.setValue",
  "Choose a menu item": "computerSteps.chooseMenuItem",
  "Choose an option": "computerSteps.chooseOption",
  "Bring a window to the front": "computerSteps.bringToFront",
  "Force quit an app": "computerSteps.forceQuit",
  "Move a window": "computerSteps.moveWindow",
  "Look at a window": "computerSteps.lookAtWindow",
  "Wait for a window to settle": "computerSteps.waitForWindow",
  "Look at the desktop": "computerSteps.lookAtDesktop",
  "Zoom in": "computerSteps.zoomIn",
  "Check a window": "computerSteps.checkWindow",
  "List apps": "computerSteps.listApps",
  "List windows": "computerSteps.listWindows",
  "Read the accessibility tree": "computerSteps.readTree",
  "Read the screen size": "computerSteps.readScreenSize",
  "Read the pointer position": "computerSteps.readPointer",
  "Check permissions": "computerSteps.checkPermissions",
  "Run steps": "computerSteps.runSteps",
  "Run a script": "computerSteps.runScript",
  "Type text": "computerSteps.typeText",
  "Press a key": "computerSteps.pressKey",
  "Press a shortcut": "computerSteps.pressShortcut",
  Scroll: "computerSteps.scroll",
  "Scroll up": "computerSteps.scrollUp",
  "Scroll down": "computerSteps.scrollDown",
  "Scroll left": "computerSteps.scrollLeft",
  "Scroll right": "computerSteps.scrollRight",
  "Open an app": "computerSteps.openAnApp",
  "Screen tool": "workerSteps.screen.tool",
};

type Pattern = readonly [tools: readonly string[], pattern: RegExp, key: WebTranslationKey];

const SUMMARY_PATTERNS: readonly Pattern[] = [
  [["click"], /^Click element (?<element>.+)$/u, "computerSteps.clickElement"],
  [["double_click"], /^Double-click element (?<element>.+)$/u, "computerSteps.doubleClickElement"],
  [["right_click"], /^Right-click element (?<element>.+)$/u, "computerSteps.rightClickElement"],
  [["click"], /^Click at (?<x>.+), (?<y>.+)$/u, "computerSteps.clickAt"],
  [["double_click"], /^Double-click at (?<x>.+), (?<y>.+)$/u, "computerSteps.doubleClickAt"],
  [["right_click"], /^Right-click at (?<x>.+), (?<y>.+)$/u, "computerSteps.rightClickAt"],
  [["type_text"], /^Type (?<count>1) character$/u, "computerSteps.typeCharactersOne"],
  [["type_text"], /^Type (?<count>\d+) characters$/u, "computerSteps.typeCharactersOther"],
  [["press_key", "hotkey"], /^Press (?<keys>.+)$/u, "computerSteps.pressKeys"],
  [["launch_app"], /^Open (?<app>.+)$/u, "computerSteps.openApp"],
];

/** What a call did ("Click element 3"), as its run card and row show it. */
export function readComputerUseSummary(run: Pick<ComputerUseRun, "tool" | "summary">, locale: WebLocale): string {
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
export function readComputerUseTarget(target: string, locale: WebLocale): string {
  const match = /^Process (?<pid>\d+)(?:, window (?<window>\d+))?$/u.exec(target);
  if (!match?.groups?.pid) return target;
  const { pid, window } = match.groups;
  return window === undefined
    ? webT("computerSteps.process", { pid }, locale)
    : webT("computerSteps.processWindow", { pid, window }, locale);
}

const SETTLE_REASON_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  "focus is private or unknown": "computerSteps.settle.privateFocus",
  "Accessibility access is not granted": "computerSteps.settle.noAccessibility",
  "the app is not approved": "computerSteps.settle.notApproved",
  "the final read was incomplete": "computerSteps.settle.incompleteRead",
};

/** The note under a card whose window did not settle. The failed check in parentheses is the driver's own text. */
export function readComputerUseNote(note: string, locale: WebLocale): string {
  if (note === "Window did not settle before the deadline") return webT("computerSteps.settle.deadline", undefined, locale);
  if (note === "Window closed before it settled") return webT("computerSteps.settle.closed", undefined, locale);
  const match = /^Window did not settle: (?<known>[^(]*?)(?<check> \(.*\))?$/u.exec(note);
  if (!match?.groups) return note;
  const { known = "", check = "" } = match.groups;
  const key = Object.hasOwn(SETTLE_REASON_KEYS, known) ? SETTLE_REASON_KEYS[known] : undefined;
  const reason = key === undefined ? known : webT(key, undefined, locale);
  return webT("computerSteps.settle.reason", { reason: reason + check }, locale);
}
