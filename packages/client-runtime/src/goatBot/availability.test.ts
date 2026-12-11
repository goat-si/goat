import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  canSendToGoatBot,
  environmentSupportsChannelLedger,
  goatBotDiagnosticsHome,
  goatBotHomeReadBack,
  goatBotRefusedBy,
  goatBotRefusedText,
  resolveGoatBotRemoval,
  pickGoatBotEnvironment,
  resolveGoatBotAvailability,
  resolveGoatBotHomeSelection,
  type GoatBotEnvironmentInput,
} from "./availability.ts";

const primary = EnvironmentId.make("primary");
const remote = EnvironmentId.make("remote-computer-id");
const botThread = ThreadId.make("bot");

const env = (
  environmentId: EnvironmentId,
  overrides: Partial<GoatBotEnvironmentInput> = {},
): GoatBotEnvironmentInput => ({
  environmentId,
  connected: true,
  supportsChannelLedger: true,
  primary: environmentId === primary,
  ...overrides,
});

describe("pickGoatBotEnvironment", () => {
  it("prefers the known bot's machine, then the primary", () => {
    const both = [env(remote), env(primary)];
    expect(
      pickGoatBotEnvironment(both, { environmentId: remote, threadId: botThread })?.environmentId,
    ).toBe(remote);
    expect(pickGoatBotEnvironment(both, null)?.environmentId).toBe(primary);
  });

  it("does not move the bot to a remote when the primary lacks it", () => {
    const environments = [env(primary, { supportsChannelLedger: false }), env(remote)];
    expect(pickGoatBotEnvironment(environments, null)?.environmentId).toBe(primary);
    expect(
      resolveGoatBotAvailability({ environments, botRef: null, ensure: { state: "idle" } }),
    ).toEqual({ kind: "unsupported" });
  });

  it("takes the first supporting machine on a client with no primary", () => {
    const hosted = [
      env(primary, { primary: false, supportsChannelLedger: false }),
      env(remote, { primary: false }),
    ];
    expect(pickGoatBotEnvironment(hosted, null)?.environmentId).toBe(remote);
  });
});

describe("resolveGoatBotAvailability", () => {
  const confirmed = {
    state: "confirmed",
    bot: { environmentId: primary, threadId: botThread },
  } as const;

  it("is unsupported when no machine offers GOAT Bot", () => {
    expect(
      resolveGoatBotAvailability({
        environments: [env(primary, { supportsChannelLedger: false })],
        botRef: null,
        ensure: { state: "idle" },
      }),
    ).toEqual({ kind: "unsupported" });
  });

  it("stops being ready when the known bot's machine loses support", () => {
    expect(
      resolveGoatBotAvailability({
        environments: [env(primary, { supportsChannelLedger: false })],
        botRef: confirmed.bot,
        ensure: confirmed,
      }),
    ).toEqual({ kind: "unsupported" });
  });

  it("reports an offline machine", () => {
    expect(
      resolveGoatBotAvailability({
        environments: [env(primary, { connected: false })],
        botRef: confirmed.bot,
        ensure: confirmed,
      }),
    ).toEqual({ kind: "offline", environmentId: primary });
  });

  it("waits for the server to confirm a remembered bot on this connection", () => {
    expect(
      resolveGoatBotAvailability({
        environments: [env(primary)],
        botRef: confirmed.bot,
        ensure: { state: "idle" },
      }),
    ).toEqual({ kind: "connecting", environmentId: primary });
    expect(
      resolveGoatBotAvailability({
        environments: [env(primary)],
        botRef: confirmed.bot,
        ensure: confirmed,
      }),
    ).toEqual({ kind: "ready", bot: confirmed.bot });
  });

  it("surfaces a busy global agent and failures", () => {
    expect(
      resolveGoatBotAvailability({
        environments: [env(primary)],
        botRef: null,
        ensure: { state: "legacy_active" },
      }),
    ).toEqual({ kind: "legacy_active", environmentId: primary });
    expect(
      resolveGoatBotAvailability({
        environments: [env(primary)],
        botRef: null,
        ensure: { state: "failed", message: "Nope" },
      }),
    ).toEqual({ kind: "error", environmentId: primary, message: "Nope" });
  });

  it("allows sending only when ready and permitted", () => {
    const ready = resolveGoatBotAvailability({
      environments: [env(primary)],
      botRef: confirmed.bot,
      ensure: confirmed,
    });
    expect(canSendToGoatBot(ready, true)).toBe(true);
    expect(canSendToGoatBot(ready, false)).toBe(false);
    expect(canSendToGoatBot({ kind: "connecting", environmentId: primary }, true)).toBe(false);
  });
});

