import { expect, it } from "vitest";
import type { HostFrame } from "@goat2/contracts-rs";
import { createHostForgePort } from "./forgePort.ts";
import { makeHarness } from "./testing/forgePortTestHarness.ts";

// Older hosts decode the diff frame with closed fields and refuse an unknown mergeProof, which would fail the whole
// diff; the web asks for the hazard report only where the host says it understands it.
it("asks for the merge hazard report only from a local host that advertises it", async () => {
  const h = makeHarness(); h.open();
  const port = createHostForgePort(h.client);
  const stop = port.subscribe(() => {});
  const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
  if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
  const sentDiff = async (input: { readonly number: number; readonly machine?: { readonly nodeId: string; readonly name: string } }) => {
    const pending = port.getPullRequestDiff?.({ cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: input.number }, mergeProof: true, ...(input.machine ? { machine: input.machine } : {}) });
    const frame = h.sent.at(-1);
    if (frame?.type !== "pull_request_diff") throw new Error("missing diff frame");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDiff: { patch: "", truncated: false, nextCursor: null } } });
    await pending;
    return frame as { readonly mergeProof?: boolean };
  };
  h.emit({ type: "host_status", subId: sub.subId, forge: true, pullRequestMethods: ["pull_request_diff"] } as unknown as HostFrame);
  expect((await sentDiff({ number: 1 })).mergeProof).toBeUndefined();
  h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_diff", "pull_request_diff_merge_proof"] } as unknown as HostFrame);
  expect((await sentDiff({ number: 2 })).mergeProof).toBe(true);
  // Another machine's host may be older than this one: its diff is read without the report.
  expect((await sentDiff({ number: 3, machine: { nodeId: "peer-a", name: "Peer A" } })).mergeProof).toBeUndefined();
  stop();
});
