import { WS_METHODS } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { describe, expect, it } from "vite-plus/test";
import {
  GOAT2_PHONE_CAPABILITY_MODEL_FAVORITES,
  GOAT2_MODEL_FAVORITES_OUTDATED_MESSAGE,
  GOAT2_SETTINGS_LOCAL_ONLY_MESSAGE,
} from "./notificationsMethods.ts";
import { goat2ModelFavoriteChanges, isGoat2PhoneLocalOnlyRpcMethod } from "./phonePolicy.ts";
import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const star = { patch: { setModelFavorites: [{ provider: "claude", model: "opus", favorite: true }] } };

const hostSettings = (extra: Record<string, unknown>) => ({
  disabledBuiltInSkills: [],
  disabledGlobalSkills: [],
  ...extra,
});

async function updateSettingsOnHost(
  settings: Record<string, unknown>,
  input: unknown,
  saved: Record<string, unknown> = settings,
  capabilities: string[] = [GOAT2_PHONE_CAPABILITY_MODEL_FAVORITES],
) {
  let updated = false;
  const host = makeHostDouble({
    hello: {
      type: "phone_hello",
      hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities, hostVersion: "test" },
      environmentId: "machine",
      label: "Machine",
      phoneId: "abcdefghijklmnopqrstuvwxyz",
    },
    onSend: (frame) => {
      if (frame.type === "update_settings") updated = true;
    },
    subscriptions: {
      subscribe_settings: () => [{ type: "settings", settings: updated ? saved : settings } as never],
    },
  });
  const handler = goat2Methods[WS_METHODS.serverUpdateSettings];
  if (handler === undefined) throw new Error("server.updateSettings is not served on a GOAT 2 host");
  const result = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(host.socket);
        return yield* (handler(wire, input) as Effect.Effect<unknown, unknown>).pipe(Effect.result);
      }),
    ),
  );
  return { result, sent: host.sent.filter((frame) => frame.type === "update_settings") };
}

describe("model favorites on a paired phone (#6330)", () => {
  it("lets a favorites-only settings change through the phone policy and keeps every other change local", () => {
    expect(isGoat2PhoneLocalOnlyRpcMethod(WS_METHODS.serverUpdateSettings, star)).toBe(false);
    expect(goat2ModelFavoriteChanges(star)).toEqual(star.patch.setModelFavorites);
    // The first star on a host whose list has not arrived yet also carries v1's migration field.
    expect(
      isGoat2PhoneLocalOnlyRpcMethod(WS_METHODS.serverUpdateSettings, {
        patch: { ...star.patch, migrateModelPreferences: { favorites: [] } },
      }),
    ).toBe(false);
    for (const input of [
      undefined,
      {},
      { patch: {} },
      { patch: { ...star.patch, enableCua: false } },
      { patch: { setModelsHidden: [{ provider: "claude", model: "opus", hidden: true }] } },
      { patch: { migrateModelPreferences: { providerModelPreferences: {} } } },
      { patch: { setModelFavorites: [{ provider: "claude", model: "opus" }] } },
      { ...star, providerInstanceMutation: { kind: "remove" } },
    ]) {
      expect(isGoat2PhoneLocalOnlyRpcMethod(WS_METHODS.serverUpdateSettings, input)).toBe(true);
    }
  });

  it("sends the stars as one update_settings and answers the v1 settings the host saved", async () => {
    const { result, sent } = await updateSettingsOnHost(
      hostSettings({ modelFavorites: [{ provider: "codex", model: "gpt-6-luna" }] }),
      {
        patch: {
          setModelFavorites: [
            { provider: "claude", model: "opus", favorite: true },
            { provider: "codex", model: "gpt-6-luna", favorite: false },
          ],
        },
      },
      // Read back after the change: it also holds a star another client saved meanwhile.
      hostSettings({
        modelFavorites: [
          { provider: "claude", model: "opus" },
          { provider: "grok", model: "grok-5" },
        ],
      }),
    );
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({
      type: "update_settings",
      setModelFavorites: [
        { provider: "claude", model: "opus", favorite: true },
        { provider: "codex", model: "gpt-6-luna", favorite: false },
      ],
    });
    expect(Object.keys(sent[0] ?? {}).sort()).toEqual(["clientRequestId", "reqId", "setModelFavorites", "type"]);
    expect(result._tag).toBe("Success");
    if (result._tag !== "Success") return;
    expect((result.success as { favorites: unknown }).favorites).toEqual([
      { provider: "claude", model: "opus" },
      { provider: "grok", model: "grok-5" },
    ]);
  });

  it("tells the person to update an older computer and sends nothing it would refuse", async () => {
    const { result, sent } = await updateSettingsOnHost(hostSettings({}), star, undefined, []);
    expect(sent).toEqual([]);
    expect(result._tag).toBe("Failure");
    if (result._tag !== "Failure") return;
    expect((result.failure as { message: string }).message).toBe(GOAT2_MODEL_FAVORITES_OUTDATED_MESSAGE);
  });

  it("reads a list the host left out as no stars yet, and the last unstar as an empty list", async () => {
    const { result, sent } = await updateSettingsOnHost(
      hostSettings({}),
      { patch: { setModelFavorites: [{ provider: "codex", model: "gpt-6-luna", favorite: false }] } },
      hostSettings({}),
    );
    expect(sent).toHaveLength(1);
    expect(result._tag).toBe("Success");
    if (result._tag !== "Success") return;
    expect((result.success as { favorites: unknown }).favorites).toEqual([]);
  });

  it("refuses any other settings change without reaching the host", async () => {
    const { result, sent } = await updateSettingsOnHost(hostSettings({}), {
      patch: { enableCua: false },
    });
    expect(sent).toEqual([]);
    expect(result._tag).toBe("Failure");
    if (result._tag !== "Failure") return;
    expect((result.failure as { message: string }).message).toBe(GOAT2_SETTINGS_LOCAL_ONLY_MESSAGE);
  });
});
