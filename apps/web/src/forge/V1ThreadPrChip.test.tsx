// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures.ts";
import { resetThreadPrDiscoveryHoldForTests } from "./threadPrDiscoveryHold.ts";
import { V1ThreadPrChip } from "./V1ThreadPrChip.tsx";

const host = vi.hoisted(() => ({ client: null as HostClient | null }));
vi.mock("../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => host.client }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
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
  it("uses card snapshots without refreshing across ten minutes and applies card events", async () => {
    vi.useFakeTimers();
    let card = { id: "card-thread", pullRequests: [{ ...PR_OPEN }] };
    const listeners = new Set<() => void>();
    host.client = { subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
      getSnapshot: () => ({ state: { cards: { "card-thread": card } } }) } as unknown as HostClient;
    const calls: Array<boolean | undefined> = [];
    const updates = new Set<(detail: typeof PR_DETAIL) => void>();
    installForgePort({ ...createTestForgePort({ enabled: true }), subscribePullRequest: (_input, callback) => { updates.add(callback); return () => { updates.delete(callback); }; }, getThreadPullRequest: async (input) => { calls.push(input.refresh); return { pullRequest: PR_OPEN }; } });
    const opened: PullRequestSummary[] = [];
    await act(async () => { root.render(<><V1ThreadPrChip threadId="card-thread" cwd="/repo" onOpenPullRequest={(pr) => opened.push(pr)} /><V1ThreadPrChip threadId="card-thread" cwd="/repo" onOpenPullRequest={(pr) => opened.push(pr)} /></>); });
    await act(async () => { await vi.advanceTimersByTimeAsync(600_000); });
    expect(calls).toEqual([]);
    expect(updates.size).toBe(0);
    expect(container.textContent).toContain(`#${PR_OPEN.number}`);
    await act(async () => { card = { ...card, pullRequests: [{ ...PR_OPEN, number: 777 }] }; for (const listener of listeners) listener(); });
    expect(container.textContent).toContain("#777");
    expect(updates.size).toBe(0);
    await act(async () => { container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]")?.click(); });
    expect(updates.size).toBe(1);
    await act(async () => { for (const update of updates) update({ ...PR_DETAIL, summary: { ...PR_OPEN, number: 777, title: "Updated from event", checksState: "passing" }, checks: [{ name: "CI", status: "success" } as unknown as NonNullable<typeof PR_DETAIL.checks>[number]] }); });
    await act(async () => { container.querySelector<HTMLButtonElement>("[data-thread-pr-chip-open]")?.click(); });
    expect(opened[0]?.title).toBe("Updated from event");
    await act(async () => { document.body.querySelector<HTMLElement>("[data-thread-pr-popover]")?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
    expect(updates.size).toBe(0);
    expect(container.textContent).toContain("Checks failing");
    await act(async () => { card = { ...card, pullRequests: [{ ...PR_OPEN, number: 777, title: "Updated from card" }] }; for (const listener of listeners) listener(); });
    await act(async () => { container.querySelector<HTMLButtonElement>("[data-thread-pr-chip-open]")?.click(); });
    expect(opened[1]?.title).toBe("Updated from card");
    expect(calls).toEqual([]);
    vi.useRealTimers();
  });

  it("watches the shown open PR from the popover and offers to stop once the card says it is watched", async () => {
    let card = { id: "watch-thread", pullRequests: [{ ...PR_OPEN }] as Array<PullRequestSummary & { watching?: boolean }> };
    const cardListeners = new Set<() => void>();
    const watchCalls: unknown[] = [];
    host.client = {
      subscribe: (listener: () => void) => { cardListeners.add(listener); return () => { cardListeners.delete(listener); }; },
      getSnapshot: () => ({ connection: "open", state: { cards: { "watch-thread": card } } }),
      setThreadPullRequestWatch: async (input: { readonly watching: boolean }) => {
        watchCalls.push(input);
        card = { ...card, pullRequests: [{ ...PR_OPEN, ...(input.watching ? { watching: true } : {}) }] };
        for (const listener of cardListeners) listener();
        return { ok: true, value: {} };
      },
    } as unknown as HostClient;
    installForgePort({
      ...createTestForgePort({ enabled: true }),
      getThreadPullRequest: async () => ({ pullRequest: PR_OPEN, pullRequests: [PR_OPEN] }),
    });
    await act(async () => { root.render(<V1ThreadPrChip threadId="watch-thread" cwd="/repo" onOpenPullRequest={() => {}} />); });
    await flush();
    await act(async () => { container.querySelector<HTMLButtonElement>("[data-thread-pr-checks-trigger]")?.click(); });
    for (let i = 0; i < 4; i += 1) await flush();
    const watch = () => document.body.querySelector<HTMLButtonElement>("[data-thread-pr-watch]");
    expect(watch()?.textContent).toBe("Watch for changes");
    expect(watch()?.getAttribute("aria-pressed")).toBe("false");
    expect(document.body.textContent).toContain("unit-tests");
    await act(async () => { watch()?.click(); });
    await flush();
    expect(watchCalls).toEqual([
      { threadId: "watch-thread", pullRequest: { host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number }, watching: true, url: PR_OPEN.url },
    ]);
    expect(watch()?.textContent).toBe("Stop watching");
    expect(watch()?.getAttribute("aria-pressed")).toBe("true");
    // The card changed under the open popover: its checks are read again, never left as "No checks reported".
    for (let i = 0; i < 4; i += 1) await flush();
    expect(document.body.textContent).not.toContain("No checks reported");
    expect(document.body.textContent).toContain("unit-tests");
  });

  it("unlinks the shown PR from the popover, drops the chip, and a later reopen does not bring it back", async () => {
    let now = 100_000;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    // Host model: discovery links the branch PR again whenever the thread has none (host.rs thread_pull_request).
    let linked: PullRequestSummary[] = [PR_OPEN];
    let card = { id: "unlink-thread", pullRequests: linked };
    const cardListeners = new Set<() => void>();
    const unlinkCalls: unknown[] = [];
    host.client = {
      subscribe: (listener: () => void) => { cardListeners.add(listener); return () => { cardListeners.delete(listener); }; },
      getSnapshot: () => ({ connection: "open", state: { cards: { "unlink-thread": card } } }),
      unlinkThreadPullRequest: async (input: unknown) => {
        unlinkCalls.push(input);
        linked = [];
        card = { ...card, pullRequests: linked };
        for (const listener of cardListeners) listener();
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
    expect(calls.filter(Boolean)).toHaveLength(0);
    expect(container.querySelector("[data-thread-pr-chip]")).toBeNull();
  });

  it("supports ArrowDown/ArrowUp/Home/End/Enter/Escape across linked PRs and directly opens the picked PR in Right Panel", async () => {
    const opened: PullRequestSummary[] = [];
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
