import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";

import {
  DEFAULT_SNAPSHOT_SETTINGS,
  DEFAULT_SNAPSHOT_SHORTCUT,
  SnapShotShortcutManager,
  readSnapShotSettings,
  validateSnapShotShortcut,
  writeSnapShotSettings,
  type GlobalShortcutApi,
} from "./index.ts";

function createFakeGlobalShortcut(preRegistered: readonly string[] = []) {
  const registered = new Map<string, () => void>();
  for (const accel of preRegistered) {
    registered.set(accel, () => {});
  }
  const unregisterCalls: string[] = [];
  let unregisterAllCalled = false;
  let registerResult = true;

  const api: GlobalShortcutApi & { unregisterAll: () => void } = {
    register(accelerator, callback) {
      if (!registerResult) return false;
      registered.set(accelerator, callback);
      return true;
    },
    unregister(accelerator) {
      unregisterCalls.push(accelerator);
      registered.delete(accelerator);
    },
    isRegistered(accelerator) {
      return registered.has(accelerator);
    },
    unregisterAll() {
      unregisterAllCalled = true;
      registered.clear();
    },
  };

  return {
    api,
    registered,
    unregisterCalls,
    get unregisterAllCalled() {
      return unregisterAllCalled;
    },
    setRegisterResult(next: boolean) {
      registerResult = next;
    },
  };
}

