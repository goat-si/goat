// The sandboxed guest preload inlines its channel names (it can require only electron); they must equal v1's
// GuestProtocol.ts values that the manager listens on.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { it } from "node:test";
import * as GuestProtocol from "./GuestProtocol.ts";

it("uses the GuestProtocol.ts channel names", () => {
  const source = readFileSync(new URL("./guestPreload.cts", import.meta.url), "utf8");
  const inlined = Object.fromEntries(
    [...source.matchAll(/^const ([A-Z_]+_CHANNEL) = "([^"]+)";$/gmu)].map((match) => [match[1], match[2]]),
  );
  assert.deepEqual(Object.keys(inlined).sort(), [
    "HUMAN_INPUT_CHANNEL",
    "PAGE_UNHANDLED_SHORTCUT_CHANNEL",
    "POINTER_DOWN_HOST_CHANNEL",
    "RECORDING_CURSOR_CHANNEL",
    "RECORDING_INPUT_CHANNEL",
    "THUMB_PRESS_CHANNEL",
  ]);
  for (const [name, value] of Object.entries(inlined)) {
    assert.equal(value, (GuestProtocol as Record<string, string>)[name], name);
  }
  // Nothing but electron may be required by a sandboxed preload.
  assert.deepEqual([...source.matchAll(/require\("([^"]+)"\)/gu)].map((match) => match[1]), ["electron"]);
});
