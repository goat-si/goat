// The commands for the local servers of projects: what goes on the wire, and how long a restart may take.
import { describe, expect, it } from "vitest";
import { setup } from "./coreSetup.test-utils.ts";

describe("project servers", () => {
  it("sends each command with its own fields only", () => {
    const { client, sent } = setup();
    void client.listProjectServers();
    void client.listProjectServers("prj_1");
    void client.readProjectServerLogs("srv_1");
    void client.projectServerAction("srv_1", "restart", "c-restart");
    void client.setProjectServerKeepRunning("srv_1", true, "c-keep");
    void client.stopAllProjectServers(undefined, "c-all");
    void client.stopAllProjectServers("prj_1", "c-project");
    const frames = sent
      .filter((frame) => frame.type.startsWith("project_server_"))
      .map(({ reqId: _reqId, ...frame }: { reqId?: string; type: string; clientRequestId?: string }) => frame);
    expect(frames).toEqual([
      { type: "project_server_list", clientRequestId: expect.any(String) },
      { type: "project_server_list", projectId: "prj_1", clientRequestId: expect.any(String) },
      { type: "project_server_logs", serverId: "srv_1", clientRequestId: expect.any(String) },
      { type: "project_server_action", serverId: "srv_1", action: "restart", clientRequestId: "c-restart" },
      { type: "project_server_set_keep_running", serverId: "srv_1", keepRunning: true, clientRequestId: "c-keep" },
      { type: "project_server_stop_all", clientRequestId: "c-all" },
      { type: "project_server_stop_all", projectId: "prj_1", clientRequestId: "c-project" },
    ]);
  });

  it("waits longer than the host needs for a restart", () => {
    const { client, timers } = setup();
    void client.projectServerAction("srv_1", "restart");
    expect(timers.at(-1)?.ms).toBeGreaterThan(15_000);
  });
});
