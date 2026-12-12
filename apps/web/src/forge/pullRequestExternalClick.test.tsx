// @vitest-environment jsdom
// Cmd+click (macOS) / Ctrl+click (Windows, Linux) / middle-click on a PR card opens the PR in the system browser;
// a plain click keeps opening GOAT's built-in PR view (devlog 2026-12-09-pr-card-modifier-click-external-browser).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_OPEN } from "./forgeUi.fixtures.ts";
import {
  openPullRequestInSystemBrowserOnClick,
  pullRequestClickTarget,
  systemBrowserClickModifier,
} from "./pullRequestExternalClick.ts";
import { resetThreadPrDiscoveryHoldForTests } from "./threadPrDiscoveryHold.ts";
import { GitBranchPrRow } from "./V1GitActionControlsParts.tsx";
import { V1PullRequestsRow } from "./V1PullRequestsRow.tsx";
import { V1PullRequestsSurface } from "./V1PullRequestsSurface.tsx";
import { V1ThreadPrChip } from "./V1ThreadPrChip.tsx";
import { V1ThreadPrRows } from "./V1ThreadPrRows.tsx";
import { ThreadDetailsPrRows } from "../components/chat/ThreadDetailsPrRows.tsx";

const external = vi.hoisted(() => ({ open: vi.fn(async (_url: string) => {}) }));
vi.mock("../surfaces", () => ({ openExternalUrl: external.open }));
vi.mock("../surfaces.shell.ts", async (importOriginal) => ({ ...(await importOriginal<typeof import("../surfaces.shell.ts")>()), openExternalUrl: external.open }));
vi.mock("../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => null }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const MAC = "MacIntel";
const WINDOWS = "Win32";
const LINUX = "Linux x86_64";
const PR_SECOND: PullRequestSummary = { ...PR_OPEN, number: 7713, url: "https://github.com/goat-si/goat/pull/7713", title: "Second" };

let container: HTMLDivElement;
let root: Root;

function setPlatform(platform: string) {
  vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
}

beforeEach(() => {
  resetThreadPrDiscoveryHoldForTests();
  external.open.mockClear();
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
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

/** A pointer click (detail 1) unless init says otherwise; middle button dispatches auxclick like Chromium. */
function click(target: Element | null, init: MouseEventInit = {}): MouseEvent {
  if (!target) throw new Error("click target missing");
  const type = init.button === 1 ? "auxclick" : "click";
  const event = new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, detail: 1, ...init });
  act(() => {
    target.dispatchEvent(event);
  });
  return event;
}

describe("pullRequestClickTarget", () => {
  it.each([
    [MAC, { metaKey: true }, "system"],
    [MAC, { ctrlKey: true }, "ignore"],
    [MAC, {}, "app"],
    [WINDOWS, { ctrlKey: true }, "system"],
    [WINDOWS, { metaKey: true }, "app"],
    [LINUX, { ctrlKey: true }, "system"],
    [LINUX, { metaKey: true }, "app"],
    [LINUX, {}, "app"],
    [MAC, { button: 1 }, "system"],
    [WINDOWS, { button: 1 }, "system"],
    [WINDOWS, { button: 2, ctrlKey: true }, "app"],
    [MAC, { metaKey: true, detail: 0 }, "app"],
    [WINDOWS, { ctrlKey: true, detail: 0 }, "app"],
  ] as const)("%s %o -> %s", (platform, init, expected) => {
    const event = { button: 0, detail: 1, metaKey: false, ctrlKey: false, ...init };
    expect(pullRequestClickTarget(event, platform)).toBe(expected);
  });

  it("names the modifier with the same platform test", () => {
    expect(systemBrowserClickModifier(MAC)).toBe("⌘");
    expect(systemBrowserClickModifier(WINDOWS)).toBe("Ctrl");
    expect(systemBrowserClickModifier(LINUX)).toBe("Ctrl");
  });

  it("consumes a system-browser click and opens the URL through openExternalUrl", () => {
    setPlatform(MAC);
    const onSystemBrowser = vi.fn();
    const event = { button: 0, detail: 1, metaKey: true, ctrlKey: false, preventDefault: vi.fn(), stopPropagation: vi.fn() };
    expect(openPullRequestInSystemBrowserOnClick(event, PR_OPEN.url, onSystemBrowser)).toBe(true);
    expect(event.preventDefault).toHaveBeenCalledOnce();
    expect(event.stopPropagation).toHaveBeenCalledOnce();
    expect(external.open).toHaveBeenCalledWith(PR_OPEN.url);
    expect(onSystemBrowser).toHaveBeenCalledOnce();
  });

  it("swallows a Mac Ctrl+click without opening anything", () => {
    setPlatform(MAC);
    const onSystemBrowser = vi.fn();
    const event = { button: 0, detail: 1, metaKey: false, ctrlKey: true, preventDefault: vi.fn(), stopPropagation: vi.fn() };
    expect(openPullRequestInSystemBrowserOnClick(event, PR_OPEN.url, onSystemBrowser)).toBe(true);
    expect(external.open).not.toHaveBeenCalled();
    expect(onSystemBrowser).not.toHaveBeenCalled();
  });

  it("leaves a plain click alone", () => {
    setPlatform(MAC);
    const event = { button: 0, detail: 1, metaKey: false, ctrlKey: false, preventDefault: vi.fn(), stopPropagation: vi.fn() };
    expect(openPullRequestInSystemBrowserOnClick(event, PR_OPEN.url)).toBe(false);
    expect(event.preventDefault).not.toHaveBeenCalled();
    expect(external.open).not.toHaveBeenCalled();
  });
});

type Outcome = "system" | "ignore" | "app";

describe("PR cards open the system browser on Cmd/Ctrl/middle click", () => {
  const cases: ReadonlyArray<{ readonly name: string; readonly platform: string; readonly init: MouseEventInit; readonly outcome: Outcome }> = [
    { name: "macOS Cmd+click", platform: MAC, init: { metaKey: true }, outcome: "system" },
    { name: "macOS Ctrl+click", platform: MAC, init: { ctrlKey: true }, outcome: "ignore" },
    { name: "Windows Ctrl+click", platform: WINDOWS, init: { ctrlKey: true }, outcome: "system" },
    { name: "Windows Meta+click", platform: WINDOWS, init: { metaKey: true }, outcome: "app" },
    { name: "Linux Ctrl+click", platform: LINUX, init: { ctrlKey: true }, outcome: "system" },
    { name: "middle-click", platform: LINUX, init: { button: 1 }, outcome: "system" },
    { name: "Cmd+Enter (keyboard)", platform: MAC, init: { metaKey: true, detail: 0 }, outcome: "app" },
    { name: "plain click", platform: MAC, init: {}, outcome: "app" },
  ];

  // A system-browser click opens only the external URL; an ignored click opens nothing; any other opens the app view.
  function expectOutcome(opened: ReadonlyArray<unknown>, outcome: Outcome, url: string, event: MouseEvent) {
    if (outcome === "system") {
      expect(external.open).toHaveBeenCalledTimes(1);
      expect(external.open).toHaveBeenCalledWith(url);
      expect(event.defaultPrevented).toBe(true);
    } else {
      expect(external.open).not.toHaveBeenCalled();
    }
    expect(opened).toHaveLength(outcome === "app" ? 1 : 0);
  }

  it.each(cases)("details card rows (V1ThreadPrRows): $name", async ({ platform, init, outcome }) => {
    setPlatform(platform);
    const opened: PullRequestSummary[] = [];
    await act(async () => {
      root.render(<V1ThreadPrRows pullRequests={[PR_OPEN, PR_SECOND]} detailsByKey={{}} onOpenPullRequest={(pr) => opened.push(pr)} />);
    });
    const current = click(container.querySelector('[data-thread-pr-row="7712"]'), init);
    expectOutcome(opened, outcome, PR_OPEN.url, current);

    external.open.mockClear();
    opened.length = 0;
    click(container.querySelector("[data-thread-pr-show-more]"));
    expect(container.querySelector("[data-thread-pr-show-more]")?.getAttribute("aria-expanded")).toBe("true");
    const other = click(container.querySelector('[data-thread-pr-row="7713"]'), init);
    expectOutcome(opened, outcome, PR_SECOND.url, other);
  });

  it.each(cases)("compact chip (V1ThreadPrChip): $name", async ({ platform, init, outcome }) => {
    setPlatform(platform);
    installForgePort({ ...createTestForgePort({ enabled: true }), getThreadPullRequest: async () => ({ pullRequest: PR_OPEN }) });
    const opened: PullRequestSummary[] = [];
    await act(async () => {
      root.render(<V1ThreadPrChip threadId="t1" cwd="/repo" onOpenPullRequest={(pr) => opened.push(pr)} />);
    });
    await flush();
    const event = click(container.querySelector("[data-thread-pr-chip-open]"), init);
    expectOutcome(opened, outcome, PR_OPEN.url, event);
  });

  it.each(cases)("right panel list row (V1PullRequestsSurface): $name", async ({ platform, init, outcome }) => {
    setPlatform(platform);
    installForgePort(createTestForgePort({ enabled: true }));
    const opened: PullRequestSummary[] = [];
    await act(async () => {
      root.render(<V1Boundary><V1PullRequestsSurface threadId="t1" cwd="/repo" visible onSelectPullRequest={(pr) => opened.push(pr)} /></V1Boundary>);
    });
    await flush();
    const event = click(container.querySelector('[data-pr-list-row="7712"] button'), init);
    expectOutcome(opened, outcome, PR_OPEN.url, event);
  });

  it.each(cases)("Pulls screen row (V1PullRequestsRow): $name", async ({ platform, init, outcome }) => {
    setPlatform(platform);
    const selected: string[] = [];
    await act(async () => {
      root.render(
        <V1PullRequestsRow
          entry={{ key: "github.com/goat-si/goat#7712", projectId: "p1", projectName: "goat", cwd: "/repo", summary: PR_OPEN, involvement: "authored" } as unknown as import("react").ComponentProps<typeof V1PullRequestsRow>["entry"]}
          selected={false}
          onSelect={(entry) => selected.push(entry.key)}
          loadChecks={async () => []}
        />,
      );
    });
    const event = click(container.querySelector("[data-pulls-row-select]"), init);
    expectOutcome(selected, outcome, PR_OPEN.url, event);
  });

  it.each(cases)("v1 details panel rows (ThreadDetailsPrRows): $name", async ({ platform, init, outcome }) => {
    setPlatform(platform);
    const opened: PullRequestSummary[] = [];
    await act(async () => {
      root.render(<ThreadDetailsPrRows pullRequests={[PR_OPEN]} onOpenPullRequest={(pr) => opened.push(pr)} />);
    });
    const event = click(container.querySelector('[data-thread-details-pr-row="7712"]'), init);
    expectOutcome(opened, outcome, PR_OPEN.url, event);
  });

  it.each(cases)("branch PR row (GitBranchPrRow): $name", async ({ platform, init, outcome }) => {
    setPlatform(platform);
    const opened: PullRequestSummary[] = [];
    await act(async () => {
      root.render(
        <V1Boundary>
          <GitBranchPrRow pr={PR_OPEN} prLoading={false} branchToolbarShowsPr={false} onOpenPullRequest={(pr) => opened.push(pr)} />
        </V1Boundary>,
      );
    });
    const event = click(container.querySelector("[data-git-pr-row]"), init);
    expectOutcome(opened, outcome, PR_OPEN.url, event);
  });

  it("the chip's switcher closes its popover after a system-browser click", async () => {
    setPlatform(MAC);
    installForgePort({ ...createTestForgePort({ enabled: true }), getThreadPullRequest: async () => ({ pullRequest: PR_OPEN, pullRequests: [PR_OPEN, PR_SECOND] }) });
    const opened: PullRequestSummary[] = [];
    await act(async () => {
      root.render(<V1ThreadPrChip threadId="t1" cwd="/repo" onOpenPullRequest={(pr) => opened.push(pr)} />);
    });
    await flush();
    click(container.querySelector("[data-thread-pr-checks-trigger]"));
    await flush();
    const item = document.querySelector('[data-thread-pr-switcher-item="7713"]');
    expect(item).not.toBeNull();
    click(item, { metaKey: true });
    await flush();
    expect(external.open).toHaveBeenCalledWith(PR_SECOND.url);
    expect(opened).toEqual([]);
    expect(document.querySelector('[data-thread-pr-switcher-item="7713"]')).toBeNull();
  });
});

