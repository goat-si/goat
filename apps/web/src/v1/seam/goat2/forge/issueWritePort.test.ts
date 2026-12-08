import { expect, it, vi } from "vitest";
import type { HostClient } from "../../../../host/client.ts";
import { toForgeReadError } from "./forgePort.ts";
import { dispatchIssueWrite } from "./issueWriteDispatch.ts";

it("reports lost mutation replies as unknown but keeps read failures unchanged", async () => {
  const offline = new Error("offline");
  const client = { issueWrite: vi.fn().mockRejectedValue(offline) } as unknown as HostClient;
  const base = { cwd: "/repo", issue: { host: "github.com", repository: "a/b", number: 1 } };
  await expect(dispatchIssueWrite(client, { ...base, input: { kind: "capabilities" } }, toForgeReadError)).rejects.toBe(offline);
  await expect(dispatchIssueWrite(client, { ...base, expectedAccountId: "viewer", input: { kind: "create", title: "Bug", body: "" } }, toForgeReadError)).rejects.toMatchObject({ code: "unknown_outcome", reason: "unknown_outcome" });
});
