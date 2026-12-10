import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

import { ServerProvider } from "./server.ts";

// Moved from providerHomeRequest.test.ts when the dead provider Home request contract was deleted:
// ServerProvider.homeRoute itself is still live.
const providerCodec = Schema.toCodecJson(ServerProvider);
const decodeProvider = Schema.decodeUnknownSync(providerCodec);
const encodeProvider = Schema.encodeSync(providerCodec);

describe("ServerProvider homeRoute", () => {
  it.effect(
    "round-trips an observed Pi Home endpoint while accepting older snapshots without Home fields",
    () =>
      Effect.sync(() => {
        const old = {
          instanceId: "pi",
          driver: "pi",
          enabled: true,
          installed: true,
          version: "fixture",
          status: "ready",
          auth: { status: "unknown" },
          checkedAt: "2026-10-27T00:00:00.000Z",
          models: [],
        };
        expect(decodeProvider(old).homeRoute).toBeUndefined();
        const observed = { modelRoute: "opencodex", effectiveBaseUrl: "http://127.0.0.1:10100/v1" };
        const result = decodeProvider(
          JSON.parse(
            JSON.stringify(encodeProvider(decodeProvider({ ...old, homeRoute: observed }))),
          ),
        );
        expect(result.homeRoute).toEqual(observed);
        expect(() => decodeProvider({ ...old, homeRoute: { modelRoute: "future" } })).toThrow();
      }),
  );
});
