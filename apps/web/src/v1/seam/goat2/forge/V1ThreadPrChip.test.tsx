// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_OPEN } from "./forgeUi.fixtures.ts";
import { resetThreadPrDiscoveryHoldForTests } from "./threadPrDiscoveryHold.ts";
import { resetThreadPrDiscoveryForTest, V1ThreadPrChip } from "./V1ThreadPrChip.tsx";

const host = vi.hoisted(() => ({ client: null as HostClient | null }));
vi.mock("../../../../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => host.client }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  resetThreadPrDiscoveryForTest();
  resetThreadPrDiscoveryHoldForTests();
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  container.remove();
  installForgePort(null);
  setWebLocaleForTest(null);
  host.client = null;
  vi.restoreAllMocks();
});

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("V1ThreadPrChip direct-open picker, arrow navigation, and EN/KO localization", () => {
  it("discovers a PR on opening and avoids rediscovery on a version bump", async () => {
    let version = 1;
    let notify = () => {};
    const calls: Array<boolean | undefined> = [];
    const base = createTestForgePort({ enabled: true });
    installForgePort({ ...base, getVersion: () => version, subscribe: (listener) => { notify = listener; return () => {}; },
      getThreadPullRequest: async (input) => { calls.push(input.refresh); return { pullRequest: input.refresh ? PR_OPEN : null }; } });
    await act(async () => { root.render(<V1ThreadPrChip threadId="discovery-open" cwd="/repo" onOpenPullRequest={() => {}} />); });
    await flush();
    expect(calls).toEqual([true]);
    expect(container.textContent).toContain(`#${PR_OPEN.number}`);
    await act(async () => { version++; notify(); });
    await flush();
    expect(calls.filter(Boolean)).toHaveLength(1);
  });

  it("discovers again when a running thread settles after the throttle window", async () => {
    let now = 100_000;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    let activeRunId: string | undefined = "run";
    const hostListeners = new Set<() => void>();
    const notify = () => { for (const listener of hostListeners) listener(); };
    host.client = { subscribe: (listener: () => void) => { hostListeners.add(listener); return () => { hostListeners.delete(listener); }; },
      getSnapshot: () => ({ state: { cards: { "discovery-settle": { id: "discovery-settle", activeRunId } } } }) } as unknown as HostClient;
    const calls: Array<boolean | undefined> = [];
    installForgePort({ ...createTestForgePort({ enabled: true }), getThreadPullRequest: async (input) => { calls.push(input.refresh); return { pullRequest: null }; } });
    await act(async () => { root.render(<V1ThreadPrChip threadId="discovery-settle" cwd="/repo" onOpenPullRequest={() => {}} />); });
    await flush();
    now += 60_001;
    await act(async () => { activeRunId = undefined; notify(); });
    await flush();
    expect(calls.filter(Boolean)).toHaveLength(2);
  });

  it("unlinks the shown PR from the popover, drops the chip, and a later reopen does not bring it back", async () => {
    let now = 100_000;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    // Host model: discovery links the branch PR again whenever the thread has none (host.rs thread_pull_request).
    let linked: PullRequestSummary[] = [];
    const unlinkCalls: unknown[] = [];
    host.client = {
      subscribe: () => () => {},
      getSnapshot: () => ({ connection: "open", state: { cards: {} } }),
      unlinkThreadPullRequest: async (input: unknown) => {
        unlinkCalls.push(input);
        linked = [];
        return { ok: true, value: {} };
      },
    } as unknown as HostClient;
    let version = 1;
    const listeners = new Set<() => void>();
    const calls: Array<boolean | undefined> = [];
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      getVersion: () => version,
      subscribe: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
      getThreadPullRequest: async (input) => {
        calls.push(input.refresh);
        if (input.refresh && linked.length === 0) linked = [PR_OPEN];
        return { pullRequest: linked[0] ?? null, ...(linked.length > 0 ? { pullRequests: linked } : {}) };
      },
      invalidateThreadPullRequest: () => { version++; for (const listener of listeners) listener(); },
    });
    const chip = <V1ThreadPrChip threadId="unlink-thread" cwd="/repo" onOpenPullRequest={() => {}} />;
    await act(async () => { root.render(chip); });
    await flush();
    expect(container.textContent).toContain(`#${PR_OPEN.number}`);

    await act(async () => { container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]")?.click(); });
    await flush();
    const unlink = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((el) => el.textContent === "Unlink from thread");
    expect(unlink).toBeDefined();
    await act(async () => { unlink?.click(); });
    await flush();
    await flush();
    expect(unlinkCalls).toEqual([
      { threadId: "unlink-thread", pullRequest: { host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number } },
    ]);
    expect(container.querySelector("[data-thread-pr-chip]")).toBeNull();

    // The person comes back to the thread after the discovery throttle: the chip stays gone.
    await act(async () => { root.unmount(); });
    root = createRoot(container);
    now += 120_000;
    await act(async () => { root.render(chip); });
    await flush();
    expect(calls.filter(Boolean)).toHaveLength(1);
    expect(container.querySelector("[data-thread-pr-chip]")).toBeNull();
  });

  it("a discovery still in flight when the person unlinks does not put the PR back on the chip", async () => {
    let now = 100_000;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    let linked: PullRequestSummary[] = [PR_OPEN];
    let activeRunId: string | undefined = "run";
    const hostListeners = new Set<() => void>();
    host.client = {
      subscribe: (listener: () => void) => { hostListeners.add(listener); return () => { hostListeners.delete(listener); }; },
      getSnapshot: () => ({ connection: "open", state: { cards: { "race-thread": { id: "race-thread", activeRunId } } } }),
      unlinkThreadPullRequest: async () => { linked = []; return { ok: true, value: {} }; },
    } as unknown as HostClient;
    let version = 1;
    const listeners = new Set<() => void>();
    let answerSlowDiscovery: (() => void) | null = null;
    const statusOf = (list: PullRequestSummary[]) => ({ pullRequest: list[0] ?? null, ...(list.length > 0 ? { pullRequests: list } : {}) });
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      getVersion: () => version,
      subscribe: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
      getThreadPullRequest: async (input) => {
        if (input.refresh && activeRunId === undefined) {
          // The settle discovery answers late, with the list as it was before the unlink.
          const snapshot = [...linked];
          return new Promise((resolve) => { answerSlowDiscovery = () => resolve(statusOf(snapshot)); });
        }
        return statusOf(linked);
      },
      invalidateThreadPullRequest: () => { version++; for (const listener of listeners) listener(); },
    });
    await act(async () => { root.render(<V1ThreadPrChip threadId="race-thread" cwd="/repo" onOpenPullRequest={() => {}} />); });
    await flush();
    expect(container.textContent).toContain(`#${PR_OPEN.number}`);

    // The run settles a minute later: discovery starts and has not answered yet.
    now += 60_001;
    await act(async () => { activeRunId = undefined; for (const listener of hostListeners) listener(); });
    await flush();
    expect(answerSlowDiscovery).not.toBeNull();

    await act(async () => { container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]")?.click(); });
    await flush();
    await act(async () => { document.body.querySelector<HTMLButtonElement>("[data-thread-pr-unlink]")?.click(); });
    await flush();
    await flush();
    await act(async () => { answerSlowDiscovery?.(); });
    await flush();
    expect(container.querySelector("[data-thread-pr-chip]")).toBeNull();
  });
  it("supports ArrowDown/ArrowUp/Home/End/Enter/Escape across linked PRs and directly opens the picked PR in Right Panel", async () => {
    const pr123: PullRequestSummary = {
      ...PR_OPEN,
      number: 123,
      title: "Current branch PR",
      headBranch: "feat/current",
      checksState: "passing",
      reviewDecision: "approved",
    };
    const pr121: PullRequestSummary = {
      ...PR_OPEN,
      number: 121,
      title: "Base PR",
      headBranch: "feat/base",
      checksState: "pending",
      reviewDecision: "review-required",
    };
    const pr125: PullRequestSummary = {
      ...PR_OPEN,
      number: 125,
      title: "Failing sibling PR",
      headBranch: "feat/sibling",
      checksState: "failing",
      reviewDecision: "review-required",
      mergeability: "conflicting",
    };
    const opened: PullRequestSummary[] = [];
    const basePort = createTestForgePort({ enabled: true });

    installForgePort({
      ...basePort,
      getThreadPullRequest: async () => ({ pullRequest: pr121, pullRequests: [pr121, pr123, pr125] }),
      getPullRequest: async ({ pullRequest }) => {
        const match = [pr123, pr121, pr125].find((p) => p.number === pullRequest.number) ?? pr123;
        return {
          summary: match,
          detail: {
            summary: match,
            checks: [
              {
                name: `ci-${match.number}`,
                status: match.checksState === "failing" ? "failure" : "success",
                description: null,
                url: null,
              },
            ],
          },
        };
      },
    });

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1ThreadPrChip
            threadId="t-nav"
            cwd="/repo"
            currentBranch="feat/current"
            onOpenPullRequest={(pr) => opened.push(pr)}
          />
        </V1Boundary>,
      );
    });
    await flush();

    // Open popover via chevron trigger.
    const trigger = container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]");
    expect(trigger).not.toBeNull();
    await act(async () => {
      trigger?.click();
    });
    await flush();

    const item123 = document.body.querySelector<HTMLButtonElement>('[data-thread-pr-switcher-item="123"]');
    const item121 = document.body.querySelector<HTMLButtonElement>('[data-thread-pr-switcher-item="121"]');
    const item125 = document.body.querySelector<HTMLButtonElement>('[data-thread-pr-switcher-item="125"]');
    expect(item123).not.toBeNull();
    expect(item121).not.toBeNull();
    expect(item125).not.toBeNull();

    // Focus first item (#123) and press ArrowDown -> moves focus & selection to #121.
    await act(async () => {
      item123?.focus();
      item123?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    await flush();
    expect(document.activeElement).toBe(item121);
    expect(item121?.getAttribute("aria-selected")).toBe("true");
    expect(document.body.textContent).toContain("ci-121");

    // End -> jumps to last item (#125).
    await act(async () => {
      item121?.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }));
    });
    await flush();
    expect(document.activeElement).toBe(item125);
    expect(item125?.getAttribute("aria-selected")).toBe("true");
    expect(document.body.textContent).toContain("ci-125");

    // Home -> jumps back to first item (#123).
    await act(async () => {
      item125?.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true, cancelable: true }));
    });
    await flush();
    expect(document.activeElement).toBe(item123);

    // ArrowUp wraps to last item (#125), then Enter directly opens #125 in Right Panel and closes popover.
    await act(async () => {
      item123?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    await flush();
    expect(document.activeElement).toBe(item125);
    await act(async () => {
      item125?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    });
    await flush();
    expect(opened.map((pr) => pr.number)).toEqual([125]);
    expect(document.body.querySelector("[data-thread-pr-popover]")).toBeNull();

    // Reopen popover, verify Escape closes it and restores focus to trigger.
    await act(async () => {
      trigger?.click();
    });
    await flush();
    const reopened125 = document.body.querySelector<HTMLButtonElement>('[data-thread-pr-switcher-item="125"]');
    await act(async () => {
      reopened125?.focus();
      reopened125?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await flush();
    expect(document.body.querySelector("[data-thread-pr-popover]")).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // Direct click on a PR item opens it immediately in Right Panel.
    await act(async () => {
      trigger?.click();
    });
    await flush();
    const clickable121 = document.body.querySelector<HTMLButtonElement>('[data-thread-pr-switcher-item="121"]');
    expect(clickable121?.getAttribute("aria-label")).toContain(pr121.title);
    await act(async () => {
      clickable121?.click();
    });
    await flush();
    expect(opened.map((pr) => pr.number)).toEqual([125, 121]);
    expect(document.body.querySelector("[data-thread-pr-popover]")).toBeNull();
  });

  it("localizes popover headings, conflict notice, external link, and actions in Korean", async () => {
    setWebLocaleForTest("ko");
    const conflictingPr: PullRequestSummary = {
      ...PR_OPEN,
      number: 808,
      title: "충돌 PR",
      baseBranch: "main",
      checksState: "failing",
      mergeability: "conflicting",
    };
    const basePort = createTestForgePort({ enabled: true });
    installForgePort({
      ...basePort,
      getThreadPullRequest: async () => ({ pullRequest: conflictingPr }),
      getPullRequest: async () => ({ summary: conflictingPr }),
    });

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1ThreadPrChip threadId="t-ko" cwd="/repo" onOpenPullRequest={() => {}} />
        </V1Boundary>,
      );
    });
    await flush();

    expect(container.querySelector("[data-thread-pr-chip]")?.textContent).toContain("검사 실패");

    const trigger = container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]");
    await act(async () => {
      trigger?.click();
    });
    await flush();

    const popoverText = document.body.querySelector("[data-thread-pr-popover]")?.textContent ?? "";
    expect(popoverText).toContain("일부 검사가 실패했어요");
    expect(popoverText).toContain("보고된 검사가 없어요");
    expect(popoverText).toContain("main 브랜치와 충돌이 있어요");
    expect(popoverText).toContain("github.com에서 열기");
    expect(popoverText).toContain("자세히");
  });
});