describe("environmentSupportsChannelLedger", () => {
  it("treats a server that does not advertise channels as unsupported", () => {
    expect(environmentSupportsChannelLedger(undefined)).toBe(false);
    expect(environmentSupportsChannelLedger({ repositoryIdentity: true })).toBe(false);
    expect(
      environmentSupportsChannelLedger({ repositoryIdentity: true, channelLedger: false }),
    ).toBe(false);
    expect(
      environmentSupportsChannelLedger({ repositoryIdentity: true, channelLedger: true }),
    ).toBe(true);
  });
});

describe("resolveGoatBotRemoval", () => {
  const missing = {
    shell: null,
    shellSeen: true,
    archived: false,
    bootstrapped: true,
    confirmedHere: true,
  };
  it("distinguishes archive membership from a seen shell removed from the active store", () => {
    expect(resolveGoatBotRemoval({ ...missing, shell: {} })).toBe(null);
    expect(resolveGoatBotRemoval({ ...missing, archived: true })).toBe("archived");
    expect(resolveGoatBotRemoval({ ...missing, archived: true, shellSeen: false })).toBe(
      "archived",
    );
    expect(resolveGoatBotRemoval(missing)).toBe("deleted");
  });

  it("waits for bootstrap, confirmation and the archived snapshot before resolving removal", () => {
    expect(resolveGoatBotRemoval({ ...missing, bootstrapped: false })).toBe(null);
    expect(resolveGoatBotRemoval({ ...missing, confirmedHere: false })).toBe(null);
    expect(resolveGoatBotRemoval({ ...missing, archived: null })).toBe(null);
  });

  it("never calls a shell deleted before it has appeared in this mount", () => {
    expect(resolveGoatBotRemoval({ ...missing, shellSeen: false })).toBe(null);
  });
});

const homeEnv = (
  environmentId: EnvironmentId,
  home: { environmentId: EnvironmentId; claimedAt: number; claimId: string } | null,
  overrides: Partial<GoatBotEnvironmentInput> = {},
): GoatBotEnvironmentInput =>
  env(environmentId, {
    label: environmentId === remote ? "Remote Mac" : "This device",
    homeTarget: {
      environmentId,
      connected: true,
      supportsHome: true,
      supportsBot: true,
      settingsLoaded: true,
      home,
    },
    ...overrides,
  });

