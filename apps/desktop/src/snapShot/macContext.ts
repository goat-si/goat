import * as NodeChildProcess from "node:child_process";

import type { ExecFileOutput } from "./MacSnapShot.ts";

export const OSASCRIPT_BINARY = "/usr/bin/osascript";
export const ACTIVE_WINDOW_TIMEOUT_MS = 2_500;
export const ACCESSIBILITY_TIMEOUT_MS = 1_500;
export const MAC_CONTEXT_MAX_BUFFER = 512 * 1024;
export const MAX_ACCESSIBILITY_SUMMARY_CHARS = 1_500;

const MAC_HELPER_STRIP_MAX_THICKNESS_RATIO = 0.25;
// During a ScreenCaptureKit window share macOS adds a tiny titled sharing indicator (66x20 or 31x20)
// to the shared app's own window list, in front of the window being shared (lifted from GOAT 1 ActiveWindow.ts).
const MAC_SHARING_INDICATOR_TITLE = "Window";
const MAC_SHARING_INDICATOR_MAX_WIDTH = 100;
const MAC_SHARING_INDICATOR_MAX_HEIGHT = 28;

export interface MacSnapShotContext {
  readonly appName?: string;
  readonly windowTitle?: string;
  readonly bundleId?: string;
  readonly accessibilitySummary?: string;
  readonly capturedAt: string;
}

export interface MacContextExecOptions {
  readonly timeout: number;
  readonly maxBuffer: number;
}

export interface MacContextDeps {
  readonly platform?: NodeJS.Platform;
  readonly osascriptPath?: string;
  readonly selfProcessId?: number;
  readonly execFile?: (
    file: string,
    args: readonly string[],
    options: MacContextExecOptions,
  ) => Promise<ExecFileOutput>;
  readonly checkAccessibilityAccess?: () => Promise<boolean> | boolean;
  readonly now?: () => Date;
}

