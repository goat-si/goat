import { assert, it } from "@effect/vitest";
import * as Schema from "effect/Schema";
import * as Effect from "effect/Effect";

import { ResolvedKeybindingsConfig } from "./keybindings.ts";

const decode = <S extends Schema.Top>(
  schema: S,
  input: unknown,
): Effect.Effect<Schema.Schema.Type<S>, Schema.SchemaError, never> =>
  Schema.decodeUnknownEffect(schema as never)(input) as Effect.Effect<
    Schema.Schema.Type<S>,
    Schema.SchemaError,
    never
  >;

const shortcut = {
  key: "p",
  metaKey: false,
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  modKey: true,
};

it.effect("accepts bot navigation and manual rename commands", () =>
  Effect.gen(function* () {
    const commands = ["bot.previous", "bot.next", ...Array.from({ length: 9 }, (_, i) => `bot.jump.${i + 1}`), "thread.rename"];
    const parsed = yield* decode(ResolvedKeybindingsConfig, commands.map((command) => ({ command, shortcut })));
    assert.deepEqual(parsed.map((rule) => rule.command), commands);
  }),
);

it.effect("accepts a title regeneration shortcut and drops unknown commands", () =>
  Effect.gen(function* () {
    const parsed = yield* decode(ResolvedKeybindingsConfig, [
      { command: "thread.regenerateTitle", shortcut },
      { command: "thread.regenerateTitles", shortcut },
    ]);
    assert.deepEqual(
      parsed.map((rule) => rule.command),
      ["thread.regenerateTitle"],
    );
  }),
);

it.effect("drops resolved rules with commands this build does not know", () =>
  Effect.gen(function* () {
    const parsed = yield* decode(ResolvedKeybindingsConfig, [
      { command: "terminal.toggle", shortcut },
      { command: "someFuture.toggle", shortcut },
      { command: "filePicker.toggle", shortcut },
    ]);
    assert.deepEqual(
      parsed.map((rule) => rule.command),
      ["terminal.toggle", "filePicker.toggle"],
    );
  }),
);

it.effect("round-trips resolved Space shortcuts", () =>
  Effect.gen(function* () {
    const codec = Schema.fromJsonString(ResolvedKeybindingsConfig);
    const rules = [
      {
        command: "terminal.toggle" as const,
        shortcut: { ...shortcut, key: " ", metaKey: true, modKey: false },
      },
    ];
    const encoded = yield* Schema.encodeEffect(codec)(rules);
    const parsed = yield* decode(codec, encoded);
    assert.deepEqual(parsed, rules);
  }),
);

it.effect("drops malformed resolved rule entries", () =>
  Effect.gen(function* () {
    const parsed = yield* decode(ResolvedKeybindingsConfig, [
      "garbage",
      { command: "terminal.toggle", shortcut },
      { command: "terminal.toggle", shortcut: { ...shortcut, key: "" } },
      { command: "terminal.toggle", shortcut: { ...shortcut, key: "x".repeat(65) } },
      null,
    ]);
    assert.deepEqual(
      parsed.map((rule) => rule.command),
      ["terminal.toggle"],
    );
  }),
);
