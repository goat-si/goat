// Golden wire and policy fixtures (packages/goat2-client/fixtures/golden/): the same JSON vectors the Rust contracts
// (crates/goat2-contracts/tests/golden_fixtures.rs) and Go Pen (pen/internal/ident/golden_test.go) read, run here through
// the phone's production decoder. A vector that passes in one runtime and fails here is drift between the surfaces.
import { describe, expect, it } from "vitest";
import penNodeIdGolden from "../fixtures/golden/pen-node-id.json" with { type: "json" };
import phoneHelloGolden from "../fixtures/golden/phone-hello.json" with { type: "json" };
import { decodePhoneHello } from "./wire.ts";

interface GoldenFile<V> {
  readonly schema: string;
  readonly domain: string;
  readonly vectors: readonly V[];
}

function checkedGolden<V>(raw: unknown, domain: string): GoldenFile<V> {
  const golden = raw as GoldenFile<V>;
  expect(golden.schema).toBe("goat2-golden/1");
  expect(golden.domain).toBe(domain);
  expect(golden.vectors.length).toBeGreaterThan(0);
  return golden;
}

interface NodeIdVector {
  readonly name: string;
  readonly value: string;
  readonly valid: boolean;
}

interface PhoneHelloVector {
  readonly name: string;
  readonly frame: unknown;
  readonly accept: boolean;
  readonly decoded?: unknown;
}

const nodeIds = checkedGolden<NodeIdVector>(penNodeIdGolden, "pen-node-id");
const phoneHellos = checkedGolden<PhoneHelloVector>(phoneHelloGolden, "phone-hello");
const acceptedHello = phoneHellos.vectors.find((vector) => vector.name === "minimal");

describe("golden pen-node-id", () => {
  it.each(nodeIds.vectors.map((vector) => [vector.name, vector] as const))("%s", (_name, vector) => {
    const frame = { ...(acceptedHello?.frame as Record<string, unknown>), phoneId: vector.value };
    expect(decodePhoneHello(frame) !== undefined).toBe(vector.valid);
  });
});

describe("golden phone-hello", () => {
  it.each(phoneHellos.vectors.map((vector) => [vector.name, vector] as const))("%s", (_name, vector) => {
    const decoded = decodePhoneHello(vector.frame);
    if (!vector.accept) {
      expect(decoded).toBeUndefined();
      return;
    }
    expect(decoded).toEqual(vector.decoded);
  });
});
