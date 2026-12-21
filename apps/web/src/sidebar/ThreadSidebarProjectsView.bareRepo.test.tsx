// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import type { SidebarProjectSnapshot } from "../sidebarProjectGrouping.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { cardShell, type Goat2SidebarCard } from "./cardShell.ts";
import { ThreadSidebarProjectsView } from "./ThreadSidebarProjectsView.tsx";
import { makeCard, makeProjectGroup } from "./testing/projectViewFixtures.ts";

vi.mock("../hooks/useSettings.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../hooks/useSettings.ts")>();
  return {
    ...actual,
    useClientSettings: (selector: (s: { sidebarThreadPreviewCount: number }) => unknown) =>
      selector({ sidebarThreadPreviewCount: 10 }),
  };
});

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const keyOf = (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) =>
  `${thread.environmentId}::${thread.id}`;

let cleanups: Array<() => void> = [];

function render(cards: Goat2SidebarCard[], groups: SidebarProjectSnapshot[]) {
  const byId = Object.fromEntries(cards.map((c) => [c.id, c]));
  const shells: EnvironmentThreadShell[] = [];
  const cardByKey = new Map<string, Goat2SidebarCard>();
  for (const card of cards) {
    const shell = cardShell(card, byId);
    if (!shell) throw new Error(`Failed to decode card ${card.id}`);
    shells.push(shell);
    cardByKey.set(keyOf(shell), card);
  }
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() =>
    root.render(
      createElement(ThreadSidebarProjectsView, {
        roots: shells,
        pinnedRows: [],
        projectGroups: groups,
        scopedKeys: null,
        cardByKey,
        activeRootKey: null,
        sidebarThreadSortOrder: "updated_at",
        nowMs: Date.parse("2026-12-01T16:00:00.000Z"),
        keyOf,
        sectionOf: () => "settled" as const,
        renderRow: (t) => createElement("li", { key: keyOf(t), "data-row-id": t.id }, t.title),
      }),
    ),
  );
  cleanups.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return host;
}

const rowsOf = (host: HTMLElement, groupKey: string) =>
  [...host.querySelectorAll<HTMLElement>(`[data-project-group="${groupKey}"] [data-row-id]`)].map(
    (el) => el.dataset.rowId,
  );

const groupsOf = (host: HTMLElement) =>
  [...host.querySelectorAll<HTMLElement>("[data-project-group]")].map((group) => ({
    key: group.dataset.projectGroup!,
    name: group.querySelector("[data-project-group-toggle] span.truncate")?.textContent ?? "",
    machine: group.querySelector("[data-project-machine]")?.textContent ?? null,
    rows: rowsOf(host, group.dataset.projectGroup!).sort(),
  }));

beforeEach(() => {
  cleanups = [];
  window.localStorage.clear();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  window.localStorage.clear();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("ThreadSidebarProjectsView bare-repo bootstrap display and grouping", () => {
  const bareRoot = "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git";
  const worktreePath = "/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-135dd0628862eb6b";
  const cc01 = { nodeId: "node-cc01", name: "cc-01" };

  const bareCard = (id: string, machine?: { nodeId: string; name: string }) =>
    makeCard(id, {
      projectId: null,
      ...(machine ? { machine } : {}),
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-6" },
        runtimeMode: "full-access",
        cwd: bareRoot,
      },
      workspace: {
        mode: "worktree",
        root: bareRoot,
        worktreePath,
        branch: "fix/bare",
        baseRef: "goat2",
        managed: true,
        preparation: "ready",
      } as NonNullable<Goat2SidebarCard["workspace"]>,
      checkout: { mainRoot: bareRoot },
      repositoryKey: "github.com/goat-si/goat",
    });

  it("names a standalone bare-repo bootstrap folder bucket cleanly as goat", () => {
    const host = render([bareCard("bare-remote", cc01)], []);
    expect(groupsOf(host)).toEqual([
      {
        key: "folder:@node-cc01:repo:github.com/goat-si/goat",
        name: "goat",
        machine: "cc-01",
        rows: ["bare-remote"],
      },
    ]);
  });

  it("folds both local and remote bare-repo bootstrap threads into the registered goat repository group", () => {
    const goatGroup = {
      ...makeProjectGroup("proj-goat", "goat", "/Users/jun/Developer/goat"),
      repositoryIdentity: {
        canonicalKey: "github.com/goat-si/goat",
        locator: {
          source: "git-remote" as const,
          remoteName: "origin",
          remoteUrl: "https://github.com/goat-si/goat.git",
        },
      },
    };
    const host = render([bareCard("bare-local"), bareCard("bare-remote", cc01)], [goatGroup]);
    expect(rowsOf(host, "repo:proj-goat").sort()).toEqual(["bare-local", "bare-remote"]);
    expect(host.querySelector('[data-project-group^="folder:"]')).toBeNull();
  });
});
