import * as Effect from "effect/Effect";
import { describe, expect, it } from "vite-plus/test";
import { checkGoat2ServerUpdate } from "./serverUpdateMethods.ts";
import { Goat2CommandError } from "./wire.ts";

function wireAnswering(answer: Effect.Effect<unknown, unknown>) {
  const sent: unknown[] = [];
  return {
    sent,
    wire: {
      command: (body: unknown) => {
        sent.push(body);
        return answer;
      },
    } as never,
  };
}

const entry = (over: Record<string, unknown>) => ({
  id: "local-server", host: "local", machineLabel: "Mac", platform: "darwin", isLocal: true, kind: "server",
  updateAvailable: false, selectable: true, ...over,
});

describe("checkGoat2ServerUpdate", () => {
  it("asks the host about itself only, and reads the newer release it would install", async () => {
    const { sent, wire } = wireAnswering(Effect.succeed({
      fleetUpdateCheck: {
        checkedAt: "t", checkingMore: false, runtimes: [],
        appAndServers: [
          entry({ host: "peer", isLocal: false, currentVersion: "1.0.0", availableVersion: "9.9.9", updateAvailable: true }),
          entry({ currentVersion: "1.0.0", availableVersion: "1.1.0", updateAvailable: true }),
        ],
      },
    }));
    expect(await Effect.runPromise(checkGoat2ServerUpdate(wire))).toEqual({
      supported: true, currentVersion: "1.0.0", availableVersion: "1.1.0",
    });
    expect(sent).toEqual([{ type: "fleet_update_check", hosts: ["local"], includeRuntimes: false }]);
  });

  it("an up-to-date host offers nothing", async () => {
    const { wire } = wireAnswering(Effect.succeed({
      fleetUpdateCheck: { checkedAt: "t", checkingMore: false, runtimes: [], appAndServers: [entry({ currentVersion: "1.1.0" })] },
    }));
    expect(await Effect.runPromise(checkGoat2ServerUpdate(wire))).toEqual({
      supported: true, currentVersion: "1.1.0", availableVersion: null,
    });
  });

  it("an older host that refuses the phone answers unknown, never a guess", async () => {
    const { wire } = wireAnswering(Effect.fail(new Goat2CommandError({ code: "permission_denied", reason: "not_authorized", message: "no" })));
    expect(await Effect.runPromise(checkGoat2ServerUpdate(wire))).toEqual({
      supported: false, currentVersion: null, availableVersion: null,
    });
  });

  it("other failures stay failures", async () => {
    const { wire } = wireAnswering(Effect.fail(new Goat2CommandError({ code: "internal", reason: "check_failed", message: "boom" })));
    await expect(Effect.runPromise(checkGoat2ServerUpdate(wire))).rejects.toThrow();
  });
});
