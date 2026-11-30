// GOAT 2 seam (W6-W4): Local persistent keybindings store backing verbatim lifted Settings › Shortcuts
// (KeybindingsSettingsPanel @916b5ccc1b2). Mirrors GOAT 1 apps/server/src/keybindings.ts (L103-193, L689-766)
// upsert/remove/sibling-default semantics, persisted in localStorage ("goat2:keybindings.v1") until the Rust host
// exposes a host-backed keybindings.json RPC.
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
import { resolveShortcutCommand, type ShortcutEventLike } from "../../keybindings";

export const KEYBINDINGS_STORAGE_KEY = "goat2:keybindings.v1";

export type KeybindingMutationResult =
  | { readonly ok: true; readonly keybindings: ResolvedKeybindingsConfig }
  | { readonly ok: false; readonly error: string };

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

function readStoredCustomRules(): ReadonlyArray<KeybindingRule> {
  if (typeof localStorage === "undefined") return [];
  try {
    const raw = localStorage.getItem(KEYBINDINGS_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const rules: KeybindingRule[] = [];
    for (const entry of parsed) {
      const decoded = decodeKeybindingRuleExit(entry);
      if (decoded._tag !== "Success") continue;
      if (compileResolvedKeybindingRule(decoded.value) === null) continue;
      rules.push(decoded.value);
    }
    return rules.slice(-MAX_KEYBINDINGS_COUNT);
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

let loaded = false;
let customRulesCache: ReadonlyArray<KeybindingRule> = [];
let resolvedCache: ResolvedKeybindingsConfig = DEFAULT_RESOLVED_KEYBINDINGS;
const listeners = new Set<(next: ResolvedKeybindingsConfig) => void>();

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

export function upsertLocalKeybindingRule(
  input: ServerUpsertKeybindingInput,
): KeybindingMutationResult {
  ensureLoaded();
  const rule = normalizeRuleInput(input);
  const validationError = validateKeybindingRule(rule);
  if (validationError !== null) {
    return { ok: false, error: validationError };
  }

  const replaceTarget = input.replace ? normalizeRuleInput(input.replace) : null;
  const customConfig = customRulesCache;

  // Port of GOAT 1 apps/server/src/keybindings.ts (L706-731): a saved rule overrides every
  // inherited default for its command, so preserve unaffected sibling defaults on the first override.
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

  writeStoredCustomRules(nextConfig);
  const nextResolved = recomputeResolved(nextConfig);
  emit();
  return { ok: true, keybindings: nextResolved };
}

export function removeLocalKeybindingRule(
  input: ServerRemoveKeybindingInput,
): KeybindingMutationResult {
  ensureLoaded();
  const target = normalizeRuleInput(input);
  const nextConfig = customRulesCache.filter((entry) => !isSameKeybindingRule(entry, target));
  writeStoredCustomRules(nextConfig);
  const nextResolved = recomputeResolved(nextConfig);
  emit();
  return { ok: true, keybindings: nextResolved };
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
  },
): KeybindingCommand | null {
  const keybindings = getResolvedKeybindings();
  const match = resolveShortcutCommand(event, keybindings, {
    platform: context.platform,
    context: {
      terminalFocus: context.terminalFocus,
      ...(context.editableFocus !== undefined ? { editableFocus: context.editableFocus } : {}),
      modelPickerOpen: false,
    },
  });
  if (match !== null) return match;

  // Built-in thread.jump.1..9 rules carry `when: "!modelPickerOpen && isDesktop"`.
  // In GOAT 2 web mode, keep Cmd+1..9 (and any rebind of thread.jump.*) working while still honoring
  // explicit `when: "false"` unassigns.
  const desktopJumpMatch = resolveShortcutCommand(event, keybindings, {
    platform: context.platform,
    context: {
      terminalFocus: context.terminalFocus,
      ...(context.editableFocus !== undefined ? { editableFocus: context.editableFocus } : {}),
      modelPickerOpen: false,
      isDesktop: true,
    },
  });
  if (desktopJumpMatch !== null && String(desktopJumpMatch).startsWith("thread.jump.")) {
    return desktopJumpMatch;
  }
  return null;
}

export function __resetKeybindingsForTests(): void {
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
