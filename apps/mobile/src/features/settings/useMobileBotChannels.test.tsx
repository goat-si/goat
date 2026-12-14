// @vitest-environment jsdom
import { AsyncResult } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import type { EnvironmentId } from "@goat2/contracts";
import { GOAT2_BOT_CHANNEL_METHODS } from "@goat2/client/bot-channels";

const mocks = vi.hoisted(() => ({
  call: vi.fn<
    (args: {
      readonly environmentId: string;
      readonly input: { readonly method: string; readonly payload?: unknown };
    }) => Promise<unknown>
  >(),
  legacySlack: vi.fn(() => ({ state: { kind: "desktop_only", computer: "Studio" }, refresh: () => {}, run: async () => ({ ok: false }) })),
  openURL: vi.fn<(url: string) => Promise<void>>(async () => undefined),
}));

vi.mock("react-native", () => ({
  Linking: { openURL: mocks.openURL },
}));
vi.mock("../../connection/runtime", () => ({ connectionAtomRuntime: {} }));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    presentationById: new Map([
      [
        "env-1",
        {
          entry: { target: { label: "Studio" } },
          connection: { phase: "connected" },
        },
      ],
    ]),
  }),
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => mocks.call,
}));
vi.mock("@goat2/client-runtime/connection", () => ({
  EnvironmentSupervisor: { EnvironmentSupervisor: {} },
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: () => ({}),
}));
vi.mock("./useMobileSlackChannel", () => ({
  useMobileSlackChannel: mocks.legacySlack,
}));

import { parseBotChannelOAuthCallback } from "./mobileBotChannels";
import { useMobileBotChannels, type MobileBotChannels, type MobileBotChannelsDeps } from "./useMobileBotChannels";

Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });

const mounted: Array<{ root: ReturnType<typeof createRoot>; el: HTMLDivElement }> = [];
afterEach(async () => {
  for (const { root, el } of mounted.splice(0)) {
    await act(async () => root.unmount());
    el.remove();
  }
  mocks.call.mockReset();
  mocks.openURL.mockReset();
});

function Probe(props: {
  readonly envId: EnvironmentId | null;
  readonly deps?: MobileBotChannelsDeps;
  readonly onValue: (val: MobileBotChannels) => void;
}) {
  const val = useMobileBotChannels(props.envId, props.deps);
  props.onValue(val);
  return null as unknown as ReactNode;
}

async function mountProbe(deps?: MobileBotChannelsDeps) {
  let latest: MobileBotChannels | null = null;
  const el = document.createElement("div");
  document.body.append(el);
  const root = createRoot(el);
  await act(async () => {
    root.render(<Probe envId={"env-1" as EnvironmentId} deps={deps} onValue={(v) => { latest = v; }} />);
  });
  mounted.push({ root, el });
  return { get: () => latest! };
}

