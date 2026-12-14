import { EnvironmentId } from "@goat2/contracts";
import { expect, it } from "vite-plus/test";

import { usagePeers } from "./usagePeers";

it("keeps only visible peers, prefers an online relay and never duplicates a paired host", () => {
  const hub = EnvironmentId.make("hub");
  const other = EnvironmentId.make("other");
  const entry = (
    nodeId: string,
    flags: { hidden?: boolean; enabled?: boolean; state?: string } = {},
  ) => ({ status: { machine: { nodeId, name: nodeId }, state: "online", ...flags } });
  const snapshots = [
    {
      environmentId: hub,
      localNodeId: "a",
      machines: [
        entry("a"),
        entry("b"),
        entry("peer", { state: "offline" }),
        entry("hidden", { hidden: true }),
        entry("off", { enabled: false }),
      ],
    },
    { environmentId: other, localNodeId: "b", machines: [entry("peer"), entry("a")] },
    { environmentId: "disconnected", localNodeId: "c", machines: [entry("gone")] },
  ];
  expect(usagePeers([hub, other], snapshots)).toEqual([
    { machine: { nodeId: "peer", name: "peer" }, online: true, via: other },
  ]);
  expect(usagePeers([], snapshots)).toEqual([]);
});
