import { mkdirSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";

export type DesktopSnapShotCaptureMode = "interactive" | "window";

export interface DesktopSnapShotSettings {
  readonly enabled: boolean;
  readonly shortcut: string;
  readonly includeAccessibility: boolean;
  readonly defaultMode: DesktopSnapShotCaptureMode;
  readonly playSound: boolean;
}

export interface DesktopSnapShotSettingsPatch {
  readonly enabled?: boolean;
  readonly shortcut?: string;
  readonly includeAccessibility?: boolean;
  readonly defaultMode?: DesktopSnapShotCaptureMode;
  readonly playSound?: boolean;
}

export const DEFAULT_SNAPSHOT_SHORTCUT = "CommandOrControl+Shift+2";

export const DEFAULT_SNAPSHOT_SETTINGS: DesktopSnapShotSettings = Object.freeze({
  enabled: false,
  shortcut: DEFAULT_SNAPSHOT_SHORTCUT,
  includeAccessibility: true,
  defaultMode: "interactive",
  playSound: true,
});

const MAX_SHORTCUT_LENGTH = 64;
const ALREADY_REGISTERED_ERROR = "Shortcut is already registered by another feature or application.";

type CanonicalModifier = "CommandOrControl" | "Command" | "Control" | "Alt" | "Shift" | "Super";

const MODIFIER_ORDER: readonly CanonicalModifier[] = [
  "CommandOrControl", "Command", "Control", "Alt", "Shift", "Super",
];

const MODIFIER_ALIASES: ReadonlyMap<string, CanonicalModifier> = new Map([
  ["commandorcontrol", "CommandOrControl"],
  ["cmdorctrl", "CommandOrControl"],
  ["command", "Command"],
  ["cmd", "Command"],
  ["control", "Control"],
  ["ctrl", "Control"],
  ["alt", "Alt"],
  ["option", "Alt"],
  ["shift", "Shift"],
  ["super", "Super"],
  ["meta", "Super"],
]);

const NAMED_KEYS: ReadonlyMap<string, string> = new Map([
  ["space", "Space"], ["tab", "Tab"], ["enter", "Enter"], ["return", "Return"],
  ["backspace", "Backspace"], ["delete", "Delete"], ["insert", "Insert"],
  ["home", "Home"], ["end", "End"], ["pageup", "PageUp"], ["pagedown", "PageDown"],
  ["up", "Up"], ["down", "Down"], ["left", "Left"], ["right", "Right"],
  ["plus", "Plus"], ["minus", "Minus"], ["printscreen", "PrintScreen"],
]);

const PUNCTUATION_KEYS: ReadonlySet<string> = new Set([
  "`", "-", "=", "[", "]", "\\", ";", "'", ",", ".", "/",
]);

const RESERVED_PRIMARY_KEYS: ReadonlySet<string> = new Set([
  "C", "V", "X", "A", "Z", "Q", "W", "S", "F", "N", "T", "P", "O", "R", ",",
]);

const RESERVED_COMMAND_SYSTEM_KEYS: ReadonlySet<string> = new Set([
  "H", "M", "`", "Space", "Tab",
]);

const RESERVED_MAC_SCREENSHOT_KEYS: ReadonlySet<string> = new Set(["3", "4", "5"]);

const ALLOWED_SETTINGS_PATCH_KEYS: ReadonlySet<string> = new Set([
  "enabled", "shortcut", "includeAccessibility", "defaultMode", "playSound",
]);

function normalizeKeyToken(
  rawToken: string,
): { readonly kind: "escape" } | { readonly kind: "key"; readonly key: string; readonly typingConflictWithShift: boolean } | null {
  const lower = rawToken.toLowerCase();
  if (lower === "esc" || lower === "escape") return { kind: "escape" };
  if (/^[a-z]$/u.test(lower)) return { kind: "key", key: lower.toUpperCase(), typingConflictWithShift: true };
  if (/^[0-9]$/u.test(rawToken)) return { kind: "key", key: rawToken, typingConflictWithShift: true };
  const fnMatch = /^f([1-9]|1[0-9]|2[0-4])$/u.exec(lower);
  if (fnMatch !== null) return { kind: "key", key: `F${fnMatch[1]}`, typingConflictWithShift: false };
  const named = NAMED_KEYS.get(lower);
  if (named !== undefined) return { kind: "key", key: named, typingConflictWithShift: false };
  if (PUNCTUATION_KEYS.has(rawToken)) return { kind: "key", key: rawToken, typingConflictWithShift: true };
  return null;
}

export type SnapShotShortcutValidation =
  | { readonly ok: true; readonly accelerator: string }
  | { readonly ok: false; readonly message: string };

export function validateSnapShotShortcut(raw: unknown): SnapShotShortcutValidation {
  if (typeof raw !== "string") return { ok: false, message: "Shortcut must be a string." };
  if (/[\u0000-\u001f\u007f]/u.test(raw)) return { ok: false, message: "Shortcut must not contain control characters." };
  const trimmed = raw.trim();
  if (trimmed.length === 0) return { ok: false, message: "Shortcut cannot be empty." };
  if (trimmed.length > MAX_SHORTCUT_LENGTH) {
    return { ok: false, message: `Shortcut must be at most ${MAX_SHORTCUT_LENGTH} characters.` };
  }

  const seenModifiers = new Set<CanonicalModifier>();
  let keyInfo: { readonly key: string; readonly typingConflictWithShift: boolean } | null = null;

  for (const part of trimmed.split("+")) {
    const token = part.trim();
    if (token.length === 0) return { ok: false, message: "Shortcut contains an empty key segment." };
    const modifier = MODIFIER_ALIASES.get(token.toLowerCase());
    if (modifier !== undefined) {
      if (seenModifiers.has(modifier)) return { ok: false, message: `Duplicate modifier in shortcut: ${modifier}.` };
      seenModifiers.add(modifier);
      continue;
    }
    const parsedKey = normalizeKeyToken(token);
    if (parsedKey === null) return { ok: false, message: `Unsupported shortcut key: ${token}.` };
    if (parsedKey.kind === "escape") {
      return {
        ok: false,
        message: "Escape is reserved for stopping Computer Use and cannot be used as a SnapShot shortcut.",
      };
    }
    if (keyInfo !== null) return { ok: false, message: "Shortcut must contain exactly one non-modifier key." };
    keyInfo = parsedKey;
  }

  if (keyInfo === null) return { ok: false, message: "Shortcut must include a key in addition to modifiers." };
  if (seenModifiers.size === 0) return { ok: false, message: "Shortcut must include at least one modifier key." };

  const orderedModifiers = MODIFIER_ORDER.filter((mod) => seenModifiers.has(mod));
  const accelerator = `${orderedModifiers.join("+")}+${keyInfo.key}`;

  if (orderedModifiers.length === 1 && orderedModifiers[0] === "Shift" && keyInfo.typingConflictWithShift) {
    return {
      ok: false,
      message: `Shortcut "${accelerator}" conflicts with normal typing. Add Command, Control, or Alt.`,
    };
  }

  if (orderedModifiers.length === 1) {
    const onlyMod = orderedModifiers[0];
    if (
      (onlyMod === "CommandOrControl" || onlyMod === "Command" || onlyMod === "Control" || onlyMod === "Super") &&
      RESERVED_PRIMARY_KEYS.has(keyInfo.key)
    ) {
      return { ok: false, message: `Shortcut "${accelerator}" is reserved for standard system or app commands.` };
    }
    if (
      (onlyMod === "CommandOrControl" || onlyMod === "Command" || onlyMod === "Super") &&
      RESERVED_COMMAND_SYSTEM_KEYS.has(keyInfo.key)
    ) {
      return { ok: false, message: `Shortcut "${accelerator}" is reserved by the operating system.` };
    }
    if (onlyMod === "Control" && keyInfo.key === "Space") {
      return { ok: false, message: `Shortcut "${accelerator}" is reserved by the operating system.` };
    }
    if (onlyMod === "Alt" && keyInfo.key === "Tab") {
      return { ok: false, message: `Shortcut "${accelerator}" is reserved by the operating system.` };
    }
    if (onlyMod === "Super" && keyInfo.key === "L") {
      return { ok: false, message: `Shortcut "${accelerator}" is reserved by the operating system.` };
    }
  }

  const hasCommandLike =
    seenModifiers.has("CommandOrControl") || seenModifiers.has("Command") || seenModifiers.has("Super");

  if (orderedModifiers.length === 2 && hasCommandLike && seenModifiers.has("Shift") && keyInfo.key === "Q") {
    return { ok: false, message: `Shortcut "${accelerator}" is reserved by macOS for logging out.` };
  }

  if (orderedModifiers.length === 2 && hasCommandLike && seenModifiers.has("Control") && keyInfo.key === "Q") {
    return { ok: false, message: `Shortcut "${accelerator}" is reserved by macOS for locking the screen.` };
  }

  if (
    hasCommandLike &&
    seenModifiers.has("Shift") &&
    !seenModifiers.has("Alt") &&
    (orderedModifiers.length === 2 || (orderedModifiers.length === 3 && seenModifiers.has("Control"))) &&
    RESERVED_MAC_SCREENSHOT_KEYS.has(keyInfo.key)
  ) {
    return { ok: false, message: `Shortcut "${accelerator}" conflicts with macOS built-in screenshot shortcuts.` };
  }

  return { ok: true, accelerator };
}

export function isDesktopSnapShotCaptureMode(value: unknown): value is DesktopSnapShotCaptureMode {
  return value === "interactive" || value === "window";
}

export function parseSnapShotSettingsPatch(
  raw: unknown,
): { readonly ok: true; readonly patch: DesktopSnapShotSettingsPatch } | { readonly ok: false; readonly message: string } {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return { ok: false, message: "SnapShot settings patch must be an object." };
  }
  const record = raw as Record<string, unknown>;
  for (const key of Object.keys(record)) {
    if (!ALLOWED_SETTINGS_PATCH_KEYS.has(key)) return { ok: false, message: `Unexpected SnapShot setting: ${key}.` };
  }
  const enabled = record["enabled"];
  if (enabled !== undefined && typeof enabled !== "boolean") return { ok: false, message: "enabled must be a boolean." };
  const includeAccessibility = record["includeAccessibility"];
  if (includeAccessibility !== undefined && typeof includeAccessibility !== "boolean") {
    return { ok: false, message: "includeAccessibility must be a boolean." };
  }
  const playSound = record["playSound"];
  if (playSound !== undefined && typeof playSound !== "boolean") return { ok: false, message: "playSound must be a boolean." };
  const defaultMode = record["defaultMode"];
  if (defaultMode !== undefined && !isDesktopSnapShotCaptureMode(defaultMode)) {
    return { ok: false, message: "defaultMode must be interactive or window." };
  }
  const rawShortcut = record["shortcut"];
  let normalizedShortcut: string | undefined;
  if (rawShortcut !== undefined) {
    const validation = validateSnapShotShortcut(rawShortcut);
    if (!validation.ok) return { ok: false, message: validation.message };
    normalizedShortcut = validation.accelerator;
  }
  return {
    ok: true,
    patch: {
      ...(enabled !== undefined ? { enabled } : {}),
      ...(normalizedShortcut !== undefined ? { shortcut: normalizedShortcut } : {}),
      ...(includeAccessibility !== undefined ? { includeAccessibility } : {}),
      ...(defaultMode !== undefined ? { defaultMode } : {}),
      ...(playSound !== undefined ? { playSound } : {}),
    },
  };
}

