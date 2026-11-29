import { isKnownDirectRoute } from "../src/directRoute.ts";
import type { MachineStatus, HostJsonFile, ServerOwnerLogLine } from "../src/generated/index.ts";

const status: MachineStatus = { machine: { nodeId: "n", name: "Mac" }, state: "online", directRoute: "lan" };
if (isKnownDirectRoute(status.directRoute)) {
  const route: "lan" | "tailscale" = status.directRoute;
  void route;
}
const host: HostJsonFile = { pid: 1, pgid: 1, port: 1234, generation: 1, instance: "i", owner: "app", version: "1", engineGroups: [], startedAtMs: 1, dataDir: "/tmp/goat", future: { enabled: true } };
const legacyHost: HostJsonFile = { pid: 1, pgid: 1, port: 1234, generation: 1 };
const log: ServerOwnerLogLine = { generation: 1, owner: "app:install", instance: "i", pid: 1, started_at_ms: 1 };
void [host, legacyHost, log];