describe("SnapShot shortcut validation, settings persistence, and manager", () => {
  it("accepts default shortcut and normalizes canonical modifier casing", () => {
    assert.deepEqual(validateSnapShotShortcut(DEFAULT_SNAPSHOT_SHORTCUT), {
      ok: true,
      accelerator: "CommandOrControl+Shift+2",
    });
    assert.deepEqual(validateSnapShotShortcut("cmdorctrl+shift+2"), {
      ok: true,
      accelerator: "CommandOrControl+Shift+2",
    });
    assert.deepEqual(validateSnapShotShortcut("option+cmd+s"), {
      ok: true,
      accelerator: "Command+Alt+S",
    });
    assert.deepEqual(validateSnapShotShortcut("ctrl+meta+f8"), {
      ok: true,
      accelerator: "Control+Super+F8",
    });
    assert.deepEqual(validateSnapShotShortcut("Shift+F6"), {
      ok: true,
      accelerator: "Shift+F6",
    });
  });

  it("rejects Escape bare or with any modifiers to protect Computer Use emergency stop", () => {
    for (const candidate of [
      "Esc",
      "Escape",
      "esc",
      "CommandOrControl+Escape",
      "CommandOrControl+Shift+Esc",
      "Alt+Escape",
      "Control+Alt+Shift+Escape",
    ]) {
      const res = validateSnapShotShortcut(candidate);
      assert.equal(res.ok, false, candidate);
      if (!res.ok) {
        assert.match(res.message, /Escape/i, candidate);
      }
    }
  });

  it("rejects malformed shortcuts, Shift typing conflicts, and reserved OS/app shortcuts", () => {
    const invalidCases: readonly unknown[] = [
      null,
      123,
      "",
      "   ",
      "CommandOrControl+Shift+2\u0000",
      "CommandOrControl+Shift+" + "A".repeat(60),
      "CommandOrControl++2",
      "CommandOrControl+Shift+",
      "CommandOrControl+CmdOrCtrl+2",
      "CommandOrControl+Shift",
      "2",
      "CommandOrControl+A+B",
      "CommandOrControl+UnknownKey",
      // Typing conflicts (single-modifier Shift + letter/digit/punctuation)
      "Shift+A",
      "Shift+2",
      "Shift+/",
      // System/app critical shortcuts
      "CommandOrControl+C",
      "CommandOrControl+V",
      "CommandOrControl+X",
      "CommandOrControl+A",
      "CommandOrControl+Z",
      "CommandOrControl+Q",
      "CommandOrControl+W",
      "CommandOrControl+S",
      "CommandOrControl+F",
      "CommandOrControl+N",
      "CommandOrControl+T",
      "CommandOrControl+P",
      "CommandOrControl+O",
      "CommandOrControl+R",
      "CommandOrControl+,",
      "Alt+Tab",
      "Super+L",
      "Super+Space",
      // macOS built-in screenshot & system shortcuts
      "CommandOrControl+Shift+3",
      "CommandOrControl+Shift+4",
      "CommandOrControl+Shift+5",
      "Command+Shift+4",
      "Command+Control+Shift+3",
      "Command+Control+Shift+4",
      "Command+Control+Shift+5",
      "CommandOrControl+Control+Shift+4",
      "Command+Space",
      "CommandOrControl+Space",
      "Command+Tab",
      "CommandOrControl+Tab",
      "Command+H",
      "Command+M",
      "Command+`",
      "Control+Space",
      "Command+Shift+Q",
      "CommandOrControl+Shift+Q",
      "Command+Control+Q",
      "CommandOrControl+Control+Q",
    ];

    for (const candidate of invalidCases) {
      const res = validateSnapShotShortcut(candidate);
      assert.equal(res.ok, false, `expected invalid: ${String(candidate)}`);
    }
  });

  it("reads defaults on missing/corrupt settings (with enabled defaulting to false) and atomically round-trips valid settings", () => {
    assert.equal(DEFAULT_SNAPSHOT_SETTINGS.enabled, false);
    const dir = mkdtempSync(join(tmpdir(), "goat2-snapshot-settings-"));
    try {
      const filePath = join(dir, "nested", "snapshot-settings.json");
      assert.deepEqual(readSnapShotSettings(filePath), DEFAULT_SNAPSHOT_SETTINGS);

      const updated = {
        enabled: false,
        shortcut: "CommandOrControl+Alt+S",
        includeAccessibility: false,
        defaultMode: "window" as const,
        playSound: false,
      };
      writeSnapShotSettings(filePath, updated);
      assert.deepEqual(readSnapShotSettings(filePath), updated);

      // Corrupt JSON falls back to defaults.
      writeFileSync(filePath, "{broken json", "utf8");
      assert.deepEqual(readSnapShotSettings(filePath), DEFAULT_SNAPSHOT_SETTINGS);

      // Invalid fields (e.g. Escape shortcut or invalid mode) fall back safely per field.
      writeFileSync(
        filePath,
        JSON.stringify({
          enabled: true,
          shortcut: "CommandOrControl+Escape",
          includeAccessibility: "yes",
          defaultMode: "display",
          playSound: false,
        }),
        "utf8",
      );
      assert.deepEqual(readSnapShotSettings(filePath), {
        enabled: true,
        shortcut: DEFAULT_SNAPSHOT_SHORTCUT,
        includeAccessibility: true,
        defaultMode: "interactive",
        playSound: false,
      });
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("tracks only its own shortcut, never calls unregisterAll, and refuses to clobber existing registrations", () => {
    const fake = createFakeGlobalShortcut(["Escape", "CommandOrControl+Alt+9"]);
    let triggerCount = 0;

    const manager = new SnapShotShortcutManager({
      globalShortcut: fake.api,
      onTrigger: () => {
        triggerCount += 1;
      },
    });

    // 1. Register default shortcut.
    const first = manager.sync({ enabled: true, shortcut: DEFAULT_SNAPSHOT_SHORTCUT });
    assert.deepEqual(first, { registered: true, error: null });
    assert.equal(manager.registeredAccelerator, DEFAULT_SNAPSHOT_SHORTCUT);
    assert.equal(fake.registered.has(DEFAULT_SNAPSHOT_SHORTCUT), true);

    // Firing the registered callback triggers onTrigger.
    fake.registered.get(DEFAULT_SNAPSHOT_SHORTCUT)?.();
    assert.equal(triggerCount, 1);

    // 2. Attempting to switch to an accelerator already owned by another feature refuses without clobbering it.
    const conflict = manager.sync({ enabled: true, shortcut: "CommandOrControl+Alt+9" });
    assert.deepEqual(conflict, {
      registered: false,
      error: "Shortcut is already registered by another feature or application.",
    });
    assert.equal(fake.registered.has("CommandOrControl+Alt+9"), true);
    assert.equal(fake.registered.has("Escape"), true);
    assert.deepEqual(fake.unregisterCalls, [DEFAULT_SNAPSHOT_SHORTCUT]);

    // 3. Register a fresh valid shortcut, then switch to another -> unregisters previous only.
    assert.deepEqual(manager.sync({ enabled: true, shortcut: "CommandOrControl+Shift+7" }), {
      registered: true,
      error: null,
    });
    assert.deepEqual(manager.sync({ enabled: true, shortcut: "CommandOrControl+Shift+8" }), {
      registered: true,
      error: null,
    });
    assert.equal(fake.registered.has("CommandOrControl+Shift+7"), false);
    assert.equal(fake.registered.has("CommandOrControl+Shift+8"), true);

    // 4. Disabling unregisters our accelerator only.
    assert.deepEqual(manager.sync({ enabled: false, shortcut: "CommandOrControl+Shift+8" }), {
      registered: false,
      error: null,
    });
    assert.equal(fake.registered.has("CommandOrControl+Shift+8"), false);
    assert.equal(fake.registered.has("Escape"), true);
    assert.equal(fake.registered.has("CommandOrControl+Alt+9"), true);

    // 5. Re-enable and dispose -> unregisters our accelerator only, never calls unregisterAll.
    assert.deepEqual(manager.sync({ enabled: true, shortcut: "CommandOrControl+Shift+8" }), {
      registered: true,
      error: null,
    });
    manager.dispose();
    assert.equal(fake.registered.has("CommandOrControl+Shift+8"), false);
    assert.equal(fake.registered.has("Escape"), true);
    assert.equal(fake.unregisterAllCalled, false);
  });
});