describe("cluster home availability", () => {
  const claim = { environmentId: remote, claimedAt: 100, claimId: "winner" };
  const remembered = { environmentId: primary, threadId: botThread };
  it("is not read back until the home itself holds the winning claim", () => {
    // The primary published the claim first; the remote home has not stored it yet.
    const early = resolveGoatBotHomeSelection(
      [homeEnv(primary, claim), homeEnv(remote, null)],
      null,
    );
    expect(early.resolution.state).toBe("claimed");
    expect(goatBotHomeReadBack(early)).toBe(false);
    const older = { ...claim, claimedAt: 50, claimId: "older" };
    expect(
      goatBotHomeReadBack(
        resolveGoatBotHomeSelection([homeEnv(primary, claim), homeEnv(remote, older)], null),
      ),
    ).toBe(false);
    expect(
      goatBotHomeReadBack(
        resolveGoatBotHomeSelection([homeEnv(primary, claim), homeEnv(remote, claim)], null),
      ),
    ).toBe(true);
  });
  it("follows the claim instead of the remembered bot or primary", () => {
    const environments = [homeEnv(primary, claim), homeEnv(remote, claim)];
    expect(pickGoatBotEnvironment(environments, remembered)?.environmentId).toBe(remote);
    expect(
      resolveGoatBotAvailability({
        environments,
        botRef: remembered,
        ensure: { state: "confirmed", bot: { environmentId: remote, threadId: botThread } },
      }),
    ).toEqual({ kind: "ready", bot: { environmentId: remote, threadId: botThread } });
    expect(
      resolveGoatBotAvailability({
        environments,
        botRef: remembered,
        ensure: { state: "confirmed", bot: remembered },
      }),
    ).toEqual({ kind: "connecting", environmentId: remote });
  });
  it("keeps an absent home offline instead of ensuring on the primary", () => {
    expect(
      resolveGoatBotAvailability({
        environments: [homeEnv(primary, claim)],
        botRef: remembered,
        ensure: { state: "confirmed", bot: remembered },
      }),
    ).toEqual({
      kind: "home_offline",
      known: false,
      environmentId: remote,
      label: remote.slice(0, 8),
    });
  });
  it("names a disconnected home and blocks sending", () => {
    const offline = homeEnv(remote, claim, {
      connected: false,
      homeTarget: {
        environmentId: remote,
        connected: false,
        supportsHome: true,
        supportsBot: true,
        settingsLoaded: true,
        home: claim,
      },
    });
    const availability = resolveGoatBotAvailability({
      environments: [homeEnv(primary, claim), offline],
      botRef: remembered,
      ensure: { state: "idle" },
    });
    expect(availability).toEqual({
      kind: "home_offline",
      known: true,
      environmentId: remote,
      label: "Remote Mac",
    });
    expect(canSendToGoatBot(availability, true)).toBe(false);
  });
  it("waits for an unloaded supporting snapshot even if another has a claim", () => {
    const unloaded = homeEnv(primary, null, {
      homeTarget: {
        environmentId: primary,
        connected: true,
        supportsHome: true,
        supportsBot: true,
        settingsLoaded: false,
        home: null,
      },
    });
    expect(
      resolveGoatBotAvailability({
        environments: [unloaded, homeEnv(remote, claim)],
        botRef: remembered,
        ensure: { state: "confirmed", bot: remembered },
      }),
    ).toEqual({ kind: "connecting", environmentId: primary });
  });
  it("selects a candidate but stays connecting until an unclaimed home reads back", () => {
    const environments = [homeEnv(primary, null), homeEnv(remote, null)];
    expect(
      pickGoatBotEnvironment(environments, { environmentId: remote, threadId: botThread })
        ?.environmentId,
    ).toBe(remote);
    expect(
      resolveGoatBotAvailability({
        environments,
        botRef: remembered,
        ensure: { state: "confirmed", bot: remembered },
      }),
    ).toEqual({ kind: "connecting", environmentId: primary });
  });
  it("keeps the old picker when every server lacks the home capability", () => {
    const environments = [env(primary), env(remote)];
    expect(
      resolveGoatBotAvailability({
        environments,
        botRef: remembered,
        ensure: { state: "confirmed", bot: remembered },
      }),
    ).toEqual({ kind: "ready", bot: remembered });
  });
  it("does not claim a remote while the primary cannot be home", () => {
    const oldPrimary = homeEnv(primary, null, {
      supportsChannelLedger: false,
      homeTarget: {
        environmentId: primary,
        connected: true,
        supportsHome: false,
        supportsBot: false,
        settingsLoaded: true,
        home: null,
      },
    });
    const environments = [oldPrimary, homeEnv(remote, null)];
    expect(pickGoatBotEnvironment(environments, null)).toBeNull();
    expect(
      resolveGoatBotAvailability({ environments, botRef: null, ensure: { state: "idle" } }),
    ).toEqual({ kind: "unsupported" });
    // A remote the user chose in Settings is still followed.
    const chosen = { environmentId: remote, claimedAt: 100, claimId: "chosen" };
    expect(pickGoatBotEnvironment([oldPrimary, homeEnv(remote, chosen)], null)?.environmentId).toBe(
      remote,
    );
  });
  it("keeps the bot on a primary that runs it but predates home claims", () => {
    const legacyPrimary = homeEnv(primary, null, {
      homeTarget: {
        environmentId: primary,
        connected: true,
        supportsHome: false,
        supportsBot: true,
        settingsLoaded: true,
        home: null,
      },
    });
    const environments = [legacyPrimary, homeEnv(remote, null)];
    expect(pickGoatBotEnvironment(environments, null)?.environmentId).toBe(primary);
    expect(
      resolveGoatBotAvailability({
        environments,
        botRef: remembered,
        ensure: { state: "confirmed", bot: remembered },
      }),
    ).toEqual({ kind: "ready", bot: remembered });
  });
  it("waits for a primary whose capabilities have not loaded", () => {
    const loading = (connected: boolean) =>
      homeEnv(primary, null, {
        connected,
        supportsChannelLedger: false,
        homeTarget: {
          environmentId: primary,
          connected,
          supportsHome: false,
          supportsBot: false,
          settingsLoaded: false,
          home: null,
        },
      });
    const legacyRemote = env(remote);
    // Beside an old remote (legacy picker) and a remote that can be home (home branch).
    for (const other of [legacyRemote, homeEnv(remote, null)]) {
      for (const [connected, kind] of [
        [false, "offline"],
        [true, "connecting"],
      ] as const) {
        expect(
          resolveGoatBotAvailability({
            environments: [loading(connected), other],
            botRef: null,
            ensure: { state: "idle" },
          }),
        ).toEqual({ kind, environmentId: primary });
      }
    }
  });
});

