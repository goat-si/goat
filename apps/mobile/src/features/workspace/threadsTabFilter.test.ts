import { encodeRemoteMachineThreadId } from "@goat2/client";
import { EnvironmentId } from "@goat2/contracts";
import { expect, it } from "vite-plus/test";

import { remoteMachineKey } from "../../lib/fleetMachineKey";
import { terminalMatchesMachine } from "./threadsTabFilter";

it("scopes terminal counts and rows to the selected machine, including peers on one transport", () => {
  const hub = EnvironmentId.make("hub");
  const other = EnvironmentId.make("other");
  const peer = remoteMachineKey(hub, "peer");
  const remote = encodeRemoteMachineThreadId("peer", "thread");
  expect(terminalMatchesMachine(null, hub, remote)).toBe(true);
  expect(terminalMatchesMachine(hub, hub, "thread")).toBe(true);
  expect(terminalMatchesMachine(hub, hub, remote)).toBe(false);
  expect(terminalMatchesMachine(peer, hub, remote)).toBe(true);
  expect(terminalMatchesMachine(peer, other, remote)).toBe(false);
  expect(terminalMatchesMachine(peer, hub, encodeRemoteMachineThreadId("sibling", "thread"))).toBe(false);
});
