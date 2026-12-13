import { describe, expect, it } from "vitest";
import { formatPlatformShortcutLabel, formatPlatformShortcutParts } from "./platformShortcuts.ts";

describe("shortcuts/platformShortcuts", () => {
  it("formats macOS symbols and Windows/Linux labels cleanly", () => {
    expect(formatPlatformShortcutParts("CommandOrControl+Shift+K", "darwin")).toEqual(["⌘", "⇧", "K"]);
    expect(formatPlatformShortcutLabel("CommandOrControl+Shift+K", "darwin")).toBe("⌘⇧K");

    expect(formatPlatformShortcutParts("CommandOrControl+Shift+K", "win32")).toEqual(["Ctrl", "Shift", "K"]);
    expect(formatPlatformShortcutLabel("CommandOrControl+Shift+K", "win32")).toBe("Ctrl+Shift+K");

    expect(formatPlatformShortcutParts("CommandOrControl+Shift+K", "linux")).toEqual(["Ctrl", "Shift", "K"]);
    expect(formatPlatformShortcutLabel("CommandOrControl+Shift+K", "linux")).toBe("Ctrl+Shift+K");
  });

  it("handles Mod, Option/Alt, Control, Super, named keys, and literal plus keys", () => {
    expect(formatPlatformShortcutLabel("Mod+Alt+Space", "darwin")).toBe("⌘⌥Space");
    expect(formatPlatformShortcutLabel("Mod+Alt+Space", "win32")).toBe("Ctrl+Alt+Space");
    expect(formatPlatformShortcutLabel("Mod+Alt+Space", "linux")).toBe("Ctrl+Alt+Space");

    expect(formatPlatformShortcutLabel("Control+Option+Shift+6", "darwin")).toBe("⌃⌥⇧6");
    expect(formatPlatformShortcutLabel("Control+Option+Shift+6", "win32")).toBe("Ctrl+Alt+Shift+6");

    expect(formatPlatformShortcutLabel("CommandOrControl++", "darwin")).toBe("⌘+");
    expect(formatPlatformShortcutLabel("CommandOrControl++", "win32")).toBe("Ctrl++");
    expect(formatPlatformShortcutLabel("CommandOrControl+++", "win32")).toBe("Ctrl++");
    expect(formatPlatformShortcutLabel("Ctrl+++K", "win32")).toBe("Ctrl+K");
    expect(formatPlatformShortcutLabel("+", "win32")).toBe("+");
    expect(formatPlatformShortcutParts("+", "darwin")).toEqual(["+"]);
    expect(formatPlatformShortcutLabel("Plus", "win32")).toBe("+");
    expect(formatPlatformShortcutLabel("cOmMaNdOrCoNtRoL+sHiFt+eSc", "win32")).toBe("Ctrl+Shift+Esc");
    expect(formatPlatformShortcutLabel("", "win32")).toBe("");
    expect(formatPlatformShortcutLabel("   ", "darwin")).toBe("");
    expect(formatPlatformShortcutLabel("Super+Escape", "linux")).toBe("Super+Esc");
    // Case-insensitive "web" platform resolution.
    expect(formatPlatformShortcutLabel("CommandOrControl+K", "web")).toBe(
      formatPlatformShortcutLabel("CommandOrControl+K", "Web"),
    );
  });

  it("never leaks stray macOS modifier glyphs onto Windows or Linux", () => {
    for (const platform of ["win32", "linux", "Win32", "Linux x86_64"] as const) {
      const rendered = [
        formatPlatformShortcutLabel("⌘⇧K", platform),
        formatPlatformShortcutLabel("⌥+Space", platform),
        formatPlatformShortcutLabel("⌃⌥⇧6", platform),
        formatPlatformShortcutLabel("CommandOrControl+Shift+2", platform),
        formatPlatformShortcutLabel("Cmd+Alt+N", platform),
      ];
      for (const label of rendered) {
        expect(label).not.toMatch(/[⌘⌥⇧⌃]/);
      }
    }
    expect(formatPlatformShortcutLabel("⌘⇧K", "win32")).toBe("Ctrl+Shift+K");
    expect(formatPlatformShortcutLabel("⌥+Space", "linux")).toBe("Alt+Space");
  });
});
