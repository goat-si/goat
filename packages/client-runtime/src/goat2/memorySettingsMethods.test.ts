import { Effect, Stream } from "effect";
import { describe, expect, it } from "vite-plus/test";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import {
  GOAT2_MEMORY_SETTINGS_CAPABILITY,
  goat2DreamProviderCanAuthorize,
  subscribeGoat2MemorySettings,
  updateGoat2MemorySettings,
} from "./memoryMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const hello = (capabilities: string[], scopes?: string[]) => ({
  type: "phone_hello",
  hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities, hostVersion: "test" },
  environmentId: "machine",
  label: "Machine",
  phoneId: "abcdefghijklmnopqrstuvwxyz",
  ...(scopes ? { scopes } : {}),
});

async function firstState(helloFrame: unknown, settings: Record<string, unknown>) {
  const host = makeHostDouble({
    hello: helloFrame,
    subscriptions: { subscribe_settings: [{ type: "settings", settings } as never] },
  });
  return Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    return yield* subscribeGoat2MemorySettings(wire).pipe(Stream.take(1), Stream.runCollect);
  })));
}

describe("phone memory settings (#5921)", () => {
  it("reads the memory and Dreaming choices and whether this phone may change them", async () => {
    const settings = { memoryEnabled: false, memoryEpisodicRetention: "30d", memoryDreamEnabled: false, memoryDreamRequireL1Approval: false, memoryDreamAuthorizedProviders: ["codex"] };
    expect([...await firstState(hello([GOAT2_MEMORY_SETTINGS_CAPABILITY], ["orchestration:read", "settings:write"]), settings)]).toEqual([{
      state: "writable",
      settings: { memoryEnabled: false, episodicRetention: "30d", dreamEnabled: false, dreamRequireL1Approval: false, dreamAuthorizedProviders: ["codex"] },
    }]);
    // HostSettings defaults when the host leaves fields out; an absent consent list grants no provider.
    const [noWrite] = await firstState(hello([GOAT2_MEMORY_SETTINGS_CAPABILITY], ["orchestration:read"]), {});
    expect(noWrite).toEqual({
      state: "no_permission",
      settings: { memoryEnabled: true, episodicRetention: "90d", dreamEnabled: true, dreamRequireL1Approval: true, dreamAuthorizedProviders: [] },
    });
    const [outdated] = await firstState(hello(["host_memory"], ["settings:write"]), {});
    expect(outdated?.state).toBe("outdated");
  });

  it("sends only the given memory fields in one update_settings and refuses an empty change", async () => {
    const host = makeHostDouble();
    const empty = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* updateGoat2MemorySettings(wire, { memoryDreamAuthorizedProviders: [] });
      yield* updateGoat2MemorySettings(wire, { memoryDreamEnabled: false, memoryEpisodicRetention: "never" });
      return yield* updateGoat2MemorySettings(wire, {}).pipe(Effect.flip);
    })));
    expect(empty.message).toBe("No memory settings were provided.");
    expect(host.sent.flatMap((frame) => {
      if (frame.type !== "update_settings") return [];
      const { reqId: _reqId, clientRequestId: _clientRequestId, ...rest } = frame;
      return [rest];
    })).toEqual([
      { type: "update_settings", memoryDreamAuthorizedProviders: [] },
      { type: "update_settings", memoryDreamEnabled: false, memoryEpisodicRetention: "never" },
    ]);
  });

  it("lets the person grant only a signed-in, ready provider", () => {
    const entry = (patch: { enabled?: boolean; status?: string; auth?: Record<string, unknown> }) => ({
      instanceId: "codex",
      driver: "codex",
      enabled: patch.enabled ?? true,
      capabilities: {},
      probe: { installed: true, status: patch.status ?? "ready", auth: { status: "authenticated", ...patch.auth } },
    }) as unknown as ServerProviderEntry;
    expect(goat2DreamProviderCanAuthorize(entry({}))).toBe(true);
    expect(goat2DreamProviderCanAuthorize(entry({ auth: { status: "unknown", endpoint: "http://127.0.0.1:10100" } }))).toBe(true);
    expect(goat2DreamProviderCanAuthorize(entry({ auth: { status: "unauthenticated" } }))).toBe(false);
    expect(goat2DreamProviderCanAuthorize(entry({ auth: { expired: true } }))).toBe(false);
    expect(goat2DreamProviderCanAuthorize(entry({ status: "error" }))).toBe(false);
    expect(goat2DreamProviderCanAuthorize(entry({ enabled: false }))).toBe(false);
  });
});

