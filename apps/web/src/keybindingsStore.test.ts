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

beforeEach(() => {
  localStorage.clear();
  __resetKeybindingsForTests();
});

afterEach(() => {
  localStorage.clear();
  __resetKeybindingsForTests();
});

describe("keybindingsStore", () => {
  it("indexes the rules without Cmd, Ctrl or Alt by key and rebuilds the index when the keybindings change", () => {
    const plain = (key: string, code: string, shiftKey = false) =>
      unmodifiedKeybindingCommands({ key, code, shiftKey, metaKey: false, ctrlKey: false, altKey: false });
    expect(plain("a", "KeyA")).toEqual([]);
    expect(plain("ㅁ", "KeyA")).toEqual([]);
    expect(plain("c", "KeyC")).toEqual(["usage.cost"]);
    // Shift is not part of the index (a superset): the resolver still decides between F6 and Shift+F6.
    expect(plain("F6", "F6")).toEqual(["workspace.focusNext", "workspace.focusPrevious"]);
    expect(plain("F6", "F6", true)).toEqual(["workspace.focusNext", "workspace.focusPrevious"]);
    expect(upsertLocalKeybindingRule({ command: "settings.open", key: "g" }).ok).toBe(true);
    expect(plain("g", "KeyG")).toEqual(["settings.open"]);
    expect(plain("ㅎ", "KeyG"), "the physical key matches under the Korean layout too").toEqual(["settings.open"]);
    removeLocalKeybindingRule({ command: "settings.open", key: "g" });
    expect(plain("g", "KeyG")).toEqual([]);
  });
  it("matches macOS Option+R in an editable field", () => {
    expect(resolveCommandForKeyboardEvent(
      { key: "®", code: "KeyR", metaKey: false, ctrlKey: false, altKey: true, shiftKey: false },
      { platform: "MacIntel", terminalFocus: false, editableFocus: true },
    )).toBe("thread.rename");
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

    // Old default no longer matches; new shortcut matches.
    expect(
      resolveCommandForKeyboardEvent(
        { key: "b", code: "KeyB", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBeNull();
    expect(
      resolveCommandForKeyboardEvent(
        { key: "s", code: "KeyS", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBe("sidebar.toggle");

    // Stored in localStorage under goat2:keybindings.v1.
    const stored = JSON.parse(localStorage.getItem(KEYBINDINGS_STORAGE_KEY) ?? "[]");
    expect(stored).toEqual([{ key: "mod+shift+s", command: "sidebar.toggle" }]);

    unsub();
  });

  it("preserves sibling defaults on first override of a multi-default command (chat.new)", () => {
    // chat.new has two defaults: mod+n and mod+shift+o (both when: "!terminalFocus").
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

    // Sibling mod+shift+o still resolves to chat.new while old mod+n no longer does.
    expect(
      resolveCommandForKeyboardEvent(
        { key: "o", code: "KeyO", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBe("chat.new");
    expect(
      resolveCommandForKeyboardEvent(
        { key: "n", code: "KeyN", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBeNull();
  });

  it("supports edit/replace without leaving stale entries, unassign with when: 'false', and reset/remove", () => {
    // Unassign sidebar.toggle
    const unassign = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+b",
      when: "false",
      replace: { command: "sidebar.toggle", key: "mod+b" },
    });
    expect(unassign.ok).toBe(true);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(false);
    expect(
      resolveCommandForKeyboardEvent(
        { key: "b", code: "KeyB", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBeNull();

    // Edit the unassigned row to a new key
    const edit = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+alt+s",
      replace: { command: "sidebar.toggle", key: "mod+b", when: "false" },
    });
    expect(edit.ok).toBe(true);
    expect(getCustomKeybindingRules()).toEqual([{ key: "mod+alt+s", command: "sidebar.toggle" }]);

    // Reset to default via replace
    const reset = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+b",
      replace: { command: "sidebar.toggle", key: "mod+alt+s" },
    });
    expect(reset.ok).toBe(true);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(true);

    // Remove custom rule restores default cleanly
    const remove = removeLocalKeybindingRule({ command: "sidebar.toggle", key: "mod+b" });
    expect(remove.ok).toBe(true);
    expect(getCustomKeybindingRules()).toEqual([]);
    expect(isDefaultKeybindingCommand("sidebar.toggle")).toBe(true);
    expect(localStorage.getItem(KEYBINDINGS_STORAGE_KEY)).toBeNull();
  });

  it("rejects invalid keybinding rules with clear error messages without mutating state", () => {
    const empty = upsertLocalKeybindingRule({ command: "sidebar.toggle", key: "   " });
    expect(empty.ok).toBe(false);
    if (!empty.ok) expect(empty.error).toMatch(/empty/i);

    const badShortcut = upsertLocalKeybindingRule({ command: "sidebar.toggle", key: "mod+ctrl+" });
    expect(badShortcut.ok).toBe(false);
    if (!badShortcut.ok) expect(badShortcut.error).toMatch(/invalid keybinding/i);

    const badWhen = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+shift+s",
      when: "terminalFocus && (",
    });
    expect(badWhen.ok).toBe(false);
    if (!badWhen.ok) expect(badWhen.error).toMatch(/invalid when expression/i);

    expect(getCustomKeybindingRules()).toEqual([]);
  });

  it("enforces MAX_KEYBINDINGS_COUNT guard", () => {
    // Fill store up to MAX_KEYBINDINGS_COUNT distinct custom bindings for a single command.
    for (let i = 0; i < MAX_KEYBINDINGS_COUNT; i += 1) {
      const cmd = `script.s${i}.run` as KeybindingCommand;
      const r = upsertLocalKeybindingRule({
        command: cmd,
        key: `alt+f${(i % 12) + 1}`,
        when: `cond${i}`,
      });
      expect(r.ok).toBe(true);
    }
    expect(getCustomKeybindingRules()).toHaveLength(MAX_KEYBINDINGS_COUNT);

    const overflow = upsertLocalKeybindingRule({
      command: "sidebar.toggle",
      key: "mod+shift+z",
    });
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
    // Simulate cross-tab storage sync reload
    window.dispatchEvent(new StorageEvent("storage", { key: KEYBINDINGS_STORAGE_KEY }));

    expect(getCustomKeybindingRules()).toEqual([
      { command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" },
    ]);
    expect(
      resolveCommandForKeyboardEvent(
        { key: "d", code: "KeyD", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true },
        { platform: "MacIntel", terminalFocus: false },
      ),
    ).toBe("diff.toggle");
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

    expect(
      resolveDailyShortcut(
        { key: "\\", code: "Backslash", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        ctx,
        lookup,
      ),
    ).toEqual({ type: "toggle_right_panel" });

    // Rebinding rightPanel.toggle disables Cmd+\ fallback and activates the new chord.
    expect(
      upsertLocalKeybindingRule({
        command: "rightPanel.toggle",
        key: "mod+shift+r",
        replace: { command: "rightPanel.toggle", key: "mod+alt+b" },
      }).ok,
    ).toBe(true);
    expect(
      resolveDailyShortcut(
        { key: "\\", code: "Backslash", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        ctx,
        lookup,
      ),
    ).toBeNull();
    expect(
      resolveDailyShortcut(
        { key: "r", code: "KeyR", metaKey: true, ctrlKey: false, altKey: false, shiftKey: true },
        ctx,
        lookup,
      ),
    ).toEqual({ type: "toggle_right_panel" });

    // Unassigning thread.jump.1 stops Cmd+1 from firing jump_slot.
    expect(
      resolveDailyShortcut(
        { key: "1", code: "Digit1", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        ctx,
        lookup,
      ),
    ).toEqual({ type: "jump_slot", index: 0 });
    expect(
      upsertLocalKeybindingRule({
        command: "thread.jump.1",
        key: "mod+1",
        when: "false",
        replace: { command: "thread.jump.1", key: "mod+1", when: "!modelPickerOpen && isDesktop" },
      }).ok,
    ).toBe(true);
    expect(
      resolveDailyShortcut(
        { key: "1", code: "Digit1", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        ctx,
        lookup,
      ),
    ).toBeNull();
  });

  it("reports real host keybindingsConfigPath when attached, syncs rules from host, and falls back to null on detach", async () => {
    expect(getKeybindingsConfigPath()).toBeNull();

    const pathChanges: Array<string | null> = [];
    const unsubPath = subscribeKeybindingsConfigPath((next) => pathChanges.push(next));

    const hostRules = [{ command: "sidebar.toggle" as KeybindingCommand, key: "mod+shift+k" }];
    const savedBatches: Array<ReadonlyArray<{ readonly command: string; readonly key: string }>> = [];

    const bridge: HostKeybindingsBridge = {
      configPath: DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH,
      load: vi.fn(async () => ({
        rules: hostRules,
        configPath: "/Users/dev/.goat2/keybindings.json",
      })),
      save: vi.fn(async (rules) => {
        savedBatches.push(rules);
        return { ok: true, configPath: "/Users/dev/.goat2/keybindings.json" };
      }),
    };

    const detach = attachHostKeybindingsBridge(bridge);
    // Immediately reports bridge's initial configPath.
    expect(getKeybindingsConfigPath()).toBe(DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH);

    // Wait for initial sync from host to resolve and update custom configPath + rules.
    await syncKeybindingsFromHost();
    expect(getKeybindingsConfigPath()).toBe("/Users/dev/.goat2/keybindings.json");
    expect(getCustomKeybindingRules()).toEqual(hostRules);
    expect(JSON.parse(localStorage.getItem(KEYBINDINGS_STORAGE_KEY) ?? "[]")).toEqual(hostRules);

    // Local synchronous upsert updates immediately AND flushes to host bridge in the background.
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

    // Detaching resets keybindingsConfigPath to null while preserving instant local cache writes.
    detach();
    expect(getKeybindingsConfigPath()).toBeNull();
    expect(pathChanges).toEqual([
      DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH,
      "/Users/dev/.goat2/keybindings.json",
      null,
    ]);

    const offlineSave = await upsertKeybindingRuleHostBacked({
      command: "sidebar.toggle",
      key: "mod+alt+b",
      replace: { command: "sidebar.toggle", key: "mod+shift+k" },
    });
    expect(offlineSave.ok).toBe(true);
    expect(getCustomKeybindingRules()).toContainEqual({
      command: "sidebar.toggle",
      key: "mod+alt+b",
    });

    unsubPath();
  });

  it("rolls back optimistic local state when host-backed upsert or remove fails", async () => {
    let hostRules: ReadonlyArray<{ readonly command: KeybindingCommand; readonly key: string; readonly when?: string | undefined }> = [];
    const bridge: HostKeybindingsBridge = {
      configPath: DEFAULT_HOST_KEYBINDINGS_CONFIG_PATH,
      load: vi.fn(async () => ({ rules: hostRules })),
      save: vi.fn(async () => ({ ok: false, error: "Disk full" })),
    };

    const detach = attachHostKeybindingsBridge(bridge);
    await syncKeybindingsFromHost();

    const failedUpsert = await upsertKeybindingRuleHostBacked({
      command: "sidebar.toggle",
      key: "mod+shift+s",
      replace: { command: "sidebar.toggle", key: "mod+b" },
    });
    expect(failedUpsert).toEqual({ ok: false, error: "Disk full" });
    expect(getCustomKeybindingRules()).toEqual([]);
    expect(localStorage.getItem(KEYBINDINGS_STORAGE_KEY)).toBeNull();

    // Also test rejection during remove rollback after an existing rule is present.
    (bridge.save as ReturnType<typeof vi.fn>).mockImplementationOnce(async (rules) => {
      hostRules = rules;
      return { ok: true };
    });
    const added = await upsertKeybindingRuleHostBacked({
      command: "sidebar.toggle",
      key: "mod+shift+s",
      replace: { command: "sidebar.toggle", key: "mod+b" },
    });
    expect(added.ok).toBe(true);

    (bridge.save as ReturnType<typeof vi.fn>).mockRejectedValueOnce(new Error("Transport closed"));
    const failedRemove = await removeKeybindingRuleHostBacked({
      command: "sidebar.toggle",
      key: "mod+shift+s",
    });
    expect(failedRemove).toEqual({ ok: false, error: "Transport closed" });
    expect(getCustomKeybindingRules()).toEqual([{ command: "sidebar.toggle", key: "mod+shift+s" }]);

    detach();
  });

  it("creates a default HostKeybindingsBridge using keybindings_get/keybindings_save with local fallback", async () => {
    let connection: "open" | "closed" = "open";
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "keybindings_get") {
        return {
          ok: true,
          value: {
            rules: [{ command: "sidebar.toggle", key: "mod+alt+k" }],
            configPath: "/var/lib/goat2/keybindings.json",
          },
        };
      }
      if (body.type === "keybindings_save") {
        return { ok: true, value: { configPath: "/var/lib/goat2/keybindings.json" } };
      }
      return { ok: false, error: { code: "unknown_command", message: "Unknown command" } };
    });

    const bridge = createHostKeybindingsBridge(
      { command, getSnapshot: () => ({ connection }) },
      { dataDir: "/var/lib/goat2/" },
    );
    expect(bridge.configPath).toBe("/var/lib/goat2/keybindings.json");

    const loaded = await bridge.load();
    expect(loaded).toEqual({
      rules: [{ command: "sidebar.toggle", key: "mod+alt+k" }],
      configPath: "/var/lib/goat2/keybindings.json",
    });
    expect(command).toHaveBeenCalledWith({ type: "keybindings_get" });

    const saved = await bridge.save([{ command: "sidebar.toggle", key: "mod+alt+k" }]);
    expect(saved).toEqual({ ok: true, configPath: "/var/lib/goat2/keybindings.json" });
    expect(command).toHaveBeenCalledWith({
      type: "keybindings_save",
      rules: [{ command: "sidebar.toggle", key: "mod+alt+k" }],
    });

    // Disconnected client falls back to localStorage on load and reports disconnected on save.
    localStorage.setItem(
      KEYBINDINGS_STORAGE_KEY,
      JSON.stringify([{ command: "diff.toggle", key: "mod+shift+d" }]),
    );
    connection = "closed";
    expect(await bridge.load()).toEqual({
      rules: [{ command: "diff.toggle", key: "mod+shift+d" }],
      configPath: "/var/lib/goat2/keybindings.json",
    });
    expect(await bridge.save([])).toEqual({
      ok: false,
      configPath: "/var/lib/goat2/keybindings.json",
      error: "Host is disconnected.",
    });
  });

  it("keeps keybindingsConfigPath null and stays strictly local-only when host responds with unsupported", async () => {
    const command = vi.fn(async () => ({
      ok: false,
      error: { code: "unsupported", message: "Not supported" },
    }));
    const unsupportedBridge = createHostKeybindingsBridge({ command });

    // Never fabricates ~/.goat2/keybindings.json or claims a successful host save.
    expect(unsupportedBridge.configPath).toBeNull();
    expect(await unsupportedBridge.load()).toEqual({
      supported: false,
      rules: [],
    });
    expect(await unsupportedBridge.save([])).toEqual({
      ok: false,
      supported: false,
      error: "Not supported",
    });

    // Attaching even with an explicit dataDir clears keybindingsConfigPath back to null on unsupported load.
    const bridgeWithDataDir = createHostKeybindingsBridge(
      { command },
      { dataDir: "/var/lib/goat2" },
    );
    const detach = attachHostKeybindingsBridge(bridgeWithDataDir);
    await syncKeybindingsFromHost();
    expect(getKeybindingsConfigPath()).toBeNull();

    // Edits after unsupported detection persist strictly locally without claiming host persistence.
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
    const saveOrder: string[] = [];

    const createDeferred = <T,>() => {
      let resolve!: (value: T) => void;
      const promise = new Promise<T>((r) => {
        resolve = r;
      });
      return { promise, resolve };
    };

    const firstGate = createDeferred<{ ok: boolean; error?: string }>();
    let callCount = 0;
    const bridge: HostKeybindingsBridge = {
      configPath: "/Users/dev/.goat2/keybindings.json",
      load: vi.fn(async () => ({
        rules: hostRules,
        configPath: "/Users/dev/.goat2/keybindings.json",
      })),
      save: vi.fn(async (rules: Parameters<HostKeybindingsBridge["save"]>[0]) => {
        callCount += 1;
        activeSaves += 1;
        maxConcurrentSaves = Math.max(maxConcurrentSaves, activeSaves);
        saveOrder.push(rules.map((r) => `${r.command}:${r.key}`).join(","));
        try {
          if (callCount === 1) {
            // First edit fails after async delay.
            return await firstGate.promise;
          }
          if (callCount === 2) {
            // Second edit succeeds.
            hostRules = rules;
            return { ok: true, configPath: "/Users/dev/.goat2/keybindings.json" };
          }
          if (callCount === 3) {
            // Third edit succeeds.
            hostRules = rules;
            return { ok: true, configPath: "/Users/dev/.goat2/keybindings.json" };
          }
          // Fourth edit fails.
          return { ok: false, error: "Write failed" };
        } finally {
          activeSaves -= 1;
        }
      }),
    };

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

    // While Edit 1 is still pending, Edit 2 must NOT have called bridge.save concurrently.
    await Promise.resolve();
    await Promise.resolve();
    expect(saveOrder).toHaveLength(1);
    firstGate.resolve({ ok: false, error: "Temporary host error" });

    const [res1, res2] = await Promise.all([edit1, edit2]);
    expect(res1).toEqual({ ok: false, error: "Temporary host error" });
    expect(res2.ok).toBe(true);
    expect(maxConcurrentSaves).toBe(1);
    expect(getCustomKeybindingRules()).toEqual([
      { command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" },
    ]);
    expect(hostRules).toEqual([
      { command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" },
    ]);

    // Case 2: Rapid Edit 3 (succeeds) followed immediately by Edit 4 (fails).
    const edit3 = upsertKeybindingRuleHostBacked({
      command: "sidebar.toggle",
      key: "mod+alt+s",
      replace: { command: "sidebar.toggle", key: "mod+b" },
    });
    const edit4 = removeKeybindingRuleHostBacked({
      command: "diff.toggle",
      key: "mod+shift+d",
      when: "!terminalFocus",
    });

    const [res3, res4] = await Promise.all([edit3, edit4]);
    expect(res3.ok).toBe(true);
    expect(res4).toEqual({ ok: false, error: "Write failed" });
    expect(maxConcurrentSaves).toBe(1);
    // Edit 3 is preserved and local state matches host truth after Edit 4 re-syncs via bridge.load().
    expect(getCustomKeybindingRules()).toEqual([
      { command: "diff.toggle", key: "mod+shift+d", when: "!terminalFocus" },
      { command: "sidebar.toggle", key: "mod+alt+s" },
    ]);
    expect(hostRules).toEqual(getCustomKeybindingRules());

    detach();
  });
});
