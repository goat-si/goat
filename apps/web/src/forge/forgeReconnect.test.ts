import { expect, it } from "vitest";
import type { HostFrame } from "@goat2/contracts-rs";
import { createHostForgePort } from "./forgePort.ts";
import { makeHarness } from "./testing/forgePortTestHarness.ts";

it("distinguishes an interrupted verified Forge session from a host that refuses support", () => {
  const h = makeHarness();
  const port = createHostForgePort(h.client);
  const stop = port.subscribe(() => {});
  const status = (forge: boolean) => {
    const sub = h.sent.filter((f) => f.type === "subscribe_host_status").at(-1)!;
    h.emit({ type: "host_status", subId: sub.subId, forge } as HostFrame);
  };
  h.open();
  status(true);
  expect(port.isEnabled()).toBe(true);
  h.close();
  h.open();
  expect(port.isEnabled()).toBe(false);
  expect(port.isReconnecting?.()).toBe(true);
  status(false);
  expect(port.isReconnecting?.()).toBe(false);
  stop();
  h.client.close();
});
