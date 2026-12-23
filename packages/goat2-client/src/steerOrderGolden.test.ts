// Shared golden vectors with crates/goat2-client-core: crates/goat2-client-core/src/steer_order/parity_vectors.json runs
// here through @goat2/contracts-rs steerOrder.ts, which hostStore.ts marks its views with, and in Rust through
// crates/goat2-client-core/src/steer_order/tests.rs.
import {
  orderAroundSteers,
  steerOrderFacts,
  withFirstSeen,
  type FirstSeen,
  type LogLine,
  type SteerBirth,
  type SteerOrderKeys,
  type TurnItem,
} from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { openSharedGolden } from "./testing/sharedGolden.test-utils.ts";

type Mark = readonly [afterSeq: number, tick: number];
type Birth = readonly [id: string, seen: Mark | null, line: Mark | null, atMs: number | null];
type Row = readonly [steerId: string | null, itemId: string | null, runId: string | null];

interface SteerVector {
  readonly phone: boolean;
  readonly lines: readonly LogLine[];
  readonly ops: readonly (readonly [caughtUp: boolean, lastSeq: number | null, key: string])[];
  readonly running: Readonly<Record<string, TurnItem>>;
  readonly activeRunId: string | null;
  readonly rows: readonly Row[];
  readonly firstSeen: { readonly tick: number; readonly marks: readonly (readonly [key: string, afterSeq: number, tick: number])[] } | null;
  readonly items: readonly Birth[];
  readonly steers: readonly Birth[];
  readonly order: readonly number[] | null;
}

const PHONE: SteerOrderKeys = { item: (itemId, runId) => "item:" + (runId ?? "") + "\u0000" + itemId, message: (inputId) => [inputId] };
const WEB: SteerOrderKeys = {
  item: (itemId, runId) => (runId ?? "-") + "|" + itemId,
  message: (inputId, requestId, runId) => [requestId ? "req:" + requestId : inputId, ...(runId === null ? [] : ["run:" + runId + ":" + inputId])],
  sent: (requestId) => "req:" + requestId,
};

const births = (facts: ReadonlyMap<string, SteerBirth>): readonly Birth[] =>
  [...facts].map(([id, birth]): Birth => [id, birth.seen, birth.line, birth.atMs]).sort((a, b) => (a[0] < b[0] ? -1 : 1));

const { value: vectors } = await openSharedGolden<readonly SteerVector[]>("src/steer_order/parity_vectors.json");

describe("steer order golden vectors (shared with crates/goat2-client-core)", () => {
  it.each(vectors.map((vector, index) => [index, vector] as const))("case %i", (_index, vector) => {
    let firstSeen: FirstSeen | undefined;
    for (const [caughtUp, lastSeq, key] of vector.ops) {
      const view = { caughtUp, lines: lastSeq === null ? [] : [{ seq: lastSeq }], firstSeen };
      firstSeen = withFirstSeen(view, key).firstSeen;
    }
    const marks = firstSeen && { tick: firstSeen.tick, marks: Object.entries(firstSeen.marks).map(([key, mark]) => [key, ...mark]) };
    expect(marks ?? null).toEqual(vector.firstSeen);

    const facts = steerOrderFacts([
      { lines: vector.lines, keys: vector.phone ? PHONE : WEB, activeRunId: vector.activeRunId, running: vector.running, firstSeen },
    ]);
    expect(births(facts.items)).toEqual(vector.items);
    expect(births(facts.steers)).toEqual(vector.steers);

    const rows = orderAroundSteers(vector.rows, facts, {
      steerId: (row) => row[0],
      itemId: (row) => row[1],
      runId: (row) => row[2],
      activeRunId: vector.activeRunId,
    });
    expect(rows === vector.rows ? null : rows.map((row) => vector.rows.indexOf(row))).toEqual(vector.order);
  });
});