interface MacWindowBounds {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

interface MacWindowCandidate {
  readonly id: number;
  readonly title: string;
  readonly bounds: MacWindowBounds;
  readonly alpha: number;
}

interface MacActiveWindowLookup {
  readonly owner: {
    readonly name: string;
    readonly processId: number;
    readonly bundleId: string;
  };
  readonly windows: readonly MacWindowCandidate[];
}

const MAC_ACTIVE_WINDOW_SCRIPT = `
ObjC.import("CoreGraphics");
ObjC.import("AppKit");
function run() {
  const app = $.NSWorkspace.sharedWorkspace.frontmostApplication;
  if (app.isNil()) return "";
  const pid = app.processIdentifier;
  const rawName = app.localizedName;
  let ownerName = rawName && !rawName.isNil() ? String(rawName.js || "") : "";
  const rawBundle = app.bundleIdentifier;
  const bundleId = rawBundle && !rawBundle.isNil() ? String(rawBundle.js || "") : "";
  const list = $.CGWindowListCopyWindowInfo(
    $.kCGWindowListOptionOnScreenOnly | $.kCGWindowListExcludeDesktopElements,
    $.kCGNullWindowID,
  );
  const windows = [];
  if (list && !list.isNil()) {
    $.CFMakeCollectable(list);
    const count = $.CFArrayGetCount(list);
    for (let i = 0; i < count; i++) {
      const w = ObjC.castRefToObject($.CFArrayGetValueAtIndex(list, i));
      const ownerPidRef = w.objectForKey("kCGWindowOwnerPID");
      if (!ownerPidRef || ownerPidRef.isNil() || ownerPidRef.js !== pid) continue;
      const layerRef = w.objectForKey("kCGWindowLayer");
      if (!layerRef || layerRef.isNil() || layerRef.js !== 0) continue;
      if (!ownerName) {
        ownerName = String(ObjC.unwrap(w.objectForKey("kCGWindowOwnerName")) || "");
      }
      const b = ObjC.deepUnwrap(w.objectForKey("kCGWindowBounds"));
      if (!b) continue;
      const idRef = w.objectForKey("kCGWindowNumber");
      const alphaRef = w.objectForKey("kCGWindowAlpha");
      windows.push({
        id: idRef && !idRef.isNil() ? Number(idRef.js) : 0,
        title: String(ObjC.unwrap(w.objectForKey("kCGWindowName")) || ""),
        bounds: {
          x: Number(b.X || 0),
          y: Number(b.Y || 0),
          width: Number(b.Width || 0),
          height: Number(b.Height || 0),
        },
        alpha: alphaRef && !alphaRef.isNil() ? Number(alphaRef.js) : 0,
      });
    }
  }
  return JSON.stringify({
    owner: {
      name: ownerName,
      processId: pid,
      bundleId: bundleId,
    },
    windows: windows,
  });
}
`;

const MAC_ACCESSIBILITY_SCRIPT = `
function run() {
  const se = Application("System Events");
  const procs = se.applicationProcesses.whose({ frontmost: true });
  if (procs.length === 0) return "";
  const proc = procs[0];
  let win = null;
  try {
    const wins = proc.windows();
    if (wins.length > 0) win = wins[0];
  } catch (e) {
    return "";
  }
  if (!win) return "";
  const lines = [];
  let charBudget = 2400;
  const pushText = (raw) => {
    if (typeof raw !== "string") return;
    const trimmed = raw.trim();
    if (!trimmed) return;
    lines.push(trimmed);
    charBudget -= trimmed.length + 1;
  };
  try {
    pushText(String(win.name() || ""));
  } catch (e) {}
  let elements = [];
  try {
    elements = win.entireContents();
  } catch (e) {
    try {
      elements = win.uiElements();
    } catch (e2) {
      elements = [];
    }
  }
  const maxElements = Math.min(elements.length, 160);
  for (let i = 0; i < maxElements && charBudget > 0; i++) {
    const el = elements[i];
    let role = "";
    try {
      role = String(el.role() || "");
    } catch (e) {
      continue;
    }
    if (
      role !== "AXStaticText" &&
      role !== "AXHeading" &&
      role !== "AXTextField" &&
      role !== "AXTextArea" &&
      role !== "AXButton" &&
      role !== "AXLink" &&
      role !== "AXTab" &&
      role !== "AXPopUpButton"
    ) {
      continue;
    }
    try {
      const val = el.value();
      if (typeof val === "string") pushText(val);
    } catch (e) {}
    if (charBudget <= 0) break;
    try {
      const title = el.title();
      if (typeof title === "string") pushText(title);
    } catch (e) {}
    if (charBudget <= 0) break;
    try {
      const desc = el.description();
      if (typeof desc === "string") pushText(desc);
    } catch (e) {}
  }
  return lines.join("\\n");
}
`;

function defaultExecFile(
  file: string,
  args: readonly string[],
  options: MacContextExecOptions,
): Promise<ExecFileOutput> {
  return new Promise<ExecFileOutput>((resolve, reject) => {
    NodeChildProcess.execFile(
      file,
      [...args],
      {
        timeout: options.timeout,
        maxBuffer: options.maxBuffer,
        windowsHide: true,
      },
      (error, stdout, stderr) => {
        if (error !== null) {
          reject(error);
          return;
        }
        resolve({ stdout, stderr });
      },
    );
  });
}

function stripControlCharsSingleLine(raw: string): string | undefined {
  // Replace NUL and ASCII control chars (0x00-0x1F, 0x7F) with spaces, collapse runs, trim.
  const cleaned = raw
    .replace(/[\u0000-\u001f\u007f]+/gu, " ")
    .replace(/\s+/gu, " ")
    .trim();
  return cleaned.length > 0 ? cleaned : undefined;
}

export function sanitizeAccessibilitySummary(
  raw: string,
  maxChars: number = MAX_ACCESSIBILITY_SUMMARY_CHARS,
): string | undefined {
  const withoutNuls = raw.replace(/\u0000/gu, "");
  const normalizedNewlines = withoutNuls.replace(/\r\n?/gu, "\n");
  const seen = new Set<string>();
  const lines: string[] = [];

  for (const rawLine of normalizedNewlines.split("\n")) {
    const cleanedLine = rawLine
      .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]+/gu, " ")
      .replace(/[ \t]+/gu, " ")
      .trim();
    if (cleanedLine.length === 0 || seen.has(cleanedLine)) {
      continue;
    }
    seen.add(cleanedLine);
    lines.push(cleanedLine);
  }

  if (lines.length === 0) {
    return undefined;
  }

  const joined = lines.join("\n");
  if (joined.length <= maxChars) {
    return joined;
  }
  return joined.slice(0, maxChars).trimEnd();
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function parseActiveWindowLookup(rawStdout: string): MacActiveWindowLookup | undefined {
  const trimmed = rawStdout.trim();
  if (trimmed.length === 0) {
    return undefined;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    return undefined;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    return undefined;
  }
  const root = parsed as Record<string, unknown>;
  const rawOwner = root["owner"];
  const rawWindows = root["windows"];
  if (
    typeof rawOwner !== "object" ||
    rawOwner === null ||
    Array.isArray(rawOwner) ||
    !Array.isArray(rawWindows)
  ) {
    return undefined;
  }
  const ownerRec = rawOwner as Record<string, unknown>;
  if (
    typeof ownerRec["name"] !== "string" ||
    !isFiniteNumber(ownerRec["processId"]) ||
    typeof ownerRec["bundleId"] !== "string"
  ) {
    return undefined;
  }

  const windows: MacWindowCandidate[] = [];
  for (const entry of rawWindows) {
    if (typeof entry !== "object" || entry === null || Array.isArray(entry)) {
      continue;
    }
    const winRec = entry as Record<string, unknown>;
    const rawBounds = winRec["bounds"];
    if (typeof rawBounds !== "object" || rawBounds === null || Array.isArray(rawBounds)) {
      continue;
    }
    const boundsRec = rawBounds as Record<string, unknown>;
    if (
      !isFiniteNumber(winRec["id"]) ||
      typeof winRec["title"] !== "string" ||
      !isFiniteNumber(winRec["alpha"]) ||
      !isFiniteNumber(boundsRec["x"]) ||
      !isFiniteNumber(boundsRec["y"]) ||
      !isFiniteNumber(boundsRec["width"]) ||
      !isFiniteNumber(boundsRec["height"])
    ) {
      continue;
    }
    windows.push({
      id: winRec["id"],
      title: winRec["title"],
      bounds: {
        x: boundsRec["x"],
        y: boundsRec["y"],
        width: boundsRec["width"],
        height: boundsRec["height"],
      },
      alpha: winRec["alpha"],
    });
  }

  return {
    owner: {
      name: ownerRec["name"],
      processId: ownerRec["processId"],
      bundleId: ownerRec["bundleId"],
    },
    windows,
  };
}

