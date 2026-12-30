// @vitest-environment jsdom
// Screen-level tests for the PR detail header, reviewers row and actions menu lifted from GOAT 1
// (PullRequestDetailLayout.tsx PullRequestDetailHeaderBody, PullRequestSummaryTab.tsx Reviewers MetaRow,
// PullRequestActionsMenu.tsx Open on host / Copy link / Copy number).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PullRequestDetail } from "@goat2/contracts-rs";
import { V1Boundary } from "../V1Boundary.tsx";
import { installForgePort, type ForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures.ts";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";

let container: HTMLDivElement;
let root: Root;
let writeText: ReturnType<typeof vi.fn>;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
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
  writeText = vi.fn(async () => {});
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2026-12-01T10:00:00Z"));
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
  vi.useRealTimers();
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

async function renderDetail(detail: PullRequestDetail = PR_DETAIL) {
  installForgePort(createTestForgePort({ enabled: true, detail }));
  await act(async () => {
    root.render(
      <V1Boundary>
        <V1PullRequestDetailSurface
          threadId="t1"
          cwd="/repo"
          reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }}
          detailTab="summary"
          visible
          onChangeDetailTab={() => {}}
          onBackToList={() => {}}
        />
      </V1Boundary>,
    );
  });
  await flush();
}

function byAria(label: string): HTMLElement | null {
  return document.body.querySelector<HTMLElement>(`[aria-label="${label}"]`);
}