export function readSnapShotSettings(filePath: string): DesktopSnapShotSettings {
  try {
    const parsed: unknown = JSON.parse(readFileSync(filePath, "utf8"));
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return { ...DEFAULT_SNAPSHOT_SETTINGS };
    const record = parsed as Record<string, unknown>;
    const validatedShortcut = validateSnapShotShortcut(record["shortcut"]);
    return {
      enabled: typeof record["enabled"] === "boolean" ? record["enabled"] : DEFAULT_SNAPSHOT_SETTINGS.enabled,
      shortcut: validatedShortcut.ok ? validatedShortcut.accelerator : DEFAULT_SNAPSHOT_SETTINGS.shortcut,
      includeAccessibility:
        typeof record["includeAccessibility"] === "boolean"
          ? record["includeAccessibility"]
          : DEFAULT_SNAPSHOT_SETTINGS.includeAccessibility,
      defaultMode: isDesktopSnapShotCaptureMode(record["defaultMode"])
        ? record["defaultMode"]
        : DEFAULT_SNAPSHOT_SETTINGS.defaultMode,
      playSound: typeof record["playSound"] === "boolean" ? record["playSound"] : DEFAULT_SNAPSHOT_SETTINGS.playSound,
    };
  } catch {
    return { ...DEFAULT_SNAPSHOT_SETTINGS };
  }
}

