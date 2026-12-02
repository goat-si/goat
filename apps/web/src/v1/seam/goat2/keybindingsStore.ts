// Persistent keybindings store backing Settings › Shortcuts with local cache and host-backed sync.
import {
  KeybindingRule,
  type KeybindingCommand,
  type KeybindingShortcut,
  type KeybindingWhenNode,
  MAX_KEYBINDINGS_COUNT,
  ResolvedKeybindingRule,
  type ResolvedKeybindingsConfig,
  type ServerRemoveKeybindingInput,
  type ServerUpsertKeybindingInput,
} from "@goat/contracts";
import {
  DEFAULT_KEYBINDINGS,
  DEFAULT_RESOLVED_KEYBINDINGS,
  compileResolvedKeybindingRule,
  compileResolvedKeybindingsConfig,
  mergeWithDefaultKeybindings,
  parseKeybindingShortcut,
  parseKeybindingWhenExpression,
} from "@goat/shared/keybindings";
import * as Schema from "effect/Schema";
import { useSyncExternalStore } from "react";
import { isCommandPaletteOpen } from "../../commandPaletteBus";
import { resolveShortcutCommand, type ShortcutEventLike } from "../../keybindings";
import { isConfirmDialogActive } from "./confirmDialog";

export const KEYBINDINGS_STORAGE_KEY = "goat2:keybindings.v1";
export const DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH = "~/.goat2/keybindings.json";

export type KeybindingMutationResult =
  | { readonly ok: true; readonly keybindings: ResolvedKeybindingsConfig }
  | { readonly ok: false; readonly error: string };

export interface HostKeybindingsLoadResult {
  readonly rules: ReadonlyArray<KeybindingRule>;
  readonly configPath?: string | undefined;
}

export interface HostKeybindingsSaveResult {
  readonly ok: boolean;
  readonly configPath?: string | undefined;
  readonly error?: string | undefined;
}

export interface HostKeybindingsBridge {
  readonly configPath: string;
  load(): Promise<HostKeybindingsLoadResult>;
  save(rules: ReadonlyArray<KeybindingRule>): Promise<HostKeybindingsSaveResult>;
}

export interface KeybindingsHostCommandResult {
  readonly ok: boolean;
  readonly value?: unknown;
  readonly error?: {
    readonly code?: string | undefined;
    readonly message?: string | undefined;
  } | undefined;
}

export interface KeybindingsHostClientLike {
  command(body: Record<string, unknown>): Promise<KeybindingsHostCommandResult>;
  getSnapshot?: () => { readonly connection?: string | undefined } | undefined;
}

export interface CreateHostKeybindingsBridgeOptions {
  readonly configPath?: string | undefined;
  readonly dataDir?: string | undefined;
}

const UNSUPPORTED_HOST_ERROR_CODES = new Set([
  "unsupported",
  "unknown_command",
  "unimplemented",
  "not_implemented",
]);

const decodeKeybindingRuleExit = Schema.decodeUnknownExit(KeybindingRule);
const isSameResolvedKeybindingRule = Schema.toEquivalence(ResolvedKeybindingRule);

function encodeShortcut(shortcut: KeybindingShortcut): string | null {
  const modifiers: string[] = [];
  if (shortcut.modKey) modifiers.push("mod");
  if (shortcut.metaKey) modifiers.push("meta");
  if (shortcut.ctrlKey) modifiers.push("ctrl");
  if (shortcut.altKey) modifiers.push("alt");
  if (shortcut.shiftKey) modifiers.push("shift");
  if (!shortcut.key) return null;
  if (shortcut.key !== "+" && shortcut.key.includes("+")) return null;
  const key = shortcut.key === " " ? "space" : shortcut.key;
  return [...modifiers, key].join("+");
}

function encodeWhenAst(node: KeybindingWhenNode): string {
  switch (node.type) {
    case "identifier":
      return node.name;
    case "not":
      return `!(${encodeWhenAst(node.node)})`;
    case "and":
      return `(${encodeWhenAst(node.left)} && ${encodeWhenAst(node.right)})`;
    case "or":
      return `(${encodeWhenAst(node.left)} || ${encodeWhenAst(node.right)})`;
  }
}

export function keybindingRuleIdentity(rule: KeybindingRule): string {
  const shortcut = parseKeybindingShortcut(rule.key);
  const key = (shortcut && encodeShortcut(shortcut)) ?? rule.key;
  if (rule.when === undefined) return JSON.stringify([rule.command, key, null]);
  const whenAst = parseKeybindingWhenExpression(rule.when);
  return JSON.stringify([rule.command, key, whenAst ? encodeWhenAst(whenAst) : rule.when]);
}