describe("PR detail header and actions (GOAT 1 parity)", () => {
  it("shows the author, when it was updated, base <- head, and the file and line counts", async () => {
    await renderDetail();
    const meta = container.querySelector("[data-pr-detail-meta]");
    expect(meta).not.toBeNull();
    const authorLine = meta?.querySelector("[data-pr-detail-author-line]")?.textContent ?? "";
    expect(authorLine).toContain("jun");
    expect(authorLine).toContain("updated 2h ago");
    const branches = meta?.querySelector("[data-pr-detail-branches]");
    // GOAT 1 reads base first: "goat2 <- goat2_neon_s12_forge_ui".
    expect(branches?.textContent?.indexOf("goat2")).toBe(0);
    expect(branches?.querySelector('[aria-label="receives changes from"]')).not.toBeNull();
    expect(branches?.textContent).toContain("goat2_neon_s12_forge_ui");
    expect(meta?.textContent).toContain("8 files");
    expect(meta?.textContent).toContain("+340");
  });

  it("copies the head branch name from the header", async () => {
    await renderDetail();
    const copyBranch = byAria("Copy pull request branch");
    expect(copyBranch).not.toBeNull();
    await act(async () => {
      copyBranch?.click();
    });
    await flush();
    expect(writeText).toHaveBeenCalledWith("goat2_neon_s12_forge_ui");
  });

  it("lists reviewers in a Reviewers row and says None when nobody was asked", async () => {
    await renderDetail();
    const row = container.querySelector("[data-pr-detail-reviewers]");
    expect(row?.textContent).toContain("Reviewers");
    expect(row?.textContent).toContain("reviewer");

    await act(async () => {
      root.unmount();
    });
    root = createRoot(container);
    await renderDetail({ ...PR_DETAIL, reviewers: [] });
    expect(container.querySelector("[data-pr-detail-reviewers]")?.textContent).toContain("None");
  });

  it("More actions copies the pull request link and number", async () => {
    await renderDetail();
    const openMenu = async () => {
      await act(async () => {
        byAria("More pull request actions")?.click();
      });
      await flush();
    };
    const item = (label: string) =>
      [...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((node) =>
        node.textContent?.includes(label),
      );

    await openMenu();
    expect(item("Open on github.com")).toBeDefined();
    await act(async () => {
      item("Copy link")?.click();
    });
    await flush();
    expect(writeText).toHaveBeenCalledWith(PR_OPEN.url);

    await openMenu();
    await act(async () => {
      item("Copy PR number")?.click();
    });
    await flush();
    expect(writeText).toHaveBeenCalledWith("#7712");
  });

  it("renders the PR description section before reviewers and CI checks in Summary tab", async () => {
    await renderDetail();
    const descriptionSection = container.querySelector("[data-pr-detail-description-section]");
    const reviewersSection = container.querySelector("[data-pr-detail-reviewers]");
    const checksSection = container.querySelector("[data-pr-detail-checks-section]");
    expect(descriptionSection).not.toBeNull();
    expect(reviewersSection).not.toBeNull();
    expect(checksSection).not.toBeNull();
    expect(
      descriptionSection!.compareDocumentPosition(reviewersSection!) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      reviewersSection!.compareDocumentPosition(checksSection!) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("clears the loading state instead of orphaning it when hidden mid-fetch", async () => {
    let resolveDetail!: (value: { summary: typeof PR_OPEN; detail: PullRequestDetail }) => void;
    const base = createTestForgePort({ enabled: true, detail: PR_DETAIL });
    installForgePort({
      ...base,
      getPullRequest: () =>
        new Promise((resolve) => {
          resolveDetail = resolve;
        }),
    });

    const renderWithVisible = async (visible: boolean) => {
      await act(async () => {
        root.render(
          <V1Boundary>
            <V1PullRequestDetailSurface
              cwd="/repo"
              reference={PR_OPEN}
              threadId="thr-1"
              visible={visible}
              detailTab="summary"
              onChangeDetailTab={() => {}}
              onBackToList={() => {}}
            />
          </V1Boundary>,
        );
      });
    };

    await renderWithVisible(true);
    expect(container.querySelector("[data-pr-detail-skeleton]")).not.toBeNull();

    // Hide while in flight: loading must clear instead of remaining orphaned.
    await renderWithVisible(false);
    expect(container.querySelector("[data-pr-detail-skeleton]")).toBeNull();
    resolveDetail({ summary: PR_OPEN, detail: PR_DETAIL });
  });
});


async function renderRefreshable(getPullRequest: (version: number) => ReturnType<ForgePort["getPullRequest"]>) {
  const listeners = new Set<() => void>();
  let version = 0;
  installForgePort({
    ...createTestForgePort({ enabled: true, detail: PR_DETAIL }),
    subscribe(listener) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    getVersion: () => version,
    getPullRequest: () => getPullRequest(version),
  });
  await act(async () => root.render(<V1Boundary><V1PullRequestDetailSurface cwd="/repo" threadId="t1" reference={PR_OPEN} visible detailTab="summary" onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>));
  await flush();
  return async () => { await act(async () => { version++; for (const l of listeners) l(); }); await flush(); };
}

it("keeps one assignees row and one milestone row when the reviewers row goes away", async () => {
  const { reviewers, ...rest } = PR_DETAIL;
  const people = { ...rest, assignees: [], milestone: { current: null } };
  const refresh = await renderRefreshable(async (version) => ({ summary: PR_OPEN, detail: version ? people : { ...people, reviewers } } as never));
  const rows = () => ["[data-pr-detail-assignees]", "[data-pr-detail-milestone]"].map((row) => container.querySelectorAll(row).length);
  expect(rows()).toEqual([1, 1]);
  await refresh();
  expect(rows()).toEqual([1, 1]);
});

it("purges an old detail and title as soon as a refresh is denied", async () => {
  const refresh = await renderRefreshable(async (version) => {
    if (version) throw Object.assign(new Error("denied"), { code: "permission_denied" });
    return { summary: PR_OPEN, detail: PR_DETAIL };
  });
  expect(container.textContent).toContain(PR_OPEN.title);
  await refresh();
  expect(container.textContent).toContain("denied");
  expect(container.textContent).not.toContain(PR_OPEN.title);
  expect(container.textContent).not.toContain(PR_DETAIL.body);
});