export function selectActiveMacWindow(
  windows: readonly MacWindowCandidate[],
): MacWindowCandidate | undefined {
  const visible = windows.filter(
    (win) => win.alpha > 0 && win.bounds.width > 0 && win.bounds.height > 0,
  );
  return visible.find((candidate, index) => {
    if (
      candidate.title === MAC_SHARING_INDICATOR_TITLE &&
      candidate.bounds.width < MAC_SHARING_INDICATOR_MAX_WIDTH &&
      candidate.bounds.height < MAC_SHARING_INDICATOR_MAX_HEIGHT
    ) {
      return false;
    }
    if (candidate.title.trim() !== "") {
      return true;
    }
    const bounds = candidate.bounds;
    return !visible.some((reference, referenceIndex) => {
      if (referenceIndex <= index) return false;
      return (
        (bounds.x === reference.bounds.x &&
          bounds.width === reference.bounds.width &&
          bounds.y <= reference.bounds.y &&
          reference.bounds.y - bounds.y <=
            reference.bounds.height * MAC_HELPER_STRIP_MAX_THICKNESS_RATIO &&
          bounds.height <= bounds.width * MAC_HELPER_STRIP_MAX_THICKNESS_RATIO &&
          bounds.height <= reference.bounds.height * MAC_HELPER_STRIP_MAX_THICKNESS_RATIO) ||
        (bounds.y === reference.bounds.y &&
          bounds.height === reference.bounds.height &&
          bounds.x <= reference.bounds.x &&
          reference.bounds.x - bounds.x <=
            reference.bounds.width * MAC_HELPER_STRIP_MAX_THICKNESS_RATIO &&
          bounds.width <= bounds.height * MAC_HELPER_STRIP_MAX_THICKNESS_RATIO &&
          bounds.width <= reference.bounds.width * MAC_HELPER_STRIP_MAX_THICKNESS_RATIO)
      );
    });
  });
}

