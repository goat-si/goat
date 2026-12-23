import { EnvironmentId, compareGoatBotHomeClaims, type GoatBotHomeClaim } from "@goat2/contracts";
import { describe, expect, it, vi } from "vitest";

import {
  newGoatBotHomeClaim,
  pickGoatBotHomeCandidate,
  resolveGoatBotHome,
  type GoatBotHomeResolution,
  type GoatBotHomeTarget,
} from "./home.ts";

const a = EnvironmentId.make("a");
const b = EnvironmentId.make("b");
const c = EnvironmentId.make("c");
const claim = (environmentId = a, claimedAt = 100, claimId = "claim-a"): GoatBotHomeClaim => ({
  environmentId,
  claimedAt,
  claimId,
});
const target = (
  environmentId = a,
  overrides: Partial<GoatBotHomeTarget> = {},
): GoatBotHomeTarget => ({
  environmentId,
  connected: true,
  supportsHome: true,
  supportsBot: true,
  settingsLoaded: true,
  home: null,
  ...overrides,
});
const resolved = (winner = claim(), staleTargetIds = [b, c]): GoatBotHomeResolution => ({
  state: "claimed",
  claim: winner,
  homeKnown: true,
  homeConnected: true,
  homeSupportsBot: true,
  staleTargetIds,
});

describe("resolveGoatBotHome", () => {
  it("waits for every connected supporting snapshot even when another has a claim", () => {
    expect(
      resolveGoatBotHome({
        targets: [
          target(a, { home: claim() }),
          target(b, { settingsLoaded: false, home: claim(b, 200) }),
        ],
      }),
    ).toEqual({ state: "unknown" });
  });

  it("ignores loading targets that are disconnected or do not support home", () => {
    expect(
      resolveGoatBotHome({
        targets: [
          target(a),
          target(b, { connected: false, settingsLoaded: false }),
          target(c, { supportsHome: false, settingsLoaded: false }),
        ],
      }),
    ).toEqual({ state: "unclaimed" });
  });

  it("resolves empty and loaded null snapshots as unclaimed", () => {
    expect(resolveGoatBotHome({ targets: [] })).toEqual({ state: "unclaimed" });
    expect(resolveGoatBotHome({ targets: [target(a), target(b)] })).toEqual({ state: "unclaimed" });
  });

  it("selects the greatest timestamp and reports null and older connected snapshots as stale", () => {
    const winner = claim(b, 200);
    expect(
      resolveGoatBotHome({
        targets: [target(a, { home: claim() }), target(b, { home: winner }), target(c)],
      }),
    ).toEqual({
      state: "claimed",
      claim: winner,
      homeKnown: true,
      homeConnected: true,
      homeSupportsBot: true,
      staleTargetIds: [a, c],
    });
  });

  it("breaks equal timestamps by claim id independent of target order", () => {
    const winner = claim(b, 100, "z");
    const targets = [target(a, { home: claim(a, 100, "a") }), target(b, { home: winner })];
    expect(resolveGoatBotHome({ targets })).toEqual(resolved(winner, [a]));
    expect(resolveGoatBotHome({ targets: targets.toReversed() })).toEqual(resolved(winner, [a]));
  });

  it("ignores unsupported claims and never writes to unsupported or disconnected stale targets", () => {
    const winner = claim();
    expect(
      resolveGoatBotHome({
        targets: [
          target(a, { home: winner }),
          target(b, { supportsHome: false, home: claim(b, 500) }),
          target(c, { connected: false }),
        ],
      }),
    ).toEqual(resolved(winner, []));
  });

  it("compares values rather than snapshot object identity", () => {
    expect(
      resolveGoatBotHome({
        targets: [target(a, { home: claim() }), target(b, { home: { ...claim() } })],
      }),
    ).toEqual(resolved(claim(), []));
  });

  it("marks different home values stale even if their timestamp and claim id match", () => {
    expect(
      resolveGoatBotHome({
        targets: [target(a, { home: claim() }), target(b, { home: claim(b) })],
      }),
    ).toEqual(resolved(claim(), [b]));
  });

  it("retains a loaded offline winner and reports its connectivity separately", () => {
    const winner = claim(b, 200);
    expect(
      resolveGoatBotHome({
        targets: [target(a, { home: claim() }), target(b, { connected: false, home: winner })],
      }),
    ).toEqual({
      state: "claimed",
      claim: winner,
      homeKnown: true,
      homeConnected: false,
      homeSupportsBot: true,
      staleTargetIds: [a],
    });
  });

  it("reports an absent home as offline with unknown bot support", () => {
    expect(resolveGoatBotHome({ targets: [target(a, { home: claim(b) })] })).toEqual({
      state: "claimed",
      claim: claim(b),
      homeKnown: false,
      homeConnected: false,
      homeSupportsBot: false,
      staleTargetIds: [],
    });
  });

  it("does not require bot support to relay claims, and reports home bot support", () => {
    expect(
      resolveGoatBotHome({
        targets: [
          target(a, { supportsBot: false, home: claim() }),
          target(b, { supportsBot: false }),
        ],
      }),
    ).toEqual({
      state: "claimed",
      claim: claim(),
      homeKnown: true,
      homeConnected: true,
      homeSupportsBot: false,
      staleTargetIds: [b],
    });
  });
});

