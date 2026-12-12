import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  SLOT_CARDINALITY,
  SLOT_IDS,
  gateFeature,
  parseWhen,
  selectForSlot,
  slotRegistrations,
  slotTable,
  validateFeatureManifest,
  whenMatches,
  type FeatureManifest,
} from "./index.ts";

function manifest(overrides: Partial<Record<keyof FeatureManifest, unknown>> = {}): Record<string, unknown> {
  return {
    id: "goat.sample",
    manifestVersion: 1,
    requires: { hostCapabilities: [], contractsMin: 0 },
    surfaces: { desktop: true, web: true },
    slots: [{ slot: "thread.sidePanel", when: "panel=bot" }],
    load: () => Promise.resolve({ default: { slots: {} } }),
    budget: { entryBytes: 0, chunkGzipMax: 1000, idleTimers: 0 },
    ...overrides,
  };
}

describe("slot ids", () => {
  it("are the seven slots, each with a cardinality", () => {
    assert.deepEqual([...SLOT_IDS], [
      "thread.sidePanel", "thread.stage", "composer.chip", "timeline.itemRenderer", "settings.section", "palette.command", "sidebar.section",
    ]);
    for (const slot of SLOT_IDS) assert.ok(SLOT_CARDINALITY[slot] === "one" || SLOT_CARDINALITY[slot] === "many");
  });
});

describe("when", () => {
  it("parses the three forms and refuses anything else", () => {
    assert.deepEqual(parseWhen("bot"), { kind: "set", key: "bot" });
    assert.deepEqual(parseWhen("!bot"), { kind: "unset", key: "bot" });
    assert.deepEqual(parseWhen("item=mcp-app"), { kind: "equals", key: "item", value: "mcp-app" });
    for (const bad of ["", "!", "=x", "a=", "a b", "a==b", "a=b=c", "1a", "a&&b", "a||b", "window.x()"]) assert.equal(parseWhen(bad), null, bad);
  });

  it("matches against the slot context", () => {
    assert.equal(whenMatches(undefined, {}), true);
    assert.equal(whenMatches("bot", { bot: true }), true);
    assert.equal(whenMatches("bot", { bot: "" }), false);
    assert.equal(whenMatches("bot", { bot: false }), false);
    assert.equal(whenMatches("!bot", {}), true);
    assert.equal(whenMatches("!bot", { bot: "b1" }), false);
    assert.equal(whenMatches("item=mcp-app", { item: "mcp-app" }), true);
    assert.equal(whenMatches("item=mcp-app", { item: "html-render" }), false);
    assert.equal(whenMatches("item=true", { item: true }), false);
    assert.equal(whenMatches("toString", {}), false);
    assert.equal(whenMatches("a b", { "a b": true }), false);
  });
});

describe("slot selection", () => {
  const a = { id: "goat.a", surfaces: { desktop: true as const, web: true as const }, slots: [{ slot: "composer.chip" as const, order: 5 }, { slot: "thread.stage" as const, when: "mode=media" }] };
  const b = { id: "goat.b", surfaces: { web: true as const }, slots: [{ slot: "composer.chip" as const }] };
  const c = { id: "goat.c", surfaces: { desktop: true as const }, slots: [{ slot: "composer.chip" as const, order: 5 }, { slot: "thread.stage" as const, when: "mode=other" }] };

  it("orders by order, then id, and filters by surface and condition", () => {
    assert.deepEqual(slotRegistrations([c, b, a], "composer.chip", "desktop", {}).map((e) => e.manifest.id), ["goat.a", "goat.c"]);
    assert.deepEqual(slotRegistrations([c, b, a], "composer.chip", "web", {}).map((e) => e.manifest.id), ["goat.b", "goat.a"]);
    assert.deepEqual(slotRegistrations([a, c], "thread.stage", "desktop", { mode: "media" }).map((e) => e.manifest.id), ["goat.a"]);
    assert.deepEqual(slotRegistrations([a, c], "thread.stage", "mobile", { mode: "media" }), []);
  });

  it("renders one registration in a one slot and all in a many slot", () => {
    const stageA = { ...a, slots: [{ slot: "thread.stage" as const, order: 2 }] };
    const stageC = { ...c, slots: [{ slot: "thread.stage" as const, order: 1 }] };
    assert.deepEqual(selectForSlot([stageA, stageC], "thread.stage", "desktop", {}).map((e) => e.manifest.id), ["goat.c"]);
    assert.equal(selectForSlot([c, b, a], "composer.chip", "desktop", {}).length, 2);
  });

  it("tables every slot's ids whatever the surface or condition", () => {
    const table = slotTable([c, b, a]);
    assert.deepEqual(table["composer.chip"], ["goat.b", "goat.a", "goat.c"]);
    assert.deepEqual(table["thread.stage"], ["goat.a", "goat.c"]);
    assert.deepEqual(table["sidebar.section"], []);
  });
});

