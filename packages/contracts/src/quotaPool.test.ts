import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

import {
  ForwardCompatibleArray,
  IsoDateTime,
  NonNegativeInt,
  TrimmedNonEmptyString,
} from "./baseSchemas.ts";
import { ProviderDriverKind } from "./providerInstance.ts";
import {
  quotaWindowToUsageWindow,
  ServerProviderUsageLimits,
  ServerProviderUsageWindow,
  UsageLimitSourceSnapshots,
} from "./providerUsageLimits.ts";
import { QuotaPool, QuotaWindow } from "./quotaPool.ts";
import { UsageLimitSourceId } from "./usageLimitSourceId.ts";

const at = "2026-10-21T03:00:00.000Z";
const resetAt = "2026-10-21T08:00:00.000Z";
const burst = {
  id: "5h",
  kind: "burst_5h",
  label: "5 hours",
  usedPercent: 42,
  resetsAt: resetAt,
  windowSeconds: 18_000,
  source: "header",
  observedAt: at,
} satisfies QuotaWindow;

const pool = {
  schema: "ocx.quota-pool/1",
  producer: { version: "2.89.0", role: "hub", homeId: "home-fixture" },
  generatedAt: at,
  providers: [
    {
      provider: "openai",
      accounts: [
        {
          provider: "openai",
          driver: "codex",
          accountRef: "sha256:codex-fixture",
          state: "available",
          windows: [burst],
        },
      ],
      pooled: { windows: [burst], headroom: 58, nextResetAt: resetAt },
    },
  ],
} satisfies QuotaPool;

// Frozen pre-quota-pool schemas: using the current window/source here would hide compatibility breaks.
const LegacyWindow = Schema.Struct({
  id: TrimmedNonEmptyString,
  kind: Schema.Literals(["session", "weekly", "monthly", "other"]),
  label: TrimmedNonEmptyString,
  usedPercent: Schema.Number.check(Schema.isBetween({ minimum: 0, maximum: 100 })),
  resetsAt: Schema.optional(IsoDateTime),
  windowDurationMins: Schema.optional(NonNegativeInt),
});
const LegacyLimits = Schema.Struct({
  checkedAt: IsoDateTime,
  windows: ForwardCompatibleArray(LegacyWindow),
});
const LegacySources = ForwardCompatibleArray(
  Schema.Struct({
    id: UsageLimitSourceId,
    kind: Schema.Literal("cliproxy"),
    label: TrimmedNonEmptyString,
    checkedAt: IsoDateTime,
    accounts: ForwardCompatibleArray(
      Schema.Struct({
        id: TrimmedNonEmptyString,
        driver: ProviderDriverKind,
        usageLimits: LegacyLimits,
      }),
    ),
  }),
);

const poolCodec = Schema.toCodecJson(QuotaPool);
const decodePool = Schema.decodeUnknownEffect(poolCodec);
const decodeWindow = Schema.decodeUnknownEffect(QuotaWindow);
const decodeUsageWindow = Schema.decodeUnknownEffect(ServerProviderUsageWindow);
const decodeLegacyWindow = Schema.decodeUnknownEffect(LegacyWindow);
const decodeSources = Schema.decodeUnknownEffect(UsageLimitSourceSnapshots);
const encodeSources = Schema.encodeEffect(Schema.toCodecJson(UsageLimitSourceSnapshots));
const decodeLegacySources = Schema.decodeUnknownEffect(LegacySources);

describe("QuotaPool wire compatibility", () => {
  it.effect(
    "drops unknown window kinds and account states and rejects unsupported wire versions",
    () =>
      Effect.gen(function* () {
        const openai = pool.providers[0]!;
        const account = openai.accounts[0]!;
        const unknown = { ...burst, kind: "future_window" };
        const decoded = yield* decodePool({
          ...pool,
          providers: [
            {
              ...openai,
              accounts: [
                { ...account, windows: [unknown, ...account.windows] },
                { ...account, state: "future_state" },
              ],
              pooled: { ...openai.pooled, windows: [unknown, burst] },
            },
            { provider: "future-envelope", accounts: [], pooled: { kind: "future_pool" } },
          ],
        });
        expect(decoded).toEqual(pool);
        expect(
          yield* decodePool({ ...pool, schema: "ocx.quota-pool/2" }).pipe(Effect.isFailure),
        ).toBe(true);
        for (const usedPercent of [-1, 101]) {
          expect(yield* decodeWindow({ ...burst, usedPercent }).pipe(Effect.isFailure)).toBe(true);
        }
      }),
  );

  it.effect("keeps old windows, ForwardCompatibleArray sources, and routed limits decodable across versions", () =>
    Effect.gen(function* () {
      const legacy = { id: "5h", kind: "session", label: "5 hours", usedPercent: 42 };
      expect(yield* decodeUsageWindow(legacy)).toEqual(legacy);
      const mapped = quotaWindowToUsageWindow({ ...burst, scopeModel: "family:opus" });
      expect(yield* decodeLegacyWindow(mapped)).toEqual({
        ...legacy,
        resetsAt: resetAt,
        windowDurationMins: 300,
      });

      const legacySource = {
        id: "legacy-source",
        kind: "cliproxy",
        label: "Legacy source",
        checkedAt: at,
        accounts: [
          {
            id: "opaque-fixture",
            driver: "codex",
            usageLimits: {
              checkedAt: at,
              windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 60 }],
            },
          },
        ],
      };
      const opencodex = { ...legacySource, id: "opencodex-home", kind: "opencodex" };
      const current = yield* decodeSources([legacySource, opencodex]);
      expect(yield* decodeLegacySources(yield* encodeSources(current))).toEqual([legacySource]);

      const decodeCurrentLimits = Schema.decodeUnknownEffect(
        Schema.toCodecJson(ServerProviderUsageLimits),
      );
      const decodeLegacyLimits = Schema.decodeUnknownEffect(LegacyLimits);
      const routed = {
        checkedAt: at,
        windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 100, exhausted: false }],
        quotaPoolRoute: { provider: "openai", openCodexVersion: "2.86.0" },
        localAccount: { checkedAt: at, windows: [], resetCredits: { availableCount: 1 }, redeemable: false },
      };
      expect((yield* decodeLegacyLimits(routed)).windows.map((w) => w.usedPercent)).toEqual([100]);
      expect((yield* decodeCurrentLimits(routed)).localAccount?.redeemable).toBe(false);
    }),
  );
});
