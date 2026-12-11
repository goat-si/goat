import { describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import * as api from "./api.ts";

describe("artifact lifecycle commands", () => {
  it("sends lifecycle commands with their machine and request keys", async () => {
    const command = vi.fn().mockResolvedValue({ ok: true, value: { artifactDeleted: {}, artifactDetail: {}, artifactWrite: {}, artifactSaved: {} } });
    const client = { command } as unknown as HostClient;
    const ref = { artifactId: "a", machine: { nodeId: "remote", name: "Remote" } };
    await api.deleteArtifact(client, ref, 2, "delete-key");
    await api.renameArtifact(client, ref, "New title");
    await api.updateArtifactText(client, ref, 2, "draft", "update-key");
    await api.setArtifactStarred(client, ref, true);
    await api.saveArtifactToWorkspace(client, ref, { threadId: "t", path: "a.md", version: 2, overwrite: true }, "save-key");
    expect(command.mock.calls).toEqual([
      [{ type: "artifact_delete", artifactId: "a", expectedVersion: 2, machine: ref.machine }, "delete-key"],
      [{ type: "artifact_rename", artifactId: "a", title: "New title", machine: ref.machine }, undefined],
      [{ type: "artifact_update", artifactId: "a", expectedVersion: 2, text: "draft", machine: ref.machine }, "update-key"],
      [{ type: "artifact_set_starred", artifactId: "a", starred: true, machine: ref.machine }, undefined],
      [{ type: "artifact_save_to_workspace", artifactId: "a", threadId: "t", path: "a.md", version: 2, overwrite: true, machine: ref.machine }, "save-key"],
    ]);
  });
});