describe("useMobileBotChannels", () => {
  it("keeps answered channels while the same computer refreshes and reconciles an empty list", async () => {
    const pending = Promise.withResolvers<unknown>();
    mocks.call.mockResolvedValueOnce(AsyncResult.success("available"))
      .mockResolvedValueOnce(AsyncResult.success({ ok: true, result: { kind: "connections", connections: [] } }))
      .mockReturnValueOnce(pending.promise);
    const probe = await mountProbe();
    expect(probe.get().state?.kind).toBe("ready");
    await act(async () => probe.get().refresh());
    expect(probe.get().state?.kind).toBe("ready");
    await act(async () => pending.resolve(AsyncResult.success("disabled")));
    expect(probe.get().state?.kind).toBe("legacy_slack");
  });

  it("falls back to legacySlack when host_status.botChannels is disabled", async () => {
    mocks.call.mockResolvedValue(AsyncResult.success("disabled"));
    const probe = await mountProbe();
    expect(probe.get().state).toEqual({ kind: "legacy_slack", computer: "Studio" });
  });

  it("runs StartOAuth -> openSystemAuthBrowser -> CompleteOAuth for Slack/Discord and Linking.openURL for Telegram", async () => {
    const discordConn = {
      connectionId: "discord-1",
      platform: "discord",
      mode: "oauthManaged",
      enabled: true,
      status: "connected",
      displayName: "GOAT Guild",
      hasAppToken: false,
      hasBotToken: true,
      hasUserToken: false,
      hasSigningSecret: false,
      hasPublicKey: true,
      authMode: "linked",
      unlinkedRuntimeModeCeiling: "approval-required",
      channelScope: "all",
      allowedScopeIds: [],
      botBindings: [],
      attachmentCapability: { inboundDirect: false, outboundDirect: false },
    };

    mocks.call.mockImplementation(async ({ input }) => {
      if (input.method === GOAT2_BOT_CHANNEL_METHODS.availability) {
        return AsyncResult.success("available");
      }
      const payload = input.payload as { op: string; platform?: string };
      if (payload.op === "list_connections") {
        return AsyncResult.success({ ok: true, result: { kind: "connections", connections: [] } });
      }
      if (payload.op === "start_oauth" && payload.platform === "discord") {
        return AsyncResult.success({
          ok: true,
          result: {
            kind: "oauth_start",
            oauthStart: {
              authorizeUrl: "https://channels.trygoat.ai/v1/channels/discord/oauth?x=1",
              state: "host_state_1234567890abcdef",
              expiresAtMs: Date.now() + 60_000,
              manualHandoffSupported: true,
            },
          },
        });
      }
      if (payload.op === "complete_oauth" && payload.platform === "discord") {
        return AsyncResult.success({
          ok: true,
          result: { kind: "connection", connection: discordConn, linkedUsers: [] },
        });
      }
      if (payload.op === "start_oauth" && payload.platform === "telegram") {
        return AsyncResult.success({
          ok: true,
          result: {
            kind: "oauth_start",
            oauthStart: {
              authorizeUrl: "https://t.me/trygoat_ai_bot?start=nonce_xyz",
              state: "tg_state_1234567890abcdef",
              expiresAtMs: Date.now() + 60_000,
              deepLinkBotHandle: "trygoat_ai_bot",
              manualHandoffSupported: false,
            },
          },
        });
      }
      return AsyncResult.success({ ok: false, reason: "unexpected", message: "unexpected" });
    });

    const openAuthBrowser = vi.fn(async () => ({
      type: "success" as const,
      url: "goat2://oauth/callback?handoff=hf_discord_999&platform=discord&state_ref=jti_1",
    }));
    const openUrl = vi.fn(async () => undefined);

    const probe = await mountProbe({ openAuthBrowser, openUrl });
    expect(probe.get().state?.kind).toBe("ready");

    let discordOutcome: Awaited<ReturnType<MobileBotChannels["connectPlatform"]>> | null = null;
    await act(async () => {
      discordOutcome = await probe.get().connectPlatform("discord");
    });
    expect(openAuthBrowser).toHaveBeenCalledWith(
      "https://channels.trygoat.ai/v1/channels/discord/oauth?x=1",
      "goat2://oauth/callback",
    );
    expect(discordOutcome).toMatchObject({ ok: true, kind: "oauth_completed", connection: discordConn });
    expect(mocks.call).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: {
        method: GOAT2_BOT_CHANNEL_METHODS.op,
        payload: {
          op: "start_oauth",
          platform: "discord",
          callbackOrigin: "goat2://oauth/callback",
          clientSurface: "mobile",
        },
      },
    });
    expect(mocks.call).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: {
        method: GOAT2_BOT_CHANNEL_METHODS.op,
        payload: {
          op: "complete_oauth",
          platform: "discord",
          state: "host_state_1234567890abcdef",
          handoffCode: "hf_discord_999",
        },
      },
    });
    expect(probe.get().state).toMatchObject({
      kind: "ready",
      connections: [discordConn],
    });

    let tgOutcome: Awaited<ReturnType<MobileBotChannels["connectPlatform"]>> | null = null;
    await act(async () => {
      tgOutcome = await probe.get().connectPlatform("telegram");
    });
    expect(mocks.call).toHaveBeenCalledWith({
      environmentId: "env-1",
      input: {
        method: GOAT2_BOT_CHANNEL_METHODS.op,
        payload: {
          op: "start_oauth",
          platform: "telegram",
          clientSurface: "mobile",
        },
      },
    });
    expect(openUrl).toHaveBeenCalledWith("https://t.me/trygoat_ai_bot?start=nonce_xyz");
    expect(tgOutcome).toEqual({
      ok: true,
      kind: "telegram_deeplink",
      botHandle: "trygoat_ai_bot",
      authorizeUrl: "https://t.me/trygoat_ai_bot?start=nonce_xyz",
    });
  });

  it("parses mobile OAuth callbacks for goat2://, goat2-dev://, and goat2-preview:// schemes", () => {
    for (const scheme of ["goat2", "goat2-dev", "goat2-preview"]) {
      const redirect = `${scheme}://oauth/callback`;
      const parsed = parseBotChannelOAuthCallback(
        `${redirect}?handoff=hf_mobile_1&platform=slack&state_ref=jti_1`,
        redirect,
        "host_state_1234567890abcdef",
      );
      expect(parsed).toEqual({
        ok: true,
        state: "host_state_1234567890abcdef",
        handoffCode: "hf_mobile_1",
      });
    }
  });
});
