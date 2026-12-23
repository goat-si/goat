import { afterEach, beforeEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { item, line } from "../host/fakeHost.ts";
import type { LogLine, TurnItem } from "../host/wire.ts";
import { createDecodeCache } from "./projectThread.ts";
import { createTimelineProjection } from "./timelineProjection.ts";

beforeEach(async () => { await loadWebLocale("ko"); });
afterEach(() => setWebLocaleForTest("en"));

const AT = "2026-12-23T00:00:00Z";
const lines: LogLine[] = [
  line(1, AT, { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null }),
  line(2, AT, { type: "item.completed", runId: "r1", engineLocator: null, item: item("t1", "r1", "a1", AT, { type: "assistant_message", messageId: "m1", text: "hello", streaming: false }) }),
];
const NO_STREAMING = {};

it("projects the log once while text streams and tools run", () => {
  const projection = createTimelineProjection();
  const cache = createDecodeCache();
  const project = () => projection.lines("en", "t1", lines, undefined, cache, false, undefined);
  const first = project();
  expect(first.visibleTurnItems.length).toBeGreaterThan(0);
  const streamed = projection.live(first, "t1", { a2: "wor" }, undefined, undefined);
  expect(projection.live(first, "t1", { a2: "world" }, undefined, undefined)).not.toBe(streamed);
  expect(project()).toBe(first);
  // The context map every row reads keeps its identity across the deltas above.
  expect(projection.itemsById(project().visibleTurnItems)).toBe(projection.itemsById(first.visibleTurnItems));
  expect(projection.itemsById(first.visibleTurnItems).size).toBe(first.visibleTurnItems.length);
});

it("projects the log again when a line arrives or the page language changes", () => {
  const projection = createTimelineProjection();
  const cache = createDecodeCache();
  const en = projection.lines("en", "t1", lines, undefined, cache, false, undefined);
  expect(projection.lines("ko", "t1", lines, undefined, cache, false, undefined)).not.toBe(en);
  const longer = [...lines, line(3, AT, { type: "run.finished", runId: "r1", outcome: "completed" })];
  expect(projection.lines("ko", "t1", longer, undefined, cache, false, undefined).activeRunId).toBeNull();
});

it("rescans the steer facts for a new line or live start, never for a text delta", () => {
  const projection = createTimelineProjection();
  const projected = projection.lines("en", "t1", lines, undefined, createDecodeCache(), false, undefined);
  const firstSeen = new Map() as unknown as Parameters<typeof projection.steerFacts>[5];
  const facts = (running: Record<string, TurnItem> | undefined) => projection.steerFacts("t1", lines, projected.itemOwners, "r1", running, firstSeen, null);
  const idle = facts(undefined);
  projection.live(projected, "t1", { a2: "delta" }, undefined, undefined);
  expect(facts(undefined)).toBe(idle);
  expect(facts({})).not.toBe(idle);
});

it("gives every empty pending list the same optimistic messages", () => {
  const projection = createTimelineProjection();
  expect(projection.optimisticMessages([])).toBe(projection.optimisticMessages(undefined));
  expect(projection.live(projection.lines("en", "t1", [], undefined, undefined, false, undefined), "t1", NO_STREAMING, undefined, undefined).visibleTurnItems).toEqual([]);
});
