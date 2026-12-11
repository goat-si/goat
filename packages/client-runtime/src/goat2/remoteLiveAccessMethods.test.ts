// The paired host's remote live access on the phone (owner 2026-12-09, opt-out): a host without live_access/1 is
// outdated and is never asked for settings; a current host's modes come from its own settings feed, with a missing
// field read as the contract default (control) and repeated identical settings collapsed.
import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { describe, expect, it } from "vite-plus/test";
import {
  GOAT2_LIVE_ACCESS_CAPABILITY,
  GOAT2_SUBSCRIBE_REMOTE_LIVE_ACCESS_METHOD,
  normalizeGoat2RemoteLiveAccess,
} from "@goat2/client/remote-live-access";
import { registerGoat2RemoteLiveAccessMethods, subscribeGoat2RemoteLiveAccess } from "./remoteLiveAccessMethods.ts";
import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E, Scope.Scope>) => Effect.runPromise(Effect.scoped(effect));
const hello = (capabilities: string[]) => ({
  type: "phone_hello",
  hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities, hostVersion: "test" },
  environmentId: "machine",
  label: "Machine",
  phoneId: "abcdefghijklmnopqrstuvwxyz",
});
const settings = (remoteLiveAccess?: unknown) => ({
  type: "settings",
  settings: { disabledBuiltInSkills: [], disabledGlobalSkills: [], ...(remoteLiveAccess === undefined ? {} : { remoteLiveAccess }) },
});

function host(capabilities: string[], frames: unknown[]) {
  return makeHostDouble({
    hello: hello(capabilities),
    onSend: (frame, { push }) => {
      if (frame.type === "subscribe_settings") for (const item of frames) push({ ...(item as object), subId: frame.subId });
    },
  } as Parameters<typeof makeHostDouble>[0]);
}

describe("goat2 remote live access (phone)", () => {
  it("is registered on the session", () => {
    expect(Object.keys(registerGoat2RemoteLiveAccessMethods())).toEqual([GOAT2_SUBSCRIBE_REMOTE_LIVE_ACCESS_METHOD]);
    expect(typeof goat2Methods[GOAT2_SUBSCRIBE_REMOTE_LIVE_ACCESS_METHOD]).toBe("function");
  });

  it("a host without live_access/1 is outdated and its settings are never read", async () => {
    const h = host(["preview_frames"], [settings({ desktop: "off" })]);
    const states = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      return yield* Stream.runCollect(subscribeGoat2RemoteLiveAccess(wire));
    }));
    expect([...states]).toEqual([{ state: "outdated" }]);
    expect(h.sent.some((frame) => frame.type === "subscribe_settings")).toBe(false);
  });

  it("a current host reports each surface, missing ones as control, and drops repeats", async () => {
    const h = host([GOAT2_LIVE_ACCESS_CAPABILITY], [
      settings(),
      settings({ desktop: "view" }),
      settings({ desktop: "view", devices: "control" }),
      settings({ desktop: "view", browser: "off" }),
    ]);
    const states = await run(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(h.socket);
      return yield* subscribeGoat2RemoteLiveAccess(wire).pipe(Stream.take(3), Stream.runCollect);
    }));
    expect([...states]).toEqual([
      { state: "supported", access: { devices: "control", desktop: "control", browser: "control" } },
      { state: "supported", access: { devices: "control", desktop: "view", browser: "control" } },
      { state: "supported", access: { devices: "control", desktop: "view", browser: "off" } },
    ]);
  });

  it("reads only the three known modes", () => {
    expect(normalizeGoat2RemoteLiveAccess(undefined)).toEqual({ devices: "control", desktop: "control", browser: "control" });
    expect(normalizeGoat2RemoteLiveAccess({ devices: "off", desktop: "VIEW", browser: 3 })).toEqual({
      devices: "off",
      desktop: "control",
      browser: "control",
    });
  });
});
