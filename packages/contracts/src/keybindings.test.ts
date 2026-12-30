import { expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";
import { ResolvedKeybindingsConfig } from "./keybindings.ts";

const shortcut = {
  key: "p",
  metaKey: false,
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  modKey: true,
};

it("drops unknown commands and malformed rules without losing valid siblings", () => {
  const decode = Schema.decodeUnknownSync(ResolvedKeybindingsConfig);
  const parsed = decode([
    "garbage",
    { command: "terminal.toggle", shortcut },
    { command: "someFuture.toggle", shortcut },
    { command: "terminal.toggle", shortcut: { ...shortcut, key: "" } },
    { command: "terminal.toggle", shortcut: { ...shortcut, key: "x".repeat(65) } },
    null,
    { command: "thread.regenerateTitle", shortcut },
    { command: "thread.regenerateTitles", shortcut },
    { command: "filePicker.toggle", shortcut },
  ]);
  expect(parsed.map((rule) => rule.command)).toEqual([
    "terminal.toggle",
    "thread.regenerateTitle",
    "filePicker.toggle",
  ]);
});

it("round-trips resolved Space shortcuts", () => {
  const codec = Schema.fromJsonString(ResolvedKeybindingsConfig);
  const rules = [
    {
      command: "terminal.toggle" as const,
      shortcut: { ...shortcut, key: " ", metaKey: true, modKey: false },
    },
  ];
  expect(Schema.decodeSync(codec)(Schema.encodeSync(codec)(rules))).toEqual(rules);
});