describe("refused computers (#3550)", () => {
  const claim = { environmentId: remote, claimedAt: 100, claimId: "winner" };
  const disconnected = (environmentId: EnvironmentId, home: typeof claim | null) => ({
    environmentId,
    connected: false,
    supportsHome: true,
    supportsBot: true,
    settingsLoaded: true,
    home,
  });
  const idle = { state: "idle" } as const;

  it("a listed computer that refused this device makes GOAT Bot's wait say refused, whether the home is claimed, unclaimed or on an older server (#3550, access)", () => {
    const claimed = resolveGoatBotAvailability({
      environments: [
        homeEnv(primary, claim),
        homeEnv(remote, claim, {
          connected: false,
          refused: true,
          homeTarget: disconnected(remote, claim),
        }),
      ],
      botRef: null,
      ensure: idle,
    });
    expect(claimed).toStrictEqual({
      kind: "home_offline",
      known: true,
      environmentId: remote,
      label: "Remote Mac",
      refused: true,
    });
    const unclaimed = resolveGoatBotAvailability({
      environments: [
        homeEnv(primary, null, {
          connected: false,
          refused: true,
          homeTarget: disconnected(primary, null),
        }),
      ],
      botRef: null,
      ensure: idle,
    });
    expect(unclaimed).toStrictEqual({
      kind: "offline",
      environmentId: primary,
      refused: true,
      label: "This device",
    });
    const olderServer = resolveGoatBotAvailability({
      environments: [env(primary, { connected: false, refused: true, label: "Mac Studio" })],
      botRef: null,
      ensure: idle,
    });
    expect(olderServer).toStrictEqual({
      kind: "offline",
      environmentId: primary,
      refused: true,
      label: "Mac Studio",
    });
    // A cold start whose config has not loaded yet: support is unknown, not absent.
    const coldStart = resolveGoatBotAvailability({
      environments: [
        env(primary, {
          connected: false,
          refused: true,
          supportsChannelLedger: false,
          label: "Mac Studio",
          homeTarget: {
            environmentId: primary,
            connected: false,
            supportsHome: false,
            supportsBot: false,
            settingsLoaded: false,
            home: null,
          },
        }),
      ],
      botRef: null,
      ensure: idle,
    });
    expect(coldStart).toStrictEqual({
      kind: "offline",
      environmentId: primary,
      refused: true,
      label: "Mac Studio",
    });
    expect(goatBotRefusedBy(claimed)).toBe("Remote Mac");
    expect(goatBotRefusedBy(unclaimed)).toBe("This device");
    // A removed home and an unreachable one that did not refuse are never called a refusal.
    expect(
      goatBotRefusedBy({
        kind: "home_offline",
        known: false,
        environmentId: remote,
        label: "remote-c",
      }),
    ).toBe(null);
    expect(
      goatBotRefusedBy({
        kind: "home_offline",
        known: true,
        environmentId: remote,
        label: "Remote Mac",
      }),
    ).toBe(null);
    expect(goatBotRefusedText("Remote Mac")).toBe("GOAT on Remote Mac did not accept this device");
    expect(canSendToGoatBot(claimed, true)).toBe(false);
  });

  it("refusal never changes which computer GOAT Bot waits on: a removed home, a connected computer and an unrefused one read as before (#3550, guard)", () => {
    // The claimed home is not in this app's list; the computer that refused is another one.
    const removed = resolveGoatBotAvailability({
      environments: [homeEnv(primary, claim, { refused: true })],
      botRef: null,
      ensure: idle,
    });
    expect(removed).toStrictEqual({
      kind: "home_offline",
      known: false,
      environmentId: remote,
      label: remote.slice(0, 8),
    });
    const bot = { environmentId: remote, threadId: botThread };
    expect(
      resolveGoatBotAvailability({
        environments: [homeEnv(primary, claim), homeEnv(remote, claim, { refused: true })],
        botRef: null,
        ensure: { state: "confirmed", bot },
      }),
    ).toStrictEqual({ kind: "ready", bot });
    expect(
      resolveGoatBotAvailability({
        environments: [homeEnv(primary, null, { refused: true })],
        botRef: null,
        ensure: idle,
      }),
    ).toStrictEqual({ kind: "connecting", environmentId: primary });
    const unrefused = resolveGoatBotAvailability({
      environments: [
        homeEnv(primary, claim),
        homeEnv(remote, claim, { connected: false, homeTarget: disconnected(remote, claim) }),
      ],
      botRef: null,
      ensure: idle,
    });
    expect(unrefused).toStrictEqual({
      kind: "home_offline",
      known: true,
      environmentId: remote,
      label: "Remote Mac",
    });
    expect(
      resolveGoatBotAvailability({
        environments: [
          homeEnv(primary, null, { connected: false, homeTarget: disconnected(primary, null) }),
        ],
        botRef: null,
        ensure: idle,
      }),
    ).toStrictEqual({ kind: "offline", environmentId: primary });
  });
});

