// @vitest-environment jsdom
import { act } from "react";
import {
  cardsById, installSidebarDom, installSidebarSearch, offlineSidebarClient, pressSearchKeys,
  sidebarCard, sidebarListProps, sidebarRoot, sidebarTree, typeSearch,
} from "./__tests__/sidebarFixtures.tsx";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project as WireProject, ThreadCard } from "@goat2/contracts-rs";
import { project__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import type { HostThreadSearcher } from "../palette/search.ts";
import { tick } from "../host/client.test-utils.ts";
import { setGoat2Navigator, type NavigateOptions } from "../npm-shims/tanstack-react-router";
import { closeThreadFind, useThreadFindStore } from "../components/chat/threadFindStore.ts";
import { scopedThreadKey, scopeThreadRef } from "@goat2/client/scoped-refs";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { threadKey } from "../host/threadIdentity.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { V1I18n } from "../i18n.tsx";
import { clearPalettePortStateForTests } from "../palette/palettePort.ts";
import {
  DeferredSidebarSearchResults,
  clearThreadSidebarScope,
  clearThreadSidebarSearch,
  resolveNewChatShortcutLabel,
  ThreadSidebarHeader,
} from "./ThreadSidebarHeader.tsx";
import {
  __resetKeybindingsForTests,
  getResolvedKeybindings,
  upsertLocalKeybindingRule,
} from "../keybindingsStore.ts";
import { ThreadSidebarList } from "./ThreadSidebarList.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const navigated: NavigateOptions[] = [];

beforeEach(async () => {
  await DeferredSidebarSearchResults.preload();
  navigated.length = 0;
  setGoat2Navigator((opts) => navigated.push(opts));
  installSidebarDom();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  clearThreadSidebarSearch();
  clearThreadSidebarScope();
  closeThreadFind();
  clearPalettePortStateForTests();
  setGoat2Navigator(() => {});
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("ThreadSidebarHeader openProjectSettings navigation", () => {
  it("navigates to /settings/projects with the clicked project's id instead of showing an unavailable notice", async () => {
    const project = project__example as unknown as WireProject;
    const { container, render, unmount } = sidebarRoot();
    render(<ThreadSidebarHeader projects={[project]} onNewThread={() => {}} onOpenThread={() => {}} />);
    cleanup = unmount;

    const filterBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Filter threads by project"]',
    );
    expect(filterBtn).not.toBeNull();

    await act(async () => {
      filterBtn!.click();
      await tick(15);
    });

    const settingsBtn = document.body.querySelector<HTMLButtonElement>(
      `button[title="Project settings for ${project.title}"]`,
    );
    expect(settingsBtn).not.toBeNull();

    await act(async () => {
      settingsBtn!.click();
      await tick(10);
    });

    expect(navigated).toEqual([
      { to: "/settings/projects", search: { projectId: project.id } },
    ]);
    expect(container.querySelector("[data-sidebar-header-notice]")).toBeNull();
  });
});

function makeSidebarCard(id: string, title: string): ThreadCard {
  return sidebarCard(id, title, "2026-11-30T12:00:00.000Z") as unknown as ThreadCard;
}

function mountSearchList(list: React.ReactElement, opened: string[], projects: WireProject[]) {
  const { container, render, unmount } = sidebarRoot();
  const client = offlineSidebarClient();
  render(sidebarTree(
    client,
    <div>
      <ThreadSidebarHeader projects={projects} onNewThread={() => {}} onOpenThread={(id) => opened.push(id)} />
      {list}
    </div>,
  ));
  cleanup = () => unmount(() => client.close());
  return container;
}

function mountSearch(cards: Record<string, ThreadCard>, searcher: HostThreadSearcher, projects: WireProject[] = []) {
  const opened: string[] = [];
  installSidebarSearch(() => cards, searcher);
  const props = sidebarListProps({ cards, projects, onOpenThread: (id) => opened.push(id) });
  const container = mountSearchList(<ThreadSidebarList {...props} />, opened, projects);
  return { container, opened };
}

function settleSearch() {
  return act(async () => {
    vi.advanceTimersByTime(300);
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("DECISIONS 2143e084920: ThreadSidebarHeader + ThreadSidebarList inline thread search", () => {
  it("combines title matches with live host message matches in SidebarSearchResultRow, opens on click, and clears on Escape", async () => {
    vi.useFakeTimers();
    try {
      const titleCard = makeSidebarCard("t-title", "Billing invoice retry");
      const contentCard = makeSidebarCard("t-content", "Release checklist");
      const cards = cardsById(titleCard, contentCard);
      const searchCalls: string[] = [];
      const { container, opened } = mountSearch(cards, async (request) => {
        searchCalls.push(request.query);
        return {
          matches: [
            {
              threadId: contentCard.id,
              title: contentCard.title,
              source: "assistant_message",
              snippet: "Verified billing webhook signature in staging",
              updatedAt: "2026-11-30T12:05:00.000Z",
            },
          ],
        };
      });

      const input = container.querySelector<HTMLInputElement>('input[aria-label="Search threads"]');
      expect(input).not.toBeNull();
      await typeSearch(input!, "billing");

      // Advance past usePaletteRemoteThreadSearch debounce and flush promise.
      await settleSearch();

      expect(searchCalls).toContain("billing");
      const resultsList = container.querySelector('#sidebar-thread-search-results');
      expect(resultsList).not.toBeNull();
      const options = [...resultsList!.querySelectorAll<HTMLButtonElement>('[role="option"]')];
      expect(options.length).toBe(2);
      expect(resultsList!.textContent).toContain("Billing invoice retry");
      expect(resultsList!.textContent).toContain("Release checklist");
      expect(resultsList!.textContent).toContain("Verified billing webhook signature in staging");

      // Clicking a search result opens the thread and clears the inline search query.
      await act(async () => {
        options[1]!.click();
      });
      expect(opened).toEqual(["t-content"]);
      expect(input!.value).toBe("");
      expect(container.querySelector('#sidebar-thread-search-results')).toBeNull();

      // Typing again and pressing Escape clears inline search and restores the normal list.
      await typeSearch(input!, "billing");
      expect(container.querySelector('#sidebar-thread-search-results')).not.toBeNull();
      await pressSearchKeys(input!, "Escape");
      expect(input!.value).toBe("");
      expect(container.querySelector('#sidebar-thread-search-results')).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("immediately drops stale message matches across unrelated queries so Enter cannot open the prior match and never flashes stale status", async () => {
    vi.useFakeTimers();
    try {
      const firstCard = makeSidebarCard("t-billing-msg", "Ops runbook");
      const secondCard = makeSidebarCard("t-deploy-msg", "Deploy notes");
      const cards = cardsById(firstCard, secondCard);
      const { container, opened } = mountSearch(cards, async (request) => {
        if (request.query === "billing") {
          return {
            matches: [
              {
                threadId: firstCard.id,
                title: firstCard.title,
                source: "assistant_message",
                snippet: "Updated billing retry backoff",
                updatedAt: "2026-11-30T12:05:00.000Z",
              },
            ],
          };
        }
        return { matches: [] };
      });

      const input = container.querySelector<HTMLInputElement>('input[aria-label="Search threads"]')!;

      // Render-1 of "billing" (before debounce settles): shows "Searching thread messages…", NOT "No threads found".
      await typeSearch(input, "billing");
      expect(container.querySelector('[role="status"]')?.textContent).toBe("Searching thread messages…");

      // Settle "billing" -> shows Ops runbook match.
      await settleSearch();
      expect(container.querySelector("#sidebar-thread-search-results")?.textContent).toContain("Ops runbook");

      // Switch to unrelated query "zzzzzz": stale "billing" match drops immediately, status shows searching,
      // and pressing Enter CANNOT open "t-billing-msg".
      await typeSearch(input, "zzzzzz");
      expect(container.querySelector("#sidebar-thread-search-results")).toBeNull();
      expect(container.querySelector('[role="status"]')?.textContent).toBe("Searching thread messages…");
      await pressSearchKeys(input, "Enter");
      expect(opened).toEqual([]);

      // Once "zzzzzz" settles with 0 matches, status transitions honestly to "No threads found".
      await settleSearch();
      expect(container.querySelector('[role="status"]')?.textContent).toBe("No threads found");
    } finally {
      vi.useRealTimers();
    }
  });

  it("supports ArrowDown/ArrowUp/Enter keyboard navigation and recovers cleanly from failed searches without render-1 error flash", async () => {
    vi.useFakeTimers();
    try {
      const firstCard = makeSidebarCard("t-alpha", "Alpha billing task");
      const secondCard = makeSidebarCard("t-beta", "Beta billing task");
      const cards = cardsById(firstCard, secondCard);
      const { container, opened } = mountSearch(cards, async (request) => {
        if (request.query === "failquery") {
          throw new Error("Host index unavailable");
        }
        return { matches: [] };
      });

      const input = container.querySelector<HTMLInputElement>('input[aria-label="Search threads"]')!;

      // Keyboard ArrowDown -> ArrowUp -> ArrowDown -> Enter selects second result.
      await typeSearch(input, "billing");
      const options = [...container.querySelectorAll<HTMLButtonElement>('#sidebar-thread-search-results [role="option"]')];
      expect(options.length).toBe(2);
      expect(options[0]!.getAttribute("aria-selected")).toBe("true");

      await pressSearchKeys(input, "ArrowDown");
      expect(options[1]!.getAttribute("aria-selected")).toBe("true");

      await pressSearchKeys(input, "ArrowUp");
      expect(options[0]!.getAttribute("aria-selected")).toBe("true");

      await pressSearchKeys(input, "ArrowDown", "Enter");
      expect(opened).toEqual(["t-beta"]);
      expect(input.value).toBe("");

      // Failed search renders error status once settled, and a new query clears error immediately without render-1 flash.
      await typeSearch(input, "failquery");
      expect(container.querySelector('[role="status"]')?.textContent).toBe("Searching thread messages…");

      await settleSearch();
      expect(container.querySelector('[role="status"]')?.textContent).toBe("Couldn't search thread messages.");

      await typeSearch(input, "freshquery");
      expect(container.querySelector('[role="status"]')?.textContent).toBe("Searching thread messages…");
    } finally {
      vi.useRealTimers();
    }
  });

  it("invokes openThreadFindOnQuery on both click and Enter for message-matched sidebar results, and forwards project scope to useThreadSearch", async () => {
    vi.useFakeTimers();
    try {
      const project = project__example as unknown as WireProject;
      const titleCard: ThreadCard = {
        ...makeSidebarCard("t-title-hit", "Billing invoice retry"),
        projectId: project.id,
      };
      const messageCard: ThreadCard = {
        ...makeSidebarCard("t-msg-hit", "Release checklist"),
        projectId: project.id,
      };
      const cards = cardsById(titleCard, messageCard);
      const requests: Array<{ query: string; projectIds?: ReadonlyArray<string> }> = [];
      const { container, opened } = mountSearch(cards, async (request) => {
        requests.push({
          query: request.query,
          ...(request.projectIds ? { projectIds: request.projectIds } : {}),
        });
        return {
          matches: [
            {
              threadId: messageCard.id,
              projectId: project.id,
              title: messageCard.title,
              source: "assistant_message",
              snippet: "Verified billing webhook signature in staging",
              messageId: "msg-billing-99",
              updatedAt: "2026-11-30T12:05:00.000Z",
            },
          ],
        };
      }, [project]);

      // Scope sidebar to `project` via the project filter menu.
      const filterBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Filter threads by project"]')!;
      await act(async () => {
        filterBtn.click();
        vi.advanceTimersByTime(20);
      });
      const projectItem = [...document.body.querySelectorAll<HTMLElement>('[role="option"]')].find((el) =>
        el.textContent?.includes(project.title),
      );
      expect(projectItem).toBeDefined();
      await act(async () => {
        projectItem!.click();
        vi.advanceTimersByTime(20);
      });

      const input = container.querySelector<HTMLInputElement>('input[aria-label="Search threads"]')!;
      const expectedKey = scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(messageCard.id)));

      // 1. Search with project scope active -> searcher receives projectIds, clicking message-matched row opens ThreadFind.
      await typeSearch(input, "billing");
      await settleSearch();

      expect(requests.at(-1)).toEqual({ query: "billing", projectIds: [project.id] });
      const options = [...container.querySelectorAll<HTMLButtonElement>('#sidebar-thread-search-results [role="option"]')];
      expect(options).toHaveLength(2);

      // Clicking the message-matched result opens the thread AND opens ThreadFind at msg-billing-99.
      await act(async () => {
        options[1]!.click();
      });
      expect(opened).toEqual([messageCard.id]);
      expect(useThreadFindStore.getState().threadKey).toBe(expectedKey);
      expect(useThreadFindStore.getState().query).toBe("billing");
      expect(useThreadFindStore.getState().start).toEqual({ entryId: "msg-billing-99", occurrence: 0 });

      // 2. Re-search and select the message-matched result via ArrowDown + Enter -> also opens ThreadFind!
      closeThreadFind();
      await typeSearch(input, "billing");
      await settleSearch();
      await pressSearchKeys(input, "ArrowDown", "Enter");
      expect(opened).toEqual([messageCard.id, messageCard.id]);
      expect(useThreadFindStore.getState().threadKey).toBe(expectedKey);
      expect(useThreadFindStore.getState().query).toBe("billing");
      expect(useThreadFindStore.getState().start).toEqual({ entryId: "msg-billing-99", occurrence: 0 });
    } finally {
      vi.useRealTimers();
    }
  });

  it("matches remote peer message hits, shows machine label, and opens machine-scoped threadKey on Enter", async () => {
    vi.useFakeTimers();
    try {
      const remoteCard: ThreadCard = {
        ...makeSidebarCard("t-shared", "Peer billing check"),
        machine: { nodeId: "m2", name: "Mac Studio" },
      };
      const localCard: ThreadCard = makeSidebarCard("t-shared", "Local unrelated");
      const remoteOpenKey = threadKey("t-shared", remoteCard.machine);
      let lastRequest: Record<string, unknown> | null = null;
      const opened: string[] = [];
      installSidebarSearch(() => ({}), async (request) => {
        lastRequest = request as unknown as Record<string, unknown>;
        return {
          matches: [
            {
              threadId: "t-shared",
              host: "m2",
              hostName: "Mac Studio",
              kind: "user",
              title: "Peer billing check",
              source: "assistant_message",
              snippet: "Verified peer notarization key",
              messageId: "msg-peer-42",
              updatedAt: "2026-11-30T12:05:00.000Z",
            },
          ],
        };
      });
      const noop = () => {};
      const remoteProps = {
        cards: {
          [localCard.id]: localCard,
          [remoteOpenKey]: remoteCard,
        },
        activeThreadId: null,
        now: "2026-11-30T12:10:00.000Z",
        foldOpen: false,
        onToggleFold: noop,
        snoozedOpen: false,
        onToggleSnoozed: noop,
        onOpenThread: (id: string) => opened.push(id),
        onRename: async () => true,
        onDelete: async () => {},
        onPin: async () => {},
        onUnpin: async () => {},
        onMarkUnread: async () => {},
        onSettle: async () => {},
        onUnsnooze: async () => {},
        onSnooze: async () => {},
        onKeepActive: async () => {},
        onClearRead: async () => {},
      } as unknown as React.ComponentProps<typeof ThreadSidebarList>;
      const container = mountSearchList(<ThreadSidebarList {...remoteProps} />, opened, []);

      const input = container.querySelector<HTMLInputElement>('input[aria-label="Search threads"]')!;
      await typeSearch(input, "notarization");
      await settleSearch();

      expect(lastRequest).toMatchObject({ query: "notarization", kinds: ["user"], excludeSideChats: true });
      const options = [...container.querySelectorAll<HTMLButtonElement>('#sidebar-thread-search-results [role="option"]')];
      expect(options).toHaveLength(1);
      expect(options[0]!.textContent).toContain("Peer billing check");
      expect(options[0]!.textContent).toContain("Verified peer notarization key");

      await pressSearchKeys(input, "Enter");
      expect(opened).toEqual([remoteOpenKey]);
      expect(useThreadFindStore.getState().threadKey).toBe(
        scopedThreadKey(scopeThreadRef(EnvironmentId.make("m2"), ThreadId.make("t-shared"))),
      );
      expect(useThreadFindStore.getState().start).toEqual({ entryId: "msg-peer-42", occurrence: 0 });
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("ThreadSidebarHeader + New chat shortcut badge (chat.new)", () => {
  afterEach(() => {
    __resetKeybindingsForTests();
  });

  it("displays ⌘N (not ⇧⌘O) by default on macOS and Ctrl+N on non-Mac, while honoring custom overrides", () => {
    __resetKeybindingsForTests();
    const originalPlatform = Object.getOwnPropertyDescriptor(navigator, "platform");
    Object.defineProperty(navigator, "platform", { value: "MacIntel", configurable: true });
    try {
      const { container, render, unmount } = sidebarRoot();
      render(
        <V1I18n>
          <ThreadSidebarHeader projects={[]} onNewThread={() => {}} onOpenThread={() => {}} />
        </V1I18n>,
      );
      cleanup = unmount;

      const badge = () => container.querySelector<HTMLElement>("[data-sidebar-new-chat] kbd")?.textContent ?? null;
      // Default multi-binding (mod+n + legacy mod+shift+o) shows ⌘N, never ⇧⌘O.
      expect(badge()).toBe("⌘N");
      expect(badge()).not.toBe("⇧⌘O");

      // Non-Mac platforms show Ctrl+N for the same default config.
      expect(resolveNewChatShortcutLabel(getResolvedKeybindings(), "Win32")).toBe("Ctrl+N");

      // Custom override replacing mod+n updates the badge immediately to the user's binding.
      act(() => {
        const res = upsertLocalKeybindingRule({
          command: "chat.new",
          key: "mod+alt+n",
          when: "!terminalFocus",
          replace: { command: "chat.new", key: "mod+n", when: "!terminalFocus" },
        });
        expect(res.ok).toBe(true);
      });
      expect(badge()).toBe("⌥⌘N");

      // Resetting back to defaults restores ⌘N; shadowing mod+n with another command falls back to ⇧⌘O.
      act(() => {
        __resetKeybindingsForTests();
      });
      expect(badge()).toBe("⌘N");

      act(() => {
        const shadow = upsertLocalKeybindingRule({
          command: "sidebar.toggle",
          key: "mod+n",
          replace: { command: "sidebar.toggle", key: "mod+b" },
        });
        expect(shadow.ok).toBe(true);
      });
      expect(badge()).toBe("⇧⌘O");
    } finally {
      if (originalPlatform) {
        Object.defineProperty(navigator, "platform", originalPlatform);
      }
    }
  });
});