describe("capability gate", () => {
  const hello = { capabilities: new Set(["artifacts", "forge"]), contractsVersion: 1 };
  it("lets a feature that requires nothing through before the host answers", () => {
    assert.deepEqual(gateFeature({ hostCapabilities: [], contractsMin: 0 }, null), { status: "ready" });
  });
  it("waits for the host when the feature requires something", () => {
    assert.deepEqual(gateFeature({ hostCapabilities: ["artifacts"], contractsMin: 0 }, null), { status: "unknown" });
    assert.deepEqual(gateFeature({ hostCapabilities: [], contractsMin: 1 }, null), { status: "unknown" });
  });
  it("is ready when every capability is on and the contracts version is high enough", () => {
    assert.deepEqual(gateFeature({ hostCapabilities: ["artifacts", "forge"], contractsMin: 1 }, hello), { status: "ready" });
  });
  it("names what is missing when the host is too old", () => {
    assert.deepEqual(gateFeature({ hostCapabilities: ["artifacts", "mediaStudio"], contractsMin: 0 }, hello), {
      status: "host-too-old", missingCapabilities: ["mediaStudio"], contractsMin: 0, hostContractsVersion: 1,
    });
    assert.deepEqual(gateFeature({ hostCapabilities: [], contractsMin: 2 }, hello), {
      status: "host-too-old", missingCapabilities: [], contractsMin: 2, hostContractsVersion: 1,
    });
  });
});

describe("manifest validation", () => {
  it("accepts a valid manifest", () => {
    assert.deepEqual(validateFeatureManifest(manifest(), { folder: "sample", hostedSlots: new Set(["thread.sidePanel"]) }), []);
  });

  it("refuses each broken rule", () => {
    const cases: Array<[Record<string, unknown>, RegExp]> = [
      [manifest({ id: "sample" }), /id must be goat/],
      [manifest({ id: "goat.Other" }), /id must be goat/],
      [manifest({ manifestVersion: 2 }), /manifestVersion/],
      [manifest({ requires: { hostCapabilities: ["a", "a"], contractsMin: 0 } }), /twice/],
      [manifest({ requires: { hostCapabilities: ["a-b"], contractsMin: 0 } }), /invalid entry/],
      [manifest({ requires: { hostCapabilities: [], contractsMin: -1 } }), /contractsMin/],
      [manifest({ requires: { hostCapabilities: [], contractsMin: 1.5 } }), /contractsMin/],
      [manifest({ surfaces: {} }), /at least one surface/],
      [manifest({ surfaces: { web: false } }), /must be true or absent/],
      [manifest({ surfaces: { tv: true } }), /unknown surface/],
      [manifest({ slots: [] }), /at least one/],
      [manifest({ slots: [{ slot: "thread.header" }] }), /not a slot id/],
      [manifest({ slots: [{ slot: "thread.sidePanel", when: "a && b" }] }), /is not key/],
      [manifest({ slots: [{ slot: "thread.sidePanel", order: 0.5 }] }), /order/],
      [manifest({ slots: [{ slot: "thread.sidePanel" }, { slot: "thread.sidePanel" }] }), /repeats/],
      [manifest({ load: "./x.tsx" }), /load must be a function/],
      [manifest({ budget: { entryBytes: 10, chunkGzipMax: 1, idleTimers: 0 } }), /entryBytes must be 0/],
      [manifest({ budget: { entryBytes: 0, chunkGzipMax: 1, idleTimers: 1 } }), /idleTimers must be 0/],
      [manifest({ budget: { entryBytes: 0, chunkGzipMax: 0, idleTimers: 0 } }), /chunkGzipMax/],
      [manifest({ budget: { entryBytes: 0, chunkGzipMax: 1, idleTimers: 0, wireScenarios: ["Bad Name"] } }), /wireScenarios/],
      [{ ...manifest(), extra: true }, /unknown field extra/],
    ];
    for (const [value, pattern] of cases) {
      const problems = validateFeatureManifest(value);
      assert.ok(problems.some((p) => pattern.test(p)), JSON.stringify(value.slots ?? value.id) + " -> " + JSON.stringify(problems));
    }
  });

  it("ties the id to the folder and refuses slots the shell does not host", () => {
    assert.match(validateFeatureManifest(manifest(), { folder: "other" }).join("\n"), /must be goat.other/);
    assert.match(validateFeatureManifest(manifest(), { hostedSlots: new Set(["thread.stage"]) }).join("\n"), /has no host in the app shell/);
  });
});
