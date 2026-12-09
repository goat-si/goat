// @vitest-environment jsdom
// C-4: the right-panel Pull Requests list follows the host's pull request refresh epochs. A moved epoch makes the tab
// read the thread's pull requests again and show the new answer, with no manual refresh and no polling.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../../../../host/client.ts";
import type { HostFrame, PullRequestSummary } from "@goat2/contracts-rs";
import { V1Boundary } from "../../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { makeHarness } from "./forgePortTestHarness.ts";
import { PR_OPEN } from "./forgeUi.fixtures.ts";
import { resetThreadPrDiscoveryHoldForTests } from "./threadPrDiscoveryHold.ts";
import { V1PullRequestsSurface } from "./V1PullRequestsSurface.tsx";

const host = vi.hoisted(() => ({ client: null as HostClient | null }));
vi.mock("../../../../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => host.client }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  resetThreadPrDiscoveryHoldForTests();
  installForgePort(null);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  host.client = null;
});

async function flush(): Promise<void> {
  for (let i = 0; i < 4; i++) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

describe("Pull Requests tab follows host refresh epochs", () => {
  it("reads the thread's pull requests again when the host's epoch moves", async () => {
    const h = makeHarness();
    h.open();
    host.client = h.client;
    const pr = (title: string): PullRequestSummary => ({ ...PR_OPEN, title });
    await act(async () => {
      root.render(<V1Boundary><V1PullRequestsSurface threadId="t1" cwd="/repo" visible onSelectPullRequest={() => {}} /></V1Boundary>);
    });
    for (const sub of h.sent) {
      if (sub.type === "subscribe_host_status") h.emit({ type: "host_status", subId: sub.subId, forge: true, threadPrTracking: true } as HostFrame);
    }
    await flush();
    const reads = () => h.sent.filter((f) => f.type === "thread_pull_request");
    const answer = async (title: string) => {
      const frame = reads().at(-1);
      if (frame?.type !== "thread_pull_request") throw new Error("no thread_pull_request read");
      h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadPullRequest: { pullRequest: pr(title), pullRequests: [pr(title)] } } } as HostFrame);
      await flush();
    };
    expect(reads()).toHaveLength(1);
    await answer("Checks pending");
    expect(container.textContent).toContain("Checks pending");

    const feed = h.sent.find((f) => f.type === "subscribe_pull_request_refreshes");
    if (feed?.type !== "subscribe_pull_request_refreshes") throw new Error("no refresh feed subscription");
    await act(async () => h.emit({ type: "pull_request_refreshes", subId: feed.subId, epoch: 7 }));
    await flush();
    expect(reads()).toHaveLength(1);
    await act(async () => h.emit({ type: "pull_request_refreshes", subId: feed.subId, epoch: 8 }));
    await flush();
    expect(reads()).toHaveLength(2);
    await answer("Checks passed");
    expect(container.textContent).toContain("Checks passed");
    expect(container.textContent).not.toContain("Checks pending");
  });
});
