// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import {
  resetLinkedPullRequestsForTests,
  usePullRequestLinking,
} from "./usePullRequestLinking.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(id: string): ThreadCard {
  const base = Object.values(demoWorld().threads)[0]!.card;
  return {
    ...base,
    id,
    kind: "user",
    sideChatOf: undefined,
  } as unknown as ThreadCard;
}

describe("usePullRequestLinking wired to link_thread_pull_request / unlink_thread_pull_request", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    resetLinkedPullRequestsForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    resetLinkedPullRequestsForTests();
    vi.restoreAllMocks();
  });

  it("links and unlinks multiple pull requests via FakeHost and reflects live state in canLink / isLinked", async () => {
    const world = demoWorld();
    const card = makeCard("t-pr-link");
    world.threads[card.id] = { card, lines: [] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const commandSpy = vi.spyOn(client, "command");

    let api: ReturnType<typeof usePullRequestLinking> | null = null;
    function Harness() {
      api = usePullRequestLinking(GOAT2_ENVIRONMENT_ID);
      return null;
    }

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness),
        }),
      );
      await new Promise((r) => setTimeout(r, 25));
    });

    const pr1 = "https://github.com/acme/repo/pull/42";
    const pr2 = "https://github.com/acme/repo/pull/99";
    const nonPr = "https://example.com/docs";
    const threadShell = { id: card.id, pullRequests: [] };
    const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card.id));

    expect((api as ReturnType<typeof usePullRequestLinking> | null)?.canLink(pr1)).toBe(true);
    expect((api as ReturnType<typeof usePullRequestLinking> | null)?.canLink(nonPr)).toBe(false);
    expect((api as ReturnType<typeof usePullRequestLinking> | null)?.isLinked(threadShell, pr1)).toBe(false);

    // Link PR #42
    await act(async () => {
      await (api as ReturnType<typeof usePullRequestLinking> | null)?.changeLink(threadRef, pr1, true);
    });
    expect(commandSpy).toHaveBeenCalledWith(
      {
        type: "link_thread_pull_request",
        threadId: "t-pr-link",
        pullRequest: { host: "github.com", repository: "acme/repo", number: 42 },
        url: pr1,
      },
      expect.any(String),
    );
    expect((api as ReturnType<typeof usePullRequestLinking> | null)?.isLinked(threadShell, pr1)).toBe(true);
    expect((api as ReturnType<typeof usePullRequestLinking> | null)?.isLinked(threadShell, pr2)).toBe(false);

    // Link a second PR #99 (multi-PR)
    await act(async () => {
      await (api as ReturnType<typeof usePullRequestLinking> | null)?.changeLink(threadRef, pr2, true);
    });
    expect((api as ReturnType<typeof usePullRequestLinking> | null)?.isLinked(threadShell, pr1)).toBe(true);
    expect((api as ReturnType<typeof usePullRequestLinking> | null)?.isLinked(threadShell, pr2)).toBe(true);

    // Unlink PR #42 while keeping PR #99 linked
    await act(async () => {
      await (api as ReturnType<typeof usePullRequestLinking> | null)?.changeLink(threadRef, pr1, false);
    });
    expect(commandSpy).toHaveBeenCalledWith(
      {
        type: "unlink_thread_pull_request",
        threadId: "t-pr-link",
        pullRequest: { host: "github.com", repository: "acme/repo", number: 42 },
      },
      expect.any(String),
    );
    expect((api as ReturnType<typeof usePullRequestLinking> | null)?.isLinked(threadShell, pr1)).toBe(false);
    expect((api as ReturnType<typeof usePullRequestLinking> | null)?.isLinked(threadShell, pr2)).toBe(true);
  });

  it("reports canLink false when disconnected and shows error toast if changeLink is invoked offline", async () => {
    const client = new HostClient(new OfflineTransport(), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-pr");

    let api: ReturnType<typeof usePullRequestLinking> | null = null;
    function Harness() {
      api = usePullRequestLinking(GOAT2_ENVIRONMENT_ID);
      return null;
    }

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness),
        }),
      );
    });

    const pr1 = "https://github.com/acme/repo/pull/7";
    expect((api as ReturnType<typeof usePullRequestLinking> | null)?.canLink(pr1)).toBe(false);

    // Still recognizes pre-existing pullRequests on the thread shell when cache has no override.
    expect(
      (api as ReturnType<typeof usePullRequestLinking> | null)?.isLinked(
        {
          id: "t-offline",
          pullRequests: [{ host: "github.com", repository: "acme/repo", number: 7 }],
        },
        pr1,
      ),
    ).toBe(true);

    await act(async () => {
      await (api as ReturnType<typeof usePullRequestLinking> | null)?.changeLink(
        scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-offline")),
        pr1,
        true,
      );
    });
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "error",
        title: "Could not link pull request",
      }),
    );
  });

  it("hydrates previously linked host PRs via thread_pull_request (deduped) so isLinked reflects pre-reload links", async () => {
    const world = demoWorld();
    const card = makeCard("t-pr-hydrate");
    world.threads[card.id] = { card, lines: [] };
    const fake = new FakeHost(world, { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const prUrl = "https://github.com/acme/repo/pull/314";

    const tprSpy = vi.spyOn(client, "threadPullRequest").mockResolvedValue({
      type: "command_result",
      ok: true,
      value: {
        threadPullRequest: {
          pullRequest: {
            host: "github.com",
            repository: "acme/repo",
            number: 314,
            url: prUrl,
            state: "open",
            title: "Existing PR #314",
            headBranch: "feat/pr",
            baseBranch: "main",
            isDraft: false,
            updatedAt: "2026-12-01T00:00:00.000Z",
            syncedAt: "2026-12-01T00:00:00.000Z",
          },
          pullRequests: [
            {
              host: "github.com",
              repository: "acme/repo",
              number: 314,
              url: prUrl,
              state: "open",
              title: "Existing PR #314",
              headBranch: "feat/pr",
              baseBranch: "main",
              isDraft: false,
              updatedAt: "2026-12-01T00:00:00.000Z",
              syncedAt: "2026-12-01T00:00:00.000Z",
            },
          ],
        },
      },
    } as unknown as Awaited<ReturnType<HostClient["threadPullRequest"]>>);

    const threadShell = { id: card.id };
    let latestLinked = false;
    function Harness() {
      const api = usePullRequestLinking(GOAT2_ENVIRONMENT_ID);
      latestLinked = api.isLinked(threadShell, prUrl);
      return createElement("div", { "data-linked": String(latestLinked) });
    }

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(Harness),
        }),
      );
      await new Promise((r) => setTimeout(r, 30));
    });

    expect(tprSpy).toHaveBeenCalledTimes(1);
    expect(tprSpy).toHaveBeenCalledWith({ threadId: card.id, refresh: false });
    expect(latestLinked).toBe(true);
    expect(container.querySelector('[data-linked="true"]')).not.toBeNull();
  });
});
