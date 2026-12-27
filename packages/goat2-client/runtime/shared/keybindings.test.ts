import { describe, expect, it } from "vitest";

import {
  compileResolvedKeybindingsConfig,
  DEFAULT_KEYBINDINGS,
  matchesKeybindingShortcut,
  mergeWithDefaultKeybindings,
  resolveEventKeys,
} from "./keybindings.ts";
import { parseKeybindingShortcut } from "@goat2/client/keybinding-shortcut";

describe("sidebar activity keybinding", () => {
  it.each([
    { platform: "MacIntel", metaKey: true, ctrlKey: false, key: "¨" },
    { platform: "Win32", metaKey: false, ctrlKey: true, key: "u" },
    { platform: "Linux", metaKey: false, ctrlKey: true, key: "u" },
  ])("resolves mod+alt+u on $platform", ({ platform, metaKey, ctrlKey, key }) => {
    const bindings = compileResolvedKeybindingsConfig(DEFAULT_KEYBINDINGS);
    const matching = bindings.filter((binding) =>
      matchesKeybindingShortcut(
        {
          key,
          code: "KeyU",
          metaKey,
          ctrlKey,
          altKey: true,
          shiftKey: false,
        },
        binding.shortcut,
        platform,
      ),
    );
    expect(matching.map((binding) => binding.command)).toEqual(["sidebar.toggleActivity"]);
  });

  it("adds the activity shortcut to an older custom configuration", () => {
    const bindings = mergeWithDefaultKeybindings(
      compileResolvedKeybindingsConfig([{ key: "mod+shift+b", command: "sidebar.toggle" }]),
    );
    expect(
      bindings.find((binding) => binding.command === "sidebar.toggleActivity")?.shortcut,
    ).toEqual(parseKeybindingShortcut("mod+alt+u"));
  });

  it("honors a custom activity shortcut without retaining the default", () => {
    const bindings = mergeWithDefaultKeybindings(
      compileResolvedKeybindingsConfig([{ key: "mod+shift+u", command: "sidebar.toggleActivity" }]),
    );
    expect(
      bindings
        .filter((binding) => binding.command === "sidebar.toggleActivity")
        .map((binding) => binding.shortcut),
    ).toEqual([parseKeybindingShortcut("mod+shift+u")]);
  });
});

describe("#4246 Option+letter on macOS", () => {
  it("matches alt+r from the physical key when Option composes a character", () => {
    const rename = compileResolvedKeybindingsConfig(DEFAULT_KEYBINDINGS).filter(
      (binding) => binding.command === "thread.rename",
    );
    expect(rename).toHaveLength(1);
    const event = { key: "®", code: "KeyR", metaKey: false, ctrlKey: false, altKey: true, shiftKey: false };
    expect(matchesKeybindingShortcut(event, rename[0]!.shortcut, "MacIntel")).toBe(true);
    // The Option glyph resolves to its letter key (no extra layout rule: a layout whose KeyR types
    // another letter keeps that letter, as before).
    expect(resolveEventKeys(event).has("r")).toBe(true);
    expect(resolveEventKeys({ ...event, key: "p", altKey: false }, new Map([["KeyR", "p"]]))).toEqual(new Set(["p"]));
  });
});
