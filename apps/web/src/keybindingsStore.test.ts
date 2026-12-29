// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MAX_KEYBINDINGS_COUNT, type KeybindingCommand } from "@goat2/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";
import { resolveDailyShortcut, type DailyShortcutContext, type DailyShortcutLookup } from "./ui-state/shortcuts.ts";
import {
  DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH,
  KEYBINDINGS_STORAGE_KEY,
  __resetKeybindingsForTests,
  attachHostKeybindingsBridge,
  createHostKeybindingsBridge,
  getCustomKeybindingRules,
  getKeybindingsConfigPath,
  getResolvedKeybindings,
  isDefaultKeybindingCommand,
  removeKeybindingRuleHostBacked,
  removeLocalKeybindingRule,
  resolveCommandForKeyboardEvent,
  subscribeKeybindingsConfigPath,
  subscribeResolvedKeybindings,
  syncKeybindingsFromHost,
  upsertKeybindingRuleHostBacked,
  upsertLocalKeybindingRule,
  type HostKeybindingsBridge,
  unmodifiedKeybindingCommands,
} from "./keybindingsStore.ts";

const reset = () => {
  localStorage.clear();
  __resetKeybindingsForTests();
};
beforeEach(reset);
afterEach(reset);

type KeyMods = Partial<{ metaKey: boolean; ctrlKey: boolean; altKey: boolean; shiftKey: boolean }>;
const keyEvent = (key: string, code: string, mods: KeyMods = {}) => ({
  key,
  code,
  metaKey: false,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  ...mods,
});
const resolveMac = (
  key: string,
  code: string,
  mods: KeyMods = {},
  ctx: Partial<{ terminalFocus: boolean; editableFocus: boolean }> = {},
) => resolveCommandForKeyboardEvent(keyEvent(key, code, mods), { platform: "MacIntel", terminalFocus: false, ...ctx });

const HOST_PATH = "/Users/dev/.goat2/keybindings.json";
const makeBridge = (overrides: Partial<HostKeybindingsBridge> = {}): HostKeybindingsBridge => ({
  configPath: DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH,
  load: vi.fn(async () => ({ rules: [] })),
  save: vi.fn(async () => ({ ok: true })),
  ...overrides,
});

