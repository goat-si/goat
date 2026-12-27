import { OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import * as Schema from "effect/Schema";

import type { EncodedTurnItem } from "./childSubagentRows.ts";
import { withWorkflowFacts } from "./workflowItems.ts";

// v1 wire JSON (ISO date strings) -> v1 types, the same codec v1 uses for JSON payloads.
const decode = Schema.decodeUnknownExit(Schema.toCodecJson(OrchestrationV2ProjectedTurnItem));

/**
 * Decoded items of one timeline by item key, reused while the item's encoded form is unchanged. Projecting the lines
 * runs once per new log line and used to decode every item again with v1's schema: with 2,000 items loaded that was
 * most of an appended turn's cost (docs/lanes/goat2_ts_web_perf.md). A reused item also keeps its identity, so v1's
 * incremental timeline entries rebuild only the rows that changed.
 */
export type DecodeCache = Map<
  string,
  { readonly encoded: EncodedTurnItem; readonly sourceThreadId: string; readonly value: OrchestrationV2ProjectedTurnItem }
>;
export const createDecodeCache = (): DecodeCache => new Map();

/** Structural equality of wire JSON (plain objects, arrays, primitives); anything else compares by identity. */
function sameWireData(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) if (!sameWireData(a[i], b[i])) return false;
    return true;
  }
  if (Array.isArray(b)) return false;
  const pa = Object.getPrototypeOf(a);
  const pb = Object.getPrototypeOf(b);
  if ((pa !== Object.prototype && pa !== null) || (pb !== Object.prototype && pb !== null)) return false;
  const ra = a as Record<string, unknown>;
  const rb = b as Record<string, unknown>;
  const keys = Object.keys(ra);
  if (keys.length !== Object.keys(rb).length) return false;
  for (const key of keys) if (!Object.hasOwn(rb, key) || !sameWireData(ra[key], rb[key])) return false;
  return true;
}

export function decodeInto(
  threadId: string,
  order: ReadonlyArray<EncodedTurnItem>,
  firstPosition: number,
  visibleTurnItems: OrchestrationV2ProjectedTurnItem[],
  undecodable: { itemId: string; message: string }[],
  cache?: DecodeCache,
) {
  order.forEach((item, i) => {
    const position = firstPosition + i;
    const hit = cache?.get(item.id);
    if (cache && hit && hit.sourceThreadId === threadId && sameWireData(hit.encoded, item)) {
      const value = hit.value.position === position ? hit.value : ({ ...hit.value, position } as OrchestrationV2ProjectedTurnItem);
      if (value !== hit.value) cache.set(item.id, { ...hit, value });
      visibleTurnItems.push(value);
      return;
    }
    const exit = decode({ position, visibility: "local", sourceThreadId: threadId, sourceItemId: item.id, item });
    if (exit._tag === "Success") {
      const value = withWorkflowFacts(item, exit.value);
      visibleTurnItems.push(value);
      cache?.set(item.id, { encoded: item, sourceThreadId: threadId, value });
    } else {
      cache?.delete(item.id);
      undecodable.push({ itemId: item.id, message: String(exit.cause) });
    }
  });
}