export function isSameKeybindingRule(left: KeybindingRule, right: KeybindingRule): boolean {
  return keybindingRuleIdentity(left) === keybindingRuleIdentity(right);
}

function normalizeRuleInput(input: {
  readonly command: KeybindingCommand;
  readonly key: string;
  readonly when?: string | undefined;
}): KeybindingRule {
  const key = input.key.trim();
  const when = input.when?.trim();
  return when && when.length > 0
    ? { key, command: input.command, when }
    : { key, command: input.command };
}

function validateKeybindingRule(rule: KeybindingRule): string | null {
  if (rule.key.length === 0) {
    return "Keybinding shortcut cannot be empty.";
  }
  if (!parseKeybindingShortcut(rule.key)) {
    return `Invalid keybinding shortcut "${rule.key}".`;
  }
  if (rule.when !== undefined && !parseKeybindingWhenExpression(rule.when)) {
    return `Invalid when expression "${rule.when}".`;
  }
  if (decodeKeybindingRuleExit(rule)._tag === "Failure") {
    return "Invalid keybinding rule.";
  }
  if (compileResolvedKeybindingRule(rule) === null) {
    return "Invalid keybinding rule.";
  }
  return null;
}

function sanitizeKeybindingRules(entries: unknown): ReadonlyArray<KeybindingRule> {
  if (!Array.isArray(entries)) return [];
  const rules: KeybindingRule[] = [];
  for (const entry of entries) {
    const decoded = decodeKeybindingRuleExit(entry);
    if (decoded._tag !== "Success") continue;
    if (compileResolvedKeybindingRule(decoded.value) === null) continue;
    rules.push(decoded.value);
  }
  return rules.slice(-MAX_KEYBINDINGS_COUNT);
}