describe("keybindingsStore", () => {
  it("indexes the rules without Cmd, Ctrl or Alt by key and rebuilds the index when the keybindings change", () => {
    const plain = (key: string, code: string, shiftKey = false) =>
      unmodifiedKeybindingCommands(keyEvent(key, code, { shiftKey }));
    expect(plain("a", "KeyA")).toEqual([]);
    expect(plain("ㅁ", "KeyA")).toEqual([]);
    expect(plain("c", "KeyC")).toEqual(["usage.cost"]);
    // Shift is not part of the index (superset): resolver still decides between F6 and Shift+F6.
    expect(plain("F6", "F6")).toEqual(["workspace.focusNext", "workspace.focusPrevious"]);
    expect(plain("F6", "F6", true)).toEqual(["workspace.focusNext", "workspace.focusPrevious"]);
    expect(upsertLocalKeybindingRule({ command: "settings.open", key: "g" }).ok).toBe(true);
    expect(plain("g", "KeyG")).toEqual(["settings.open"]);
    expect(plain("ㅎ", "KeyG"), "the physical key matches under the Korean layout too").toEqual(["settings.open"]);
    removeLocalKeybindingRule({ command: "settings.open", key: "g" });
    expect(plain("g", "KeyG")).toEqual([]);
  });

  it("matches macOS Option+R in an editable field", () => {
    expect(resolveMac("®", "KeyR", { altKey: true }, { editableFocus: true })).toBe("thread.rename");
  });

  it("returns DEFAULT_RESOLVED_KEYBINDINGS when no custom rules exist", () => {
    expect(getResolvedKeybindings()).toEqual(DEFAULT_RESOLVED_KEYBINDINGS);
    expect(getCustomKeybindingRules()).toEqual([]);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(true);
    expect(isDefaultKeybindingCommand("rightPanel.toggle")).toBe(true);
  });

  it("upserts a custom shortcut, updates resolved bindings, notifies subscribers, and persists to localStorage", () => {
    const listener = vi.fn();
    const unsub = subscribeResolvedKeybindings(listener);
    const res = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+shift+s",
      replace: { command: "sidebar.toggle", key: "mod+b" },
    });
    expect(res.ok).toBe(true);
    expect(listener).toHaveBeenCalledTimes(1);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(false);
    expect(resolveMac("b", "KeyB", { metaKey: true })).toBeNull();
    expect(resolveMac("s", "KeyS", { metaKey: true, shiftKey: true })).toBe("sidebar.toggle");
    expect(JSON.parse(localStorage.getItem(KEYBINDINGS_STORAGE_KEY) ?? "[]")).toEqual([
      { key: "mod+shift+s", command: "sidebar.toggle" },
    ]);
    unsub();
  });

  it("preserves sibling defaults on first override of a multi-default command (chat.new)", () => {
    const res = upsertLocalKeybindingRule({
      command: "chat.new",
      key: "mod+alt+n",
      when: "!terminalFocus",
      replace: { command: "chat.new", key: "mod+n", when: "!terminalFocus" },
    });
    expect(res.ok).toBe(true);

    const chatNewBindings = getResolvedKeybindings().filter((b) => b.command === "chat.new");
    expect(chatNewBindings).toHaveLength(2);
    expect(chatNewBindings.some((b) => b.shortcut.key === "o" && b.shortcut.shiftKey && b.shortcut.modKey)).toBe(true);
    expect(chatNewBindings.some((b) => b.shortcut.key === "n" && b.shortcut.altKey && b.shortcut.modKey)).toBe(true);
    expect(resolveMac("o", "KeyO", { metaKey: true, shiftKey: true })).toBe("chat.new");
    expect(resolveMac("n", "KeyN", { metaKey: true })).toBeNull();
  });

  it("supports edit/replace without leaving stale entries, unassign with when: 'false', and reset/remove", () => {
    expect(
      upsertLocalKeybindingRule({
        command: "sidebar.toggle",
        key: "mod+b",
        when: "false",
        replace: { command: "sidebar.toggle", key: "mod+b" },
      }).ok,
    ).toBe(true);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(false);
    expect(resolveMac("b", "KeyB", { metaKey: true })).toBeNull();

    expect(
      upsertLocalKeybindingRule({
        command: "sidebar.toggle",
        key: "mod+alt+s",
        replace: { command: "sidebar.toggle", key: "mod+b", when: "false" },
      }).ok,
    ).toBe(true);
    expect(getCustomKeybindingRules()).toEqual([{ key: "mod+alt+s", command: "sidebar.toggle" }]);

    expect(
      upsertLocalKeybindingRule({
        command: "sidebar.toggle",
        key: "mod+b",
        replace: { command: "sidebar.toggle", key: "mod+alt+s" },
      }).ok,
    ).toBe(true);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(true);

    expect(removeLocalKeybindingRule({ command: "sidebar.toggle", key: "mod+b" }).ok).toBe(true);
    expect(getCustomKeybindingRules()).toEqual([]);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(true);
    expect(localStorage.getItem(KEYBINDINGS_STORAGE_KEY)).toBeNull();
  });

  it("rejects invalid keybinding rules with clear error messages without mutating state", () => {
    const cases: Array<{ key: string; when?: string; match: RegExp }> = [
      { key: "   ", match: /empty/i },
      { key: "mod+ctrl+", match: /invalid keybinding/i },
      { key: "mod+shift+s", when: "terminalFocus && (", match: /invalid when expression/i },
    ];
    for (const { key, when, match } of cases) {
      const res = upsertLocalKeybindingRule({ command: "sidebar.toggle", key, ...(when ? { when } : {}) });
      expect(res.ok).toBe(false);
      if (!res.ok) expect(res.error).toMatch(match);
    }
    expect(getCustomKeybindingRules()).toEqual([]);
  });

  it("enforces MAX_KEYBINDINGS_COUNT guard", () => {
    for (let i = 0; i < MAX_KEYBINDINGS_COUNT; i += 1) {
      const r = upsertLocalKeybindingRule({
        command: `script.s${i}.run` as KeybindingCommand,
        key: `alt+f${(i % 12) + 1}`,
        when: `cond${i}`,
      });
      expect(r.ok).toBe(true);
    }
    expect(getCustomKeybindingRules()).toHaveLength(MAX_KEYBINDINGS_COUNT);

    const overflow = upsertLocalKeybindingRule({ command: "sidebar.toggle", key: "mod+shift+z" });
    expect(overflow.ok).toBe(false);
    if (!overflow.ok) expect(overflow.error).toMatch(/maximum number of entries/i);
  });

  it("round-trips persisted rules through localStorage and skips malformed entries", () => {
    localStorage.setItem(
      KEYBINDINGS_STORAGE_KEY,
      JSON.stringify([
        { command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" },
        { command: "not.a.real.command", key: "mod+x" },
        { command: "sidebar.toggle", key: "mod+" },
        "garbage",
      ]),
    );
    window.dispatchEvent(new StorageEvent("storage", { key: KEYBINDINGS_STORAGE_KEY }));
    expect(getCustomKeybindingRules()).toEqual([{ command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" }]);
    expect(resolveMac("d", "KeyD", { metaKey: true, shiftKey: true })).toBe("diff.toggle");
  });

  it("integrates live with resolveDailyShortcut for rebinds, unassigns, and Cmd+\\ fallback", () => {
    const ctx: DailyShortcutContext = {
      platform: "MacIntel",
      inTerminal: false,
      inEditable: false,
      inNonComposerInput: false,
      inContentEditable: false,
      inSideChat: false,
      inKeybindingCapture: false,
      hasOverlay: false,
      canStopTurn: false,
    };
    const lookup: DailyShortcutLookup = {
      resolveCommand: (event, context) =>
        resolveCommandForKeyboardEvent(
          {
            key: event.key,
            metaKey: event.metaKey,
            ctrlKey: event.ctrlKey,
            altKey: event.altKey,
            shiftKey: event.shiftKey,
            ...(event.code !== undefined ? { code: event.code } : {}),
          },
          context,
        ),
      isDefaultCommandBinding: (command) => isDefaultKeybindingCommand(command as KeybindingCommand),
    };
    const resolve = (key: string, code: string, mods: KeyMods = {}) =>
      resolveDailyShortcut(keyEvent(key, code, mods), ctx, lookup);

    expect(resolve("\\", "Backslash", { metaKey: true })).toEqual({ type: "toggle_right_panel" });
    expect(
      upsertLocalKeybindingRule({
        command: "rightPanel.toggle",
        key: "mod+shift+r",
        replace: { command: "rightPanel.toggle", key: "mod+alt+b" },
      }).ok,
    ).toBe(true);
    expect(resolve("\\", "Backslash", { metaKey: true })).toBeNull();
    expect(resolve("r", "KeyR", { metaKey: true, shiftKey: true })).toEqual({ type: "toggle_right_panel" });

    expect(resolve("1", "Digit1", { metaKey: true })).toEqual({ type: "jump_slot", index: 0 });
    expect(
      upsertLocalKeybindingRule({
        command: "thread.jump.1",
        key: "mod+1",
        when: "false",
        replace: { command: "thread.jump.1", key: "mod+1", when: "!modelPickerOpen && isDesktop" },
      }).ok,
    ).toBe(true);
    expect(resolve("1", "Digit1", { metaKey: true })).toBeNull();
  });

  it("reports real host keybindingsConfigPath when attached, syncs rules from host, and falls back to null on detach", async () => {
    expect(getKeybindingsConfigPath()).toBeNull();
    const pathChanges: Array<string | null> = [];
    const unsubPath = subscribeKeybindingsConfigPath((next) => pathChanges.push(next));

    const hostRules = [{ command: "sidebar.toggle" as KeybindingCommand, key: "mod+shift+k" }];
    const savedBatches: Array<ReadonlyArray<{ readonly command: string; readonly key: string }>> = [];
    const bridge = makeBridge({
      load: vi.fn(async () => ({ rules: hostRules, configPath: HOST_PATH })),
      save: vi.fn(async (rules) => {
        savedBatches.push(rules);
        return { ok: true, configPath: HOST_PATH };
      }),
    });

    const detach = attachHostKeybindingsBridge(bridge);
    expect(getKeybindingsConfigPath()).toBe(DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH);

    await syncKeybindingsFromHost();
    expect(getKeybindingsConfigPath()).toBe(HOST_PATH);
    expect(getCustomKeybindingRules()).toEqual(hostRules);
    expect(JSON.parse(localStorage.getItem(KEYBINDINGS_STORAGE_KEY) ?? "[]")).toEqual(hostRules);

    const localRes = upsertLocalKeybindingRule({
      command: "diff.toggle",
      key: "mod+shift+d",
      when: "!terminalFocus",
      replace: { command: "diff.toggle", key: "mod+d", when: "!terminalFocus" },
    });
    expect(localRes.ok).toBe(true);
    await Promise.resolve();
    expect(savedBatches.at(-1)).toEqual([
      { command: "sidebar.toggle", key: "mod+shift+k" },
      { command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" },
    ]);

    detach();
    expect(getKeybindingsConfigPath()).toBeNull();
    expect(pathChanges).toEqual([DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH, HOST_PATH, null]);

    const offlineSave = await upsertKeybindingRuleHostBacked({
      command: "sidebar.toggle",
      key: "mod+alt+b",
      replace: { command: "sidebar.toggle", key: "mod+shift+k" },
    });
    expect(offlineSave.ok).toBe(true);
    expect(getCustomKeybindingRules()).toContainEqual({ command: "sidebar.toggle", key: "mod+alt+b" });
    unsubPath();
  });

  it("rolls back optimistic local state when host-backed upsert or remove fails", async () => {
    let hostRules: ReadonlyArray<{ readonly command: KeybindingCommand; readonly key: string; readonly when?: string | undefined }> = [];
    const save = vi.fn(async (_rules: Parameters<HostKeybindingsBridge["save"]>[0]) => ({ ok: false, error: "Disk full" }));
    const detach = attachHostKeybindingsBridge(makeBridge({ load: vi.fn(async () => ({ rules: hostRules })), save }));
    await syncKeybindingsFromHost();

    expect(
      await upsertKeybindingRuleHostBacked({
        command: "sidebar.toggle",
        key: "mod+shift+s",
        replace: { command: "sidebar.toggle", key: "mod+b" },
      }),
    ).toEqual({ ok: false, error: "Disk full" });
    expect(getCustomKeybindingRules()).toEqual([]);
    expect(localStorage.getItem(KEYBINDINGS_STORAGE_KEY)).toBeNull();

    save.mockImplementationOnce(async (rules) => {
      hostRules = rules;
      return { ok: true, error: "" };
    });
    expect(
      (
        await upsertKeybindingRuleHostBacked({
          command: "sidebar.toggle",
          key: "mod+shift+s",
          replace: { command: "sidebar.toggle", key: "mod+b" },
        })
      ).ok,
    ).toBe(true);

    save.mockRejectedValueOnce(new Error("Transport closed"));
    expect(await removeKeybindingRuleHostBacked({ command: "sidebar.toggle", key: "mod+shift+s" })).toEqual({
      ok: false,
      error: "Transport closed",
    });
    expect(getCustomKeybindingRules()).toEqual([{ command: "sidebar.toggle", key: "mod+shift+s" }]);
    detach();
  });

  it("creates a default HostKeybindingsBridge using keybindings_get/keybindings_save with local fallback", async () => {
    let connection: "open" | "closed" = "open";
    const configPath = "/var/lib/goat2/keybindings.json";
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "keybindings_get") {
        return { ok: true, value: { rules: [{ command: "sidebar.toggle", key: "mod+alt+k" }], configPath } };
      }
      if (body.type === "keybindings_save") return { ok: true, value: { configPath } };
      return { ok: false, error: { code: "unknown_command", message: "Unknown command" } };
    });

    const bridge = createHostKeybindingsBridge({ command, getSnapshot: () => ({ connection }) }, { dataDir: "/var/lib/goat2/" });
    expect(bridge.configPath).toBe(configPath);
    expect(await bridge.load()).toEqual({ rules: [{ command: "sidebar.toggle", key: "mod+alt+k" }], configPath });
    expect(command).toHaveBeenCalledWith({ type: "keybindings_get" });
    expect(await bridge.save([{ command: "sidebar.toggle", key: "mod+alt+k" }])).toEqual({ ok: true, configPath });
    expect(command).toHaveBeenCalledWith({
      type: "keybindings_save",
      rules: [{ command: "sidebar.toggle", key: "mod+alt+k" }],
    });

    localStorage.setItem(KEYBINDINGS_STORAGE_KEY, JSON.stringify([{ command: "diff.toggle", key: "mod+shift+d" }]));
    connection = "closed";
    expect(await bridge.load()).toEqual({ rules: [{ command: "diff.toggle", key: "mod+shift+d" }], configPath });
    expect(await bridge.save([])).toEqual({ ok: false, configPath, error: "Host is disconnected." });
  });

  it("keeps keybindingsConfigPath null and stays strictly local-only when host responds with unsupported", async () => {
    const command = vi.fn(async () => ({ ok: false, error: { code: "unsupported", message: "Not supported" } }));
    const unsupportedBridge = createHostKeybindingsBridge({ command });
    expect(unsupportedBridge.configPath).toBeNull();
    expect(await unsupportedBridge.load()).toEqual({ supported: false, rules: [] });
    expect(await unsupportedBridge.save([])).toEqual({ ok: false, supported: false, error: "Not supported" });

    const detach = attachHostKeybindingsBridge(createHostKeybindingsBridge({ command }, { dataDir: "/var/lib/goat2" }));
    await syncKeybindingsFromHost();
    expect(getKeybindingsConfigPath()).toBeNull();

    const callsBeforeEdit = command.mock.calls.length;
    const localEdit = await upsertKeybindingRuleHostBacked({
      command: "sidebar.toggle",
      key: "mod+shift+k",
      replace: { command: "sidebar.toggle", key: "mod+b" },
    });
    expect(localEdit.ok).toBe(true);
    expect(getKeybindingsConfigPath()).toBeNull();
    expect(command.mock.calls.length).toBe(callsBeforeEdit);
    expect(getCustomKeybindingRules()).toEqual([{ command: "sidebar.toggle", key: "mod+shift+k" }]);
    detach();
  });

  it("serializes rapid host-backed edits and never loses a succeeded edit when an adjacent edit fails", async () => {
    let hostRules: ReadonlyArray<{ readonly command: KeybindingCommand; readonly key: string; readonly when?: string | undefined }> = [];
    let activeSaves = 0;
    let maxConcurrentSaves = 0;
    let callCount = 0;
    const saveOrder: string[] = [];

    let resolveGate!: (v: { ok: boolean; error?: string }) => void;
    const firstGate = new Promise<{ ok: boolean; error?: string }>((r) => {
      resolveGate = r;
    });

    const bridge = makeBridge({
      configPath: HOST_PATH,
      load: vi.fn(async () => ({ rules: hostRules, configPath: HOST_PATH })),
      save: vi.fn(async (rules: Parameters<HostKeybindingsBridge["save"]>[0]) => {
        callCount += 1;
        activeSaves += 1;
        maxConcurrentSaves = Math.max(maxConcurrentSaves, activeSaves);
        saveOrder.push(rules.map((r) => `${r.command}:${r.key}`).join(","));
        try {
          if (callCount === 1) return await firstGate;
          if (callCount <= 3) {
            hostRules = rules;
            return { ok: true, configPath: HOST_PATH };
          }
          return { ok: false, error: "Write failed" };
        } finally {
          activeSaves -= 1;
        }
      }),
    });

    const detach = attachHostKeybindingsBridge(bridge);
    await syncKeybindingsFromHost();

    // Case 1: Rapid Edit 1 (fails) followed immediately by Edit 2 (succeeds).
    const edit1 = upsertKeybindingRuleHostBacked({
      command: "sidebar.toggle",
      key: "mod+shift+s",
      replace: { command: "sidebar.toggle", key: "mod+b" },
    });
    const edit2 = upsertKeybindingRuleHostBacked({
      command: "diff.toggle",
      key: "mod+shift+d",
      when: "!terminalFocus",
      replace: { command: "diff.toggle", key: "mod+d", when: "!terminalFocus" },
    });

    await Promise.resolve();
    await Promise.resolve();
    expect(saveOrder).toHaveLength(1);
    resolveGate({ ok: false, error: "Temporary host error" });

    const [res1, res2] = await Promise.all([edit1, edit2]);
    expect(res1).toEqual({ ok: false, error: "Temporary host error" });
    expect(res2.ok).toBe(true);
    expect(maxConcurrentSaves).toBe(1);
    expect(getCustomKeybindingRules()).toEqual([{ command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" }]);
    expect(hostRules).toEqual(getCustomKeybindingRules());

    // Case 2: Rapid Edit 3 (succeeds) followed immediately by Edit 4 (fails).
    const [res3, res4] = await Promise.all([
      upsertKeybindingRuleHostBacked({
        command: "sidebar.toggle",
        key: "mod+alt+s",
        replace: { command: "sidebar.toggle", key: "mod+b" },
      }),
      removeKeybindingRuleHostBacked({ command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" }),
    ]);
    expect(res3.ok).toBe(true);
    expect(res4).toEqual({ ok: false, error: "Write failed" });
    expect(maxConcurrentSaves).toBe(1);
    expect(getCustomKeybindingRules()).toEqual([
      { command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" },
      { command: "sidebar.toggle", key: "mod+alt+s" },
    ]);
    expect(hostRules).toEqual(getCustomKeybindingRules());
    detach();
  });
});