export function writeSnapShotSettings(filePath: string, settings: DesktopSnapShotSettings): void {
  mkdirSync(dirname(filePath), { recursive: true });
  const tempPath = `${filePath}.${process.pid}.tmp`;
  try {
    writeFileSync(tempPath, `${JSON.stringify(settings, null, 2)}\n`, "utf8");
    renameSync(tempPath, filePath);
  } catch (error) {
    try {
      unlinkSync(tempPath);
    } catch {
      // Best-effort cleanup of temp file.
    }
    throw error;
  }
}

export interface GlobalShortcutApi {
  register(accelerator: string, callback: () => void): boolean;
  unregister(accelerator: string): void;
  isRegistered(accelerator: string): boolean;
}

export interface SnapShotShortcutSyncResult {
  readonly registered: boolean;
  readonly error: string | null;
}

export interface SnapShotShortcutManagerOptions {
  readonly globalShortcut: GlobalShortcutApi;
  readonly onTrigger: () => void;
  readonly log?: (line: string) => void;
}

export class SnapShotShortcutManager {
  readonly #globalShortcut: GlobalShortcutApi;
  readonly #onTrigger: () => void;
  readonly #log: ((line: string) => void) | undefined;
  #registeredAccelerator: string | null = null;
  #lastError: string | null = null;
  #disposed = false;