function readStoredCustomRules(): ReadonlyArray<KeybindingRule> {
  if (typeof localStorage === "undefined") return [];
  try {
    const raw = localStorage.getItem(KEYBINDINGS_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    return sanitizeKeybindingRules(parsed);
  } catch {
    return [];
  }
}

function writeStoredCustomRules(rules: ReadonlyArray<KeybindingRule>): void {
  if (typeof localStorage === "undefined") return;
  try {
    if (rules.length === 0) {
      localStorage.removeItem(KEYBINDINGS_STORAGE_KEY);
    } else {
      localStorage.setItem(KEYBINDINGS_STORAGE_KEY, JSON.stringify(rules));
    }
  } catch {
    // Blocked or full storage keeps in-memory state active for this session.
  }
}

function normalizeConfigPath(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function resolveDefaultHostConfigPath(options?: CreateHostKeybindingsBridgeOptions): string {
  const explicit = normalizeConfigPath(options?.configPath);
  if (explicit) return explicit;
  const dataDir = normalizeConfigPath(options?.dataDir);
  if (dataDir) {
    return `${dataDir.replace(/\/+$/u, "")}/keybindings.json`;
  }
  return DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH;
}

function extractHostLoadPayload(value: unknown): {
  readonly rules: ReadonlyArray<KeybindingRule> | null;
  readonly configPath: string | null;
} {
  if (Array.isArray(value)) {
    return { rules: sanitizeKeybindingRules(value), configPath: null };
  }
  if (typeof value === "object" && value !== null) {
    const record = value as Record<string, unknown>;
    const configPath = normalizeConfigPath(record.configPath ?? record.keybindingsConfigPath);
    if (Array.isArray(record.rules)) {
      return { rules: sanitizeKeybindingRules(record.rules), configPath };
    }
    if (Array.isArray(record.keybindings)) {
      return { rules: sanitizeKeybindingRules(record.keybindings), configPath };
    }
    return { rules: null, configPath };
  }
  return { rules: null, configPath: null };
}

function extractHostConfigPath(value: unknown): string | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const record = value as Record<string, unknown>;
  return normalizeConfigPath(record.configPath ?? record.keybindingsConfigPath);
}

function isHostDisconnected(hostClient: KeybindingsHostClientLike): boolean {
  const connection = hostClient.getSnapshot?.()?.connection;
  return connection === "closed";
}

/** Creates a HostKeybindingsBridge backed by a connected host client with local-cache fallback. */
export function createHostKeybindingsBridge(
  hostClient: KeybindingsHostClientLike,
  options?: CreateHostKeybindingsBridgeOptions,
): HostKeybindingsBridge {
  const configPath = resolveDefaultHostConfigPath(options);
  return {
    configPath,
    async load(): Promise<HostKeybindingsLoadResult> {
      if (isHostDisconnected(hostClient)) {
        return { rules: readStoredCustomRules(), configPath };
      }
      try {
        const result = await hostClient.command({ type: "keybindings_get" });
        if (!result.ok) {
          return { rules: readStoredCustomRules(), configPath };
        }
        const extracted = extractHostLoadPayload(result.value);
        return {
          rules: extracted.rules ?? readStoredCustomRules(),
          configPath: extracted.configPath ?? configPath,
        };
      } catch {
        return { rules: readStoredCustomRules(), configPath };
      }
    },
    async save(rules: ReadonlyArray<KeybindingRule>): Promise<HostKeybindingsSaveResult> {
      if (isHostDisconnected(hostClient)) {
        return { ok: false, configPath, error: "Host is disconnected." };
      }
      try {
        const result = await hostClient.command({ type: "keybindings_save", rules });
        if (result.ok) {
          return {
            ok: true,
            configPath: extractHostConfigPath(result.value) ?? configPath,
          };
        }
        const code = result.error?.code;
        if (code && UNSUPPORTED_HOST_ERROR_CODES.has(code)) {
          return { ok: true, configPath };
        }
        return {
          ok: false,
          configPath,
          error: result.error?.message ?? "Host did not save keybindings.",
        };
      } catch (error) {
        return {
          ok: false,
          configPath,
          error: error instanceof Error ? error.message : String(error),
        };
      }
    },
  };
}

let loaded = false;
let customRulesCache: ReadonlyArray<KeybindingRule> = [];
let resolvedCache: ResolvedKeybindingsConfig = DEFAULT_RESOLVED_KEYBINDINGS;
const listeners = new Set<(next: ResolvedKeybindingsConfig) => void>();

let activeHostBridge: HostKeybindingsBridge | null = null;
let hostBridgeGeneration = 0;
let keybindingsConfigPathCache: string | null = null;
const configPathListeners = new Set<(next: string | null) => void>();

function recomputeResolved(nextCustom: ReadonlyArray<KeybindingRule>): ResolvedKeybindingsConfig {
  customRulesCache = nextCustom;
  resolvedCache =
    nextCustom.length === 0
      ? DEFAULT_RESOLVED_KEYBINDINGS
      : mergeWithDefaultKeybindings(compileResolvedKeybindingsConfig(nextCustom));
  return resolvedCache;
}

function ensureLoaded(): void {
  if (loaded) return;
  loaded = true;
  recomputeResolved(readStoredCustomRules());
}

function emit(): void {
  const snapshot = resolvedCache;
  for (const listener of listeners) {
    listener(snapshot);
  }
}

function setKeybindingsConfigPath(next: string | null): void {
  const normalized = normalizeConfigPath(next);
  if (keybindingsConfigPathCache === normalized) return;
  keybindingsConfigPathCache = normalized;
  for (const listener of configPathListeners) {
    listener(normalized);
  }
}

if (typeof window !== "undefined") {
  window.addEventListener("storage", (event) => {
    if (event.key !== null && event.key !== KEYBINDINGS_STORAGE_KEY) return;
    loaded = true;
    recomputeResolved(readStoredCustomRules());
    emit();
  });
}

export function getCustomKeybindingRules(): ReadonlyArray<KeybindingRule> {
  ensureLoaded();
  return customRulesCache;
}

export function getResolvedKeybindings(): ResolvedKeybindingsConfig {
  ensureLoaded();
  return resolvedCache;
}

export function subscribeResolvedKeybindings(
  listener: (next: ResolvedKeybindingsConfig) => void,
): () => void {
  ensureLoaded();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** React hook returning the live merged keybindings (defaults + custom overrides). */
export function useResolvedKeybindings(): ResolvedKeybindingsConfig {
  return useSyncExternalStore(
    subscribeResolvedKeybindings,
    getResolvedKeybindings,
    getResolvedKeybindings,
  );
}

export function getKeybindingsConfigPath(): string | null {
  return keybindingsConfigPathCache;
}

export function subscribeKeybindingsConfigPath(
  listener: (next: string | null) => void,
): () => void {
  configPathListeners.add(listener);
  return () => {
    configPathListeners.delete(listener);
  };
}

/** React hook returning the active host keybindings.json path when connected, or null when local-only. */
export function useKeybindingsConfigPath(): string | null {
  return useSyncExternalStore(
    subscribeKeybindingsConfigPath,
    getKeybindingsConfigPath,
    getKeybindingsConfigPath,
  );
}

/** Synchronizes custom keybindings from the attached host bridge into the live store and local cache. */
export async function syncKeybindingsFromHost(): Promise<KeybindingMutationResult> {
  ensureLoaded();
  const bridge = activeHostBridge;
  const generation = hostBridgeGeneration;
  if (!bridge) {
    return { ok: true, keybindings: resolvedCache };
  }
  try {
    const loadedFromHost = await bridge.load();
    if (generation !== hostBridgeGeneration || activeHostBridge !== bridge) {
      return { ok: true, keybindings: resolvedCache };
    }
    const nextRules = sanitizeKeybindingRules(loadedFromHost.rules);
    setKeybindingsConfigPath(
      loadedFromHost.configPath ?? bridge.configPath ?? DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH,
    );
    writeStoredCustomRules(nextRules);
    const nextResolved = recomputeResolved(nextRules);
    emit();
    return { ok: true, keybindings: nextResolved };
  } catch (error) {
    return {
      ok: false,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

/** Attaches a host keybindings bridge, reports its real configPath, and starts an initial host sync. */
export function attachHostKeybindingsBridge(bridge: HostKeybindingsBridge): () => void {
  ensureLoaded();
  activeHostBridge = bridge;
  hostBridgeGeneration += 1;
  setKeybindingsConfigPath(bridge.configPath || DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH);
  void syncKeybindingsFromHost();
  return () => {
    if (activeHostBridge !== bridge) return;
    activeHostBridge = null;
    hostBridgeGeneration += 1;
    setKeybindingsConfigPath(null);
  };
}

function computeUpsertConfig(
  customConfig: ReadonlyArray<KeybindingRule>,
  input: ServerUpsertKeybindingInput,
): { readonly ok: true; readonly nextConfig: ReadonlyArray<KeybindingRule> } | { readonly ok: false; readonly error: string } {
  const rule = normalizeRuleInput(input);
  const validationError = validateKeybindingRule(rule);
  if (validationError !== null) {
    return { ok: false, error: validationError };
  }

  const replaceTarget = input.replace ? normalizeRuleInput(input.replace) : null;

  // A saved rule overrides every inherited default for its command, so preserve unaffected sibling
  // defaults on the first override.
  let siblingDefaults: ReadonlyArray<KeybindingRule> = [];
  if (
    (!replaceTarget ||
      (replaceTarget.command === rule.command &&
        DEFAULT_KEYBINDINGS.some((entry) => isSameKeybindingRule(entry, replaceTarget)))) &&
    !customConfig.some((entry) => entry.command === rule.command) &&
    compileResolvedKeybindingRule(rule) !== null
  ) {
    const visibleBindings = mergeWithDefaultKeybindings(
      compileResolvedKeybindingsConfig(customConfig),
    ).filter((entry) => entry.command === rule.command);
    siblingDefaults = DEFAULT_KEYBINDINGS.filter((entry) => {
      if (
        entry.command !== rule.command ||
        (replaceTarget && isSameKeybindingRule(entry, replaceTarget)) ||
        isSameKeybindingRule(entry, rule)
      ) {
        return false;
      }
      const resolved = compileResolvedKeybindingRule(entry);
      return (
        resolved !== null &&
        visibleBindings.some((binding) => isSameResolvedKeybindingRule(binding, resolved))
      );
    });
  }

  const retainedConfig = customConfig.filter(
    (entry) =>
      (!replaceTarget || !isSameKeybindingRule(entry, replaceTarget)) &&
      !isSameKeybindingRule(entry, rule),
  );

  const availableSlots = MAX_KEYBINDINGS_COUNT - 1;
  if (
    siblingDefaults.length > 0 &&
    retainedConfig.length + siblingDefaults.length > availableSlots
  ) {
    return {
      ok: false,
      error: "Not enough room to save this shortcut and its inherited shortcuts.",
    };
  }

  const nextConfig = [...siblingDefaults, ...retainedConfig, rule];
  if (nextConfig.length > MAX_KEYBINDINGS_COUNT) {
    return {
      ok: false,
      error: "keybindings config has reached the maximum number of entries",
    };
  }

  return { ok: true, nextConfig };
}

function computeRemoveConfig(
  customConfig: ReadonlyArray<KeybindingRule>,
  input: ServerRemoveKeybindingInput,
): ReadonlyArray<KeybindingRule> {
  const target = normalizeRuleInput(input);
  return customConfig.filter((entry) => !isSameKeybindingRule(entry, target));
}

function flushRulesToHostInBackground(rules: ReadonlyArray<KeybindingRule>): void {
  const bridge = activeHostBridge;
  const generation = hostBridgeGeneration;
  if (!bridge) return;
  void bridge
    .save(rules)
    .then((result) => {
      if (result.ok && result.configPath && generation === hostBridgeGeneration && activeHostBridge === bridge) {
        setKeybindingsConfigPath(result.configPath);
      }
    })
    .catch(() => undefined);
}

async function applyConfigHostBacked(
  previousConfig: ReadonlyArray<KeybindingRule>,
  nextConfig: ReadonlyArray<KeybindingRule>,
): Promise<KeybindingMutationResult> {
  const bridge = activeHostBridge;
  const generation = hostBridgeGeneration;
  writeStoredCustomRules(nextConfig);
  const nextResolved = recomputeResolved(nextConfig);
  emit();

  if (!bridge) {
    return { ok: true, keybindings: nextResolved };
  }

  try {
    const outcome = await bridge.save(nextConfig);
    if (!outcome.ok) {
      if (generation === hostBridgeGeneration) {
        writeStoredCustomRules(previousConfig);
        recomputeResolved(previousConfig);
        emit();
      }
      return {
        ok: false,
        error: outcome.error ?? "Failed to save keybindings on host.",
      };
    }
    if (outcome.configPath && generation === hostBridgeGeneration && activeHostBridge === bridge) {
      setKeybindingsConfigPath(outcome.configPath);
    }
    return { ok: true, keybindings: resolvedCache };
  } catch (error) {
    if (generation === hostBridgeGeneration) {
      writeStoredCustomRules(previousConfig);
      recomputeResolved(previousConfig);
      emit();
    }
    return {
      ok: false,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

export function upsertLocalKeybindingRule(
  input: ServerUpsertKeybindingInput,
): KeybindingMutationResult {
  ensureLoaded();
  const computed = computeUpsertConfig(customRulesCache, input);
  if (!computed.ok) {
    return computed;
  }
  writeStoredCustomRules(computed.nextConfig);
  const nextResolved = recomputeResolved(computed.nextConfig);
  emit();
  flushRulesToHostInBackground(computed.nextConfig);
  return { ok: true, keybindings: nextResolved };
}

export function removeLocalKeybindingRule(
  input: ServerRemoveKeybindingInput,
): KeybindingMutationResult {
  ensureLoaded();
  const nextConfig = computeRemoveConfig(customRulesCache, input);
  writeStoredCustomRules(nextConfig);
  const nextResolved = recomputeResolved(nextConfig);
  emit();
  flushRulesToHostInBackground(nextConfig);
  return { ok: true, keybindings: nextResolved };
}

/** Upserts a keybinding rule, syncing to the attached host bridge and rolling back on host error. */
export async function upsertKeybindingRuleHostBacked(
  input: ServerUpsertKeybindingInput,
): Promise<KeybindingMutationResult> {
  ensureLoaded();
  const previousConfig = customRulesCache;
  const computed = computeUpsertConfig(previousConfig, input);
  if (!computed.ok) {
    return computed;
  }
  return applyConfigHostBacked(previousConfig, computed.nextConfig);
}

/** Removes a keybinding rule, syncing to the attached host bridge and rolling back on host error. */
export async function removeKeybindingRuleHostBacked(
  input: ServerRemoveKeybindingInput,
): Promise<KeybindingMutationResult> {
  ensureLoaded();
  const previousConfig = customRulesCache;
  const nextConfig = computeRemoveConfig(previousConfig, input);
  return applyConfigHostBacked(previousConfig, nextConfig);
}

export function isDefaultKeybindingCommand(command: KeybindingCommand): boolean {
  const resolved = getResolvedKeybindings().filter((rule) => rule.command === command);
  const defaults = DEFAULT_RESOLVED_KEYBINDINGS.filter((rule) => rule.command === command);
  if (resolved.length !== defaults.length) return false;
  return defaults.every((expected, index) => {
    const actual = resolved[index];
    return actual !== undefined && isSameResolvedKeybindingRule(actual, expected);
  });
}

export function resolveCommandForKeyboardEvent(
  event: ShortcutEventLike,
  context: {
    readonly platform: string;
    readonly terminalFocus: boolean;
    readonly editableFocus?: boolean | undefined;
    readonly modelPickerOpen?: boolean | undefined;
  },
): KeybindingCommand | null {
  const keybindings = getResolvedKeybindings();
  const modelPickerOpen = context.modelPickerOpen ?? false;
  const match = resolveShortcutCommand(event, keybindings, {
    platform: context.platform,
    context: {
      terminalFocus: context.terminalFocus,
      ...(context.editableFocus !== undefined ? { editableFocus: context.editableFocus } : {}),
      modelPickerOpen,
    },
  });
  if (match !== null) return match;

  // Built-in thread.jump.1..9 rules carry `when: "!modelPickerOpen && isDesktop"`.
  // In GOAT 2 web mode, keep Cmd+1..9 (and any rebind of thread.jump.*) working while still honoring
  // explicit `when: "false"` unassigns and `!modelPickerOpen`.
  const desktopJumpMatch = resolveShortcutCommand(event, keybindings, {
    platform: context.platform,
    context: {
      terminalFocus: context.terminalFocus,
      ...(context.editableFocus !== undefined ? { editableFocus: context.editableFocus } : {}),
      modelPickerOpen,
      isDesktop: true,
    },
  });
  if (desktopJumpMatch !== null && String(desktopJumpMatch).startsWith("thread.jump.")) {
    return desktopJumpMatch;
  }
  return null;
}

const BLOCKING_SHORTCUT_OVERLAY_SELECTOR = [
  "[data-command-palette]",
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[data-slot="dialog-popup"]',
  '[data-slot="alert-dialog-popup"]',
  "[data-model-panel]",
].join(",");

const NON_BLOCKING_OVERLAY_ANCESTOR_SELECTOR = [
  "[hidden]",
  // A Base UI popup that is closing keeps its role while its exit animation plays, marked data-closed
  // (popupStateMapping); it no longer holds the user, so a shortcut pressed then still runs.
  "[data-closed]",
  '[data-slot="sheet-popup"]',
  '[data-slot="toast-popup"]',
  '[data-slot="toast-viewport"]',
  '[data-slot="toast-viewport-anchored"]',
].join(",");

function isNonBlockingOverlayElement(el: Element): boolean {
  if (typeof el.hasAttribute === "function" && el.hasAttribute("hidden")) return true;
  if (
    typeof el.matches === "function" &&
    el.matches('[data-slot="sheet-popup"], [data-slot="toast-popup"]')
  ) {
    return true;
  }
  if (
    typeof el.closest === "function" &&
    el.closest(NON_BLOCKING_OVERLAY_ANCESTOR_SELECTOR) !== null
  ) {
    return true;
  }
  return false;
}

/** True while ConfirmDialog, Command Palette, Model Picker, or any visible modal/dialog overlay owns keyboard input.
 * Excludes hidden/keepMounted nodes, RightPanelSheet ([data-slot="sheet-popup"]), and Base UI toast notifications. */
export function hasBlockingShortcutOverlay(
  doc?: (Pick<Document, "querySelector"> & Partial<Pick<Document, "querySelectorAll">>) | null,
): boolean {
  if (isConfirmDialogActive() || isCommandPaletteOpen()) return true;
  const root = doc ?? (typeof document !== "undefined" ? document : null);
  if (!root) return false;
  if (typeof root.querySelectorAll === "function") {
    const candidates = root.querySelectorAll(BLOCKING_SHORTCUT_OVERLAY_SELECTOR);
    for (const el of candidates) {
      if (!isNonBlockingOverlayElement(el)) return true;
    }
    return false;
  }
  const match = root.querySelector?.(BLOCKING_SHORTCUT_OVERLAY_SELECTOR);
  return match ? !isNonBlockingOverlayElement(match) : false;
}

export function __resetKeybindingsForTests(): void {
  activeHostBridge = null;
  hostBridgeGeneration += 1;
  setKeybindingsConfigPath(null);
  loaded = true;
  if (typeof localStorage !== "undefined") {
    try {
      localStorage.removeItem(KEYBINDINGS_STORAGE_KEY);
    } catch {
      // ignore
    }
  }
  recomputeResolved([]);
  emit();
}
