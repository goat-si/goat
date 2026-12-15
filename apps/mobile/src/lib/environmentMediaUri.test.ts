import {
  BearerConnectionTarget,
  Goat2PenConnectionTarget,
  SshConnectionTarget,
} from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import * as Option from "effect/Option";
import { expect, it, vi } from "vite-plus/test";

const connection = vi.hoisted(() => ({ value: undefined as unknown }));
vi.mock("../state/atom-registry", () => ({ appAtomRegistry: { get: () => connection.value } }));
vi.mock("../state/session", () => ({
  environmentSession: { preparedConnectionValueAtom: () => null },
  usePreparedConnection: () => connection.value,
}));

import {
  loopbackRouteKey,
  mobileMediaConnection,
  routeMobileMediaUrl,
} from "./environmentMediaUri";

const environmentId = EnvironmentId.make("remote");
const remote = { environmentId, label: "Build box" };

it("opens a tapped localhost document at the environment's address, or refuses with the reason", () => {
  connection.value = Option.some({
    httpBaseUrl: "http://100.65.180.100:3773",
    target: new BearerConnectionTarget({ ...remote, connectionId: "saved:box" }),
  });
  expect(routeMobileMediaUrl(environmentId, "http://localhost:5173/report.pdf")).toEqual({
    _tag: "Open",
    url: "http://100.65.180.100:5173/report.pdf",
  });
  connection.value = Option.some({
    httpBaseUrl: "http://127.0.0.1:41234",
    target: new SshConnectionTarget({ ...remote, connectionId: "ssh:box" }),
  });
  expect(routeMobileMediaUrl(environmentId, "http://localhost:5173/report.pdf")).toMatchObject({
    _tag: "Unreachable",
    reason: expect.stringContaining("localhost:5173 is on Build box"),
  });
});
it("keys loopback images by where the environment's loopback leads, shared by every such image", () => {
  const tailnet = mobileMediaConnection(
    Option.some({
      httpBaseUrl: "http://100.65.180.100:3773",
      target: new BearerConnectionTarget({ ...remote, connectionId: "saved:box" }),
    }),
  );
  const ssh = mobileMediaConnection(
    Option.some({
      httpBaseUrl: "http://127.0.0.1:41234",
      target: new SshConnectionTarget({ ...remote, connectionId: "ssh:box" }),
    }),
  );
  // Another loopback image arriving keeps the key, so a streaming message is not remounted.
  expect(loopbackRouteKey(tailnet, "http://localhost:5173/a.png")).toBe("100.65.180.100");
  expect(loopbackRouteKey(tailnet, "http://127.0.0.1:4317/w")).toBe("100.65.180.100");
  expect(loopbackRouteKey(ssh, "http://localhost:5173/a.png")).toBe("unreachable");
  for (const href of ["https://cdn.example.com/a.png", "/repo/shots/a.png", "shots/a.png"]) {
    expect(loopbackRouteKey(tailnet, href)).toBeNull();
    expect(loopbackRouteKey(ssh, href)).toBeNull();
  }
});

it("explains Pen loopback URLs cleanly without leaking pen.invalid as a public address", () => {
  const penTarget = new Goat2PenConnectionTarget({
    environmentId,
    label: "Build box",
    connectionId: "pen:aaaaaaaaaaaaaaaaaaaaaaaaaa",
    nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    noisePub: "B".repeat(43),
    relays: ["wss://relay.example"],
    phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa",
  });
  connection.value = Option.some({
    httpBaseUrl: "http://pen.invalid",
    target: penTarget,
  });
  const routed = routeMobileMediaUrl(environmentId, "http://localhost:5173/report.pdf");
  expect(routed).toMatchObject({
    _tag: "Unreachable",
    reason: expect.stringContaining("reaches over Pen"),
  });
  if (routed._tag === "Unreachable") {
    expect(routed.reason).not.toContain("pen.invalid");
  }
  const penEnv = mobileMediaConnection(
    Option.some({ httpBaseUrl: "http://pen.invalid", target: penTarget }),
  );
  expect(loopbackRouteKey(penEnv, "http://localhost:5173/a.png")).toBe("unreachable");
});

it("keys a resolved Pen media URI by machine, phone key reference and epoch", async () => {
  const { penMediaStateKey } = await import("./environmentMediaUri");
  const { retirePenOwnerMedia } = await import("../connection/penHttpTunnel");
  const url = "http://pen.invalid/api/assets/t/clip.mp4";
  const account = { nodeId: "aaaaaaaaaaaaaaaaaaaaaaaaaa", phoneKeyRef: "goat.mobile.cloud.noiseKey.v1", noisePub: "B".repeat(43) };
  const self = { ...account, phoneKeyRef: "goat.pen.key.aaaaaaaaaaaaaaaaaaaaaaaaaa" };
  const before = penMediaStateKey(url, account);
  expect(penMediaStateKey(url, { ...account, noisePub: "D".repeat(43) })).not.toBe(before);
  const selfKey = penMediaStateKey(url, self);
  expect(before).not.toBe(selfKey);
  await retirePenOwnerMedia(account.phoneKeyRef).catch(() => undefined);
  expect(penMediaStateKey(url, account)).not.toBe(before);
  expect(penMediaStateKey(url, self)).toBe(selfKey);
});