describe("goatBotDiagnosticsHome", () => {
  // A GOAT 2 host: settings loaded, the bot served, no Home claims.
  const goat2 = (environmentId: EnvironmentId, connected = true) =>
    env(environmentId, {
      connected,
      homeTarget: {
        environmentId,
        connected,
        supportsHome: false,
        supportsBot: true,
        settingsLoaded: true,
        home: null,
      },
    });

  it("names the picked machine as the home where no machine takes Home claims", () => {
    const environments = [goat2(remote)];
    const selection = resolveGoatBotHomeSelection(environments, null);
    expect(selection.resolution.state).toBe("unclaimed");
    expect(goatBotDiagnosticsHome(selection, pickGoatBotEnvironment(environments, null))).toEqual({
      state: "fixed",
      environmentId: remote,
      homeConnected: true,
      homeSupportsBot: true,
    });
  });

  it("falls back to the first machine known to run the bot while none is picked", () => {
    const environments = [env(primary, { supportsChannelLedger: false }), goat2(remote, false)];
    const selection = resolveGoatBotHomeSelection(environments, null);
    expect(goatBotDiagnosticsHome(selection, null, environments)).toMatchObject({
      state: "fixed",
      environmentId: remote,
      homeConnected: false,
    });
  });

  it("checks a connected machine whose config has not arrived, and keeps claims where they exist", () => {
    const loading = env(remote, {
      homeTarget: {
        environmentId: remote,
        connected: true,
        supportsHome: false,
        supportsBot: false,
        settingsLoaded: false,
        home: null,
      },
    });
    expect(
      goatBotDiagnosticsHome(resolveGoatBotHomeSelection([loading], null), loading),
    ).toEqual({ state: "unknown" });
    const claimed = env(remote, {
      homeTarget: {
        environmentId: remote,
        connected: true,
        supportsHome: true,
        supportsBot: true,
        settingsLoaded: true,
        home: { environmentId: remote, claimedAt: 1, claimId: "claim" },
      },
    });
    const selection = resolveGoatBotHomeSelection([claimed], null);
    expect(goatBotDiagnosticsHome(selection, claimed)).toBe(selection.resolution);
  });
});