/**
 * Reads active macOS frontmost application/window metadata and (optionally, when Accessibility
 * permission is already granted) a bounded UI text summary.
 *
 * Always fails open on errors or timeouts so image capture is never blocked.
 */
export async function readMacActiveWindowContext(
  options: { readonly includeAccessibility: boolean },
  deps: MacContextDeps = {},
): Promise<MacSnapShotContext | undefined> {
  const platform = deps.platform ?? process.platform;
  if (platform !== "darwin") {
    return undefined;
  }

  const osascriptPath = deps.osascriptPath ?? OSASCRIPT_BINARY;
  const execFile = deps.execFile ?? defaultExecFile;
  const now = deps.now ?? (() => new Date());

  let appName: string | undefined;
  let windowTitle: string | undefined;
  let bundleId: string | undefined;

  try {
    const output = await execFile(
      osascriptPath,
      ["-l", "JavaScript", "-e", MAC_ACTIVE_WINDOW_SCRIPT],
      { timeout: ACTIVE_WINDOW_TIMEOUT_MS, maxBuffer: MAC_CONTEXT_MAX_BUFFER },
    );
    const lookup = parseActiveWindowLookup(output.stdout);
    if (lookup !== undefined) {
      if (deps.selfProcessId !== undefined && lookup.owner.processId === deps.selfProcessId) {
        return undefined;
      }
      appName = stripControlCharsSingleLine(lookup.owner.name);
      bundleId = stripControlCharsSingleLine(lookup.owner.bundleId);
      const selected = selectActiveMacWindow(lookup.windows);
      if (selected !== undefined) {
        windowTitle = stripControlCharsSingleLine(selected.title);
      }
    }
  } catch {
    // Fail open: active window lookup must never throw or block capture.
  }

  let accessibilitySummary: string | undefined;
  if (options.includeAccessibility && deps.checkAccessibilityAccess !== undefined) {
    let accessibilityGranted = false;
    try {
      accessibilityGranted = Boolean(await deps.checkAccessibilityAccess());
    } catch {
      accessibilityGranted = false;
    }

    if (accessibilityGranted) {
      try {
        const axOutput = await execFile(
          osascriptPath,
          ["-l", "JavaScript", "-e", MAC_ACCESSIBILITY_SCRIPT],
          { timeout: ACCESSIBILITY_TIMEOUT_MS, maxBuffer: MAC_CONTEXT_MAX_BUFFER },
        );
        accessibilitySummary = sanitizeAccessibilitySummary(axOutput.stdout);
      } catch {
        // Fail open: accessibility summary is strictly best-effort.
      }
    }
  }

  if (
    appName === undefined &&
    windowTitle === undefined &&
    bundleId === undefined &&
    accessibilitySummary === undefined
  ) {
    return undefined;
  }

  return {
    ...(appName !== undefined ? { appName } : {}),
    ...(windowTitle !== undefined ? { windowTitle } : {}),
    ...(bundleId !== undefined ? { bundleId } : {}),
    ...(accessibilitySummary !== undefined ? { accessibilitySummary } : {}),
    capturedAt: now().toISOString(),
  };
}