  constructor(options: SnapShotShortcutManagerOptions) {
    this.#globalShortcut = options.globalShortcut;
    this.#onTrigger = options.onTrigger;
    this.#log = options.log;
  }

  get registeredAccelerator(): string | null {
    return this.#registeredAccelerator;
  }

  getStatus(): SnapShotShortcutSyncResult {
    return { registered: this.#registeredAccelerator !== null, error: this.#lastError };
  }

  #unregisterOwned(): void {
    const owned = this.#registeredAccelerator;
    if (owned === null) return;
    this.#registeredAccelerator = null;
    try {
      this.#globalShortcut.unregister(owned);
    } catch (error) {
      this.#log?.(`snapshot: failed to unregister shortcut ${owned}: ${String(error)}`);
    }
  }

  sync(settings: Pick<DesktopSnapShotSettings, "enabled" | "shortcut">): SnapShotShortcutSyncResult {
    if (this.#disposed) return { registered: false, error: null };
    if (!settings.enabled) {
      this.#unregisterOwned();
      this.#lastError = null;
      return { registered: false, error: null };
    }

    const validation = validateSnapShotShortcut(settings.shortcut);
    if (!validation.ok) {
      this.#unregisterOwned();
      this.#lastError = validation.message;
      return { registered: false, error: validation.message };
    }

    const target = validation.accelerator;
    if (this.#registeredAccelerator === target) {
      try {
        if (this.#globalShortcut.isRegistered(target)) {
          this.#lastError = null;
          return { registered: true, error: null };
        }
      } catch {
        // Fall through to re-register.
      }
      this.#registeredAccelerator = null;
    }

    let conflict = false;
    if (target !== this.#registeredAccelerator) {
      try {
        conflict = this.#globalShortcut.isRegistered(target);
      } catch {
        conflict = false;
      }
    }

    if (this.#registeredAccelerator !== null && this.#registeredAccelerator !== target) {
      this.#unregisterOwned();
    }

    if (conflict) {
      this.#lastError = ALREADY_REGISTERED_ERROR;
      return { registered: false, error: ALREADY_REGISTERED_ERROR };
    }

    try {
      const ok = this.#globalShortcut.register(target, () => {
        this.#onTrigger();
      });
      if (ok) {
        this.#registeredAccelerator = target;
        this.#lastError = null;
        return { registered: true, error: null };
      }
      this.#registeredAccelerator = null;
      this.#lastError = "Could not register shortcut. It may be in use by another application.";
      return { registered: false, error: this.#lastError };
    } catch (error) {
      this.#registeredAccelerator = null;
      this.#lastError = `Failed to register shortcut: ${error instanceof Error ? error.message : String(error)}`;
      return { registered: false, error: this.#lastError };
    }
  }

  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    this.#unregisterOwned();
    this.#lastError = null;
  }
}