describe("newGoatBotHomeClaim", () => {
  it("uses injected time and identity for an initial claim", () => {
    const randomId = vi.fn(() => "new");
    expect(
      newGoatBotHomeClaim({ environmentId: b, now: 123, observedMax: null, randomId }),
    ).toEqual(claim(b, 123, "new"));
    expect(randomId).toHaveBeenCalledTimes(1);
  });

  it("advances a future observed claim when this client's clock is behind", () => {
    const future = claim(a, 50_000);
    const next = newGoatBotHomeClaim({
      environmentId: b,
      now: 100,
      observedMax: future,
      randomId: () => "a",
    });
    expect(next.claimedAt).toBe(50_001);
    expect(compareGoatBotHomeClaims(next, future)).toBeGreaterThan(0);
  });

  it("keeps advancing when the clock rolls backwards between changes", () => {
    const first = newGoatBotHomeClaim({
      environmentId: a,
      now: 1000,
      observedMax: null,
      randomId: () => "first",
    });
    const next = newGoatBotHomeClaim({
      environmentId: b,
      now: 800,
      observedMax: first,
      randomId: () => "next",
    });
    expect(next.claimedAt).toBe(1001);
  });

  it("clamps timestamps to safe nonnegative integers", () => {
    expect(
      newGoatBotHomeClaim({
        environmentId: a,
        now: Number.MAX_SAFE_INTEGER + 100,
        observedMax: null,
        randomId: () => "max",
      }).claimedAt,
    ).toBe(Number.MAX_SAFE_INTEGER);
    expect(
      newGoatBotHomeClaim({
        environmentId: a,
        now: 0,
        observedMax: claim(a, Number.MAX_SAFE_INTEGER),
        randomId: () => "max",
      }).claimedAt,
    ).toBe(Number.MAX_SAFE_INTEGER);
    expect(
      newGoatBotHomeClaim({
        environmentId: a,
        now: -100,
        observedMax: null,
        randomId: () => "zero",
      }).claimedAt,
    ).toBe(0);
    expect(
      newGoatBotHomeClaim({
        environmentId: a,
        now: 123.9,
        observedMax: null,
        randomId: () => "integer",
      }).claimedAt,
    ).toBe(123);
  });
});

describe("pickGoatBotHomeCandidate", () => {
  it("prefers an eligible known bot over the primary and input order", () => {
    expect(
      pickGoatBotHomeCandidate({
        targets: [target(a), target(b), target(c)],
        knownBotEnvironmentId: c,
        primaryEnvironmentId: b,
      }),
    ).toBe(c);
  });

  it.each([{ connected: false }, { supportsHome: false }, { supportsBot: false }])(
    "falls back to primary when the known bot is ineligible: %j",
    (overrides) => {
      expect(
        pickGoatBotHomeCandidate({
          targets: [target(a), target(b), target(c, overrides)],
          knownBotEnvironmentId: c,
          primaryEnvironmentId: b,
        }),
      ).toBe(b);
    },
  );

  it("never picks a remote by itself while the primary cannot run the bot", () => {
    expect(
      pickGoatBotHomeCandidate({
        targets: [target(c), target(b, { supportsBot: false }), target(a)],
        knownBotEnvironmentId: b,
        primaryEnvironmentId: b,
      }),
    ).toBeNull();
  });

  it("uses stable input order on a client with no primary", () => {
    expect(
      pickGoatBotHomeCandidate({
        targets: [target(c), target(a)],
        knownBotEnvironmentId: null,
        primaryEnvironmentId: null,
      }),
    ).toBe(c);
  });

  it("does not require loaded settings for eligibility", () => {
    expect(
      pickGoatBotHomeCandidate({
        targets: [target(a, { settingsLoaded: false })],
        knownBotEnvironmentId: null,
        primaryEnvironmentId: null,
      }),
    ).toBe(a);
  });

  it("returns null when no target is eligible", () => {
    expect(
      pickGoatBotHomeCandidate({ targets: [], knownBotEnvironmentId: a, primaryEnvironmentId: b }),
    ).toBeNull();
    expect(
      pickGoatBotHomeCandidate({
        targets: [
          target(a, { connected: false }),
          target(b, { supportsHome: false }),
          target(c, { supportsBot: false }),
        ],
        knownBotEnvironmentId: a,
        primaryEnvironmentId: b,
      }),
    ).toBeNull();
  });
});

describe("explicit home move targets", () => {
  it.each([true, false])(
    "replicates an offline home claim without moving it (known: %s)",
    (known) => {
      const winner = claim(b);
      const targets = [
        target(a, { home: winner }),
        target(c),
        ...(known ? [target(b, { home: winner, connected: false })] : []),
      ];
      const resolution = resolveGoatBotHome({ targets });
      expect(resolution).toMatchObject({
        state: "claimed",
        homeKnown: known,
        homeConnected: false,
        claim: winner,
      });
    },
  );
});
