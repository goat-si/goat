// List-version semantics of the host ForgePort: a `pull_request_changed` push refreshes PR state without asking
// list screens to refetch every repository's pull request list.
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, PullRequestDetail, PullRequestSummary } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { createHostForgePort } from "./forgePort.ts";

const SUMMARY: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 7712,
  url: "https://github.com/goat-si/goat/pull/7712",
  state: "open",
  title: "Wire forge list version",
  headBranch: "feat/list-version",
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-01T08:00:00Z",
  syncedAt: "2026-12-01T08:00:00Z",
  checksState: "pending",
};

function makeHarness() {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport: Transport = {
    send(frame) { sent.push(frame); },
    onFrame(cb) { frameCb = cb; return () => { frameCb = null; }; },
    onState(cb) { stateCb = cb; return () => { stateCb = null; }; },
    close() {},
  } as Omit<Transport, "state"> as Transport;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  return { client, sent, open: () => stateCb?.("open"), emit: (frame: HostFrame) => frameCb?.(frame) };
}

function hostStatus(h: ReturnType<typeof makeHarness>, methods: string[]) {
  for (const sub of h.sent) {
    if (sub.type === "subscribe_host_status") h.emit({ type: "host_status", subId: sub.subId, forge: true, pullRequestMethods: methods } as unknown as HostFrame);
  }
}

describe("ForgePort list version", () => {
  it("leaves the list version alone on a pull_request_changed push and bumps it on capability changes and git actions", async () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    let notifications = 0;
    const stop = port.subscribe(() => { notifications += 1; });
    const before = port.getListVersion?.() ?? -1;
    hostStatus(h, []);
    expect(port.isEnabled()).toBe(true);
    const afterEnable = port.getListVersion?.() ?? -1;
    expect(afterEnable).toBeGreaterThan(before);

    const pushed: PullRequestDetail[] = [];
    const stopFeed = port.subscribePullRequestChanges?.((detail) => pushed.push(detail));
    const received: PullRequestDetail[] = [];
    const stopPr = port.subscribePullRequest({ cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 } }, (detail) => received.push(detail));
    const sub = h.sent.find((frame) => frame.type === "subscribe_pull_request");
    expect(sub?.type).toBe("subscribe_pull_request");
    const versionBeforePush = port.getVersion();
    const notificationsBeforePush = notifications;
    const detail: PullRequestDetail = { summary: { ...SUMMARY, checksState: "passing" }, checks: [{ name: "ci", status: "success", description: null, url: null }] };
    if (sub?.type === "subscribe_pull_request") h.emit({ type: "pull_request_changed", subId: sub.subId, detail });

    expect(received).toEqual([detail]);
    expect(pushed).toEqual([detail]);
    expect(port.getVersion()).toBeGreaterThan(versionBeforePush);
    expect(notifications).toBeGreaterThan(notificationsBeforePush);
    expect(port.getListVersion?.()).toBe(afterEnable);

    hostStatus(h, ["pull_request_list_filters"]);
    const afterMethods = port.getListVersion?.() ?? -1;
    expect(afterMethods).toBeGreaterThan(afterEnable);

    const action = port.runGitAction({ cwd: "/repo", action: "commit_push" });
    const frame = h.sent.find((sent) => sent.type === "git_run_action");
    if (frame?.type === "git_run_action") {
      h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitAction: {
        action: "commit_push", branch: { status: "skipped_not_requested" }, commit: { status: "created", commitSha: "abc1234", subject: "feat" },
        push: { status: "pushed", branch: "feat/list-version" }, pr: { status: "skipped_not_requested" },
      } } });
    }
    await action;
    expect(port.getListVersion?.() ?? -1).toBeGreaterThan(afterMethods);

    stopFeed?.();
    if (sub?.type === "subscribe_pull_request") h.emit({ type: "pull_request_changed", subId: sub.subId, detail });
    expect(pushed).toHaveLength(1);
    stopPr();
    stop();
  });
});
