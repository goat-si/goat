// @vitest-environment jsdom
// Linked pull requests list newest first on every thread PR surface (devlog 2026-12-09-pr-card-modifier-click-external-browser):
// linked in order #4242 -> #4300 -> #4365, they render #4365 at index 0 and #4242 last.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PullRequestSummary, ThreadCardPullRequest } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { threadCardPullRequestStatus } from "./forgeThreadPullRequests.ts";
import { createTestForgePort, PR_OPEN } from "./forgeUi.fixtures.ts";
import { resetThreadPrDiscoveryHoldForTests } from "./threadPrDiscoveryHold.ts";
import { V1PullRequestsSurface } from "./V1PullRequestsSurface.tsx";
import { V1ThreadPrChip } from "./V1ThreadPrChip.tsx";

const host = vi.hoisted(() => ({ client: null as HostClient | null }));
vi.mock("../../../../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => host.client }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function cardPr(number: number, state: ThreadCardPullRequest["state"], linkedAt?: string): ThreadCardPullRequest {
  return {
    host: "github.com",
    repository: "goat-si/goat",
    number,
    url: `https://github.com/goat-si/goat/pull/${number}`,
    state,
    title: `PR ${number}`,
    headBranch: `feat/${number}`,
    baseBranch: "goat2",
    isDraft: false,
    ...(linkedAt ? { linkedAt } : {}),
  } as ThreadCardPullRequest;
}

// An older host sends the card in link order (oldest first).
const OLDEST_FIRST_CARD = [
  cardPr(4242, "merged", "2026-12-01T08:00:00Z"),
  cardPr(4300, "merged", "2026-12-02T08:00:00Z"),
  cardPr(4365, "merged", "2026-12-03T08:00:00Z"),
];

function summary(number: number, state: PullRequestSummary["state"]): PullRequestSummary {
  return { ...PR_OPEN, number, state, title: `PR ${number}`, url: `https://github.com/goat-si/goat/pull/${number}`, headBranch: `feat/${number}` };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  resetThreadPrDiscoveryHoldForTests();
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({ matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {},
        addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }),
    });
  }
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  installForgePort(null);
  host.client = null;
  vi.restoreAllMocks();
});

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function cardClient(pullRequests: ReadonlyArray<ThreadCardPullRequest>): HostClient {
  const card = { id: "card-thread", pullRequests };
  return {
    subscribe: () => () => {},
    getSnapshot: () => ({ state: { cards: { "card-thread": card } } }),
  } as unknown as HostClient;
}

function rowNumbers(selector: string, attribute: string): number[] {
  return [...document.querySelectorAll(selector)].map((node) => Number(node.getAttribute(attribute)));
}

describe("threadCardPullRequestStatus", () => {
  it("orders an oldest-first card newest first by linkedAt", () => {
    const status = threadCardPullRequestStatus(OLDEST_FIRST_CARD);
    expect(status.pullRequests?.map((pr) => pr.number)).toEqual([4365, 4300, 4242]);
    expect(status.pullRequest?.number).toBe(4365);
  });

  it("makes the newest open pull request the primary", () => {
    const status = threadCardPullRequestStatus([
      cardPr(4242, "open", "2026-12-01T08:00:00Z"),
      cardPr(4300, "open", "2026-12-02T08:00:00Z"),
      cardPr(4365, "merged", "2026-12-03T08:00:00Z"),
    ]);
    expect(status.pullRequests?.map((pr) => pr.number)).toEqual([4365, 4300, 4242]);
    expect(status.pullRequest?.number).toBe(4300);
  });

  it("keeps the host's order when an entry has no linkedAt", () => {
    const status = threadCardPullRequestStatus([cardPr(4365, "merged"), cardPr(4300, "merged", "2026-12-02T08:00:00Z"), cardPr(4242, "merged")]);
    expect(status.pullRequests?.map((pr) => pr.number)).toEqual([4365, 4300, 4242]);
  });

  it("keeps a newest-first card's order when links share one linkedAt second", () => {
    const second = "2026-12-03T08:00:00Z";
    const status = threadCardPullRequestStatus([
      cardPr(4365, "open", second),
      cardPr(4300, "open", second),
      cardPr(4242, "open", second),
    ]);
    expect(status.pullRequests?.map((pr) => pr.number)).toEqual([4365, 4300, 4242]);
    expect(status.pullRequest?.number).toBe(4365);
  });
});

describe("thread PR surfaces list linked pull requests newest first", () => {
  it("details card rows (V1ThreadPrChip rows): current row and Show N more", async () => {
    host.client = cardClient(OLDEST_FIRST_CARD);
    installForgePort(createTestForgePort({ enabled: true }));
    await act(async () => {
      root.render(<V1ThreadPrChip layout="rows" threadId="card-thread" cwd="/repo" onOpenPullRequest={() => {}} />);
    });
    await flush();
    expect(rowNumbers("[data-thread-pr-row]", "data-thread-pr-row")).toEqual([4365]);
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-thread-pr-show-more]")?.click();
    });
    expect(rowNumbers("[data-thread-pr-row]", "data-thread-pr-row")).toEqual([4365, 4300, 4242]);
  });

  it("compact chip switcher (V1ThreadPrChip)", async () => {
    host.client = cardClient(OLDEST_FIRST_CARD);
    installForgePort(createTestForgePort({ enabled: true }));
    await act(async () => {
      root.render(<V1ThreadPrChip threadId="card-thread" cwd="/repo" onOpenPullRequest={() => {}} />);
    });
    await flush();
    expect(container.querySelector("[data-thread-pr-chip-open]")?.textContent).toContain("#4365");
    act(() => {
      container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]")?.click();
    });
    await flush();
    expect(rowNumbers("[data-thread-pr-switcher-item]", "data-thread-pr-switcher-item")).toEqual([4365, 4300, 4242]);
  });

  it("right panel list (V1PullRequestsSurface) keeps the host's newest-first answer", async () => {
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      getThreadPullRequest: async () => ({
        pullRequest: summary(4365, "open"),
        pullRequests: [summary(4365, "open"), summary(4300, "open"), summary(4242, "open")],
      }),
    });
    await act(async () => {
      root.render(<V1Boundary><V1PullRequestsSurface threadId="t1" cwd="/repo" visible onSelectPullRequest={() => {}} /></V1Boundary>);
    });
    await flush();
    expect(rowNumbers("[data-pr-list-row]", "data-pr-list-row")).toEqual([4365, 4300, 4242]);
  });
});

