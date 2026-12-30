// @vitest-environment jsdom
import { ProjectId, type PullRequestSummary as V1PullRequestSummary } from "@goat2/contracts";
import type {
  ClientFrame,
  HostFrame,
  PullRequestDetail as WirePullRequestDetail,
  PullRequestSummary as WirePullRequestSummary,
} from "@goat2/contracts-rs";
import { AsyncResult } from "effect/reactivity";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { installForgePort, type ForgePort } from "../forge/forgePort";
import { installPalettePort, type PaletteHostPort } from "../palette/palettePort";
import { timelineHostAtom } from "../timeline/hostItems";
import {
  resolveForgeCwd,
  linkedPullRequestDetailAtom,
  pullRequestEnvironment,
  recordThreadPullRequestObservations,
  resetPullRequestObservationsForTests,
  useSharedPullRequestSummary,
} from "./pullRequests";
import { useSupportsMultiplePullRequests } from "../hooks/useSupportsMultiplePullRequests";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const PR_OPEN: WirePullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 7712,
  url: "https://github.com/goat-si/goat/pull/7712",
  state: "open",
  title: "Wire PR state seams",
  headBranch: "goat2_stream_7",
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-01T10:00:00Z",
  syncedAt: "2026-12-01T10:00:00Z",
  checksState: "pending",
  reviewDecision: "review-required",
  mergeability: "mergeable",
};

const PR_MERGED: WirePullRequestSummary = {
  ...PR_OPEN,
  state: "merged",
  updatedAt: "2026-12-01T10:05:00Z",
  syncedAt: "2026-12-01T10:05:00Z",
  checksState: "passing",
  reviewDecision: "approved",
};

function openForgeHost() {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport: Transport = {
    state: "closed",
    send(frame) {
      sent.push(frame);
    },
    onFrame(cb) {
      frameCb = cb;
      return () => {
        frameCb = null;
      };
    },
    onState(cb) {
      stateCb = cb;
      return () => {
        stateCb = null;
      };
    },
    close() {},
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  appAtomRegistry.set(timelineHostAtom, client);
  const open = () => stateCb?.("open");
  open();

  const emit = (frame: HostFrame) => frameCb?.(frame);
  const gets = () => sent.filter((f) => f.type === "pull_request_get");
  const statusSubs = () => sent.filter((f) => f.type === "subscribe_host_status");
  function status(fields: { forge: boolean; threadPrTracking?: boolean }) {
    // The client keeps its own subscription besides the feature's. A host answers each.
    for (const sub of statusSubs()) {
      emit({ type: "host_status", subId: sub.subId, ...fields } as HostFrame);
    }
  }

  async function answer(reqId: string, summary: WirePullRequestSummary, body?: string) {
    emit({
      type: "command_result",
      reqId,
      ok: true,
      value: {
        pullRequest: summary,
        ...(body === undefined ? {} : { pullRequestDetail: { summary, body, checks: [] } }),
      },
    });
    await Promise.resolve();
    await Promise.resolve();
  }
  return { sent, emit, gets, statusSubs, status, answer };
}

function summaryPort(overrides: Pick<ForgePort, "isEnabled" | "getPullRequest" | "subscribePullRequest">): ForgePort {
  return {
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus: async () => { throw new Error("unused"); },
    initGit: async () => { throw new Error("not used"); },
    runGitAction: async () => { throw new Error("unused"); },
    getThreadPullRequest: async () => ({ pullRequest: null }),
    ...overrides,
  };
}

function reference(number = 7712) {
  return { projectId: ProjectId.make("forge"), repository: "goat-si/goat", number };
}

describe("pullRequests seam", () => {
  let container: HTMLDivElement;
  let root: Root;
  let observed: V1PullRequestSummary | null;

  function Summary({ number, host }: { number?: number; host?: string }) {
    observed = useSharedPullRequestSummary(GOAT2_ENVIRONMENT_ID, {
      ...reference(number),
      ...(host === undefined ? {} : { host }),
    });
    return null;
  }

  beforeEach(() => {
    observed = null;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    resetPullRequestObservationsForTests();
    installForgePort(null);
    installPalettePort({ cwd: "/repo" } as unknown as PaletteHostPort);
    appAtomRegistry.set(timelineHostAtom, null);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    resetPullRequestObservationsForTests();
    installForgePort(null);
    installPalettePort(null);
    appAtomRegistry.set(timelineHostAtom, null);
  });

  it("selects the active thread execution cwd without changing project identity", () => {
    const card = { projectId: "project-a", engine: { cwd: "/repo" }, effectiveCwd: "/worktree" };
    const client = { getSnapshot: () => ({ state: { cards: { t: card } } }) } as unknown as HostClient;
    installPalettePort({ activeThreadId: "t", cwd: "/repo" } as unknown as PaletteHostPort);
    const input = { projectId: ProjectId.make("project-a"), host: "github.com", repository: "a/b", number: 1, cwd: null };
    expect(resolveForgeCwd(input, client)).toBe("/worktree");
    expect(resolveForgeCwd({ ...input, cwd: "/explicit" }, client)).toBe("/explicit");
    expect(resolveForgeCwd({ ...input, projectId: ProjectId.make("project-b") }, client)).toBe("/repo");
  });

  it("useSharedPullRequestSummary loads via ForgePort and updates live on subscribePullRequest", async () => {
    let pushDetail: ((detail: WirePullRequestDetail) => void) | null = null;
    const unsub = vi.fn();
    const getPullRequest = vi.fn(async () => ({ summary: PR_OPEN }));
    installForgePort(summaryPort({
      isEnabled: () => true,
      getPullRequest,
      subscribePullRequest: (_input, cb) => {
        pushDetail = cb;
        return unsub;
      },
    }));

    await act(async () => {
      root.render(<Summary host="github.com" />);
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(getPullRequest).toHaveBeenCalledTimes(1);
    expect(observed).toMatchObject({
      repository: "goat-si/goat",
      number: 7712,
      state: "open",
      checksState: "pending",
      provider: "github",
    });

    await act(async () => {
      pushDetail?.({ summary: PR_MERGED, body: "Merged cleanly" });
    });

    expect(observed).toMatchObject({
      state: "merged",
      checksState: "passing",
      reviewDecision: "approved",
    });

    // Stale open update must not overwrite merged state
    await act(async () => {
      pushDetail?.({ summary: PR_OPEN });
    });
    expect(observed).toMatchObject({ state: "merged" });

    await act(async () => {
      root.unmount();
    });
    expect(unsub).toHaveBeenCalledTimes(1);
    root = createRoot(container);
  });

  it("degrades cleanly without throwing when forge is disabled or getPullRequest rejects", async () => {
    const getPullRequest = vi.fn(async () => {
      throw new Error("network down");
    });
    const port = summaryPort({
      isEnabled: () => false,
      getPullRequest,
      subscribePullRequest: () => () => {},
    });
    installForgePort(port);

    await act(async () => {
      root.render(<Summary />);
      await Promise.resolve();
    });

    expect(getPullRequest).not.toHaveBeenCalled();
    expect(observed).toBeNull();

    // Now enable forge with failing getPullRequest: must degrade cleanly to null without unhandled rejection
    await act(async () => {
      installForgePort({ ...port, isEnabled: () => true });
      root.render(<Summary />);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getPullRequest).toHaveBeenCalledTimes(1);
    expect(observed).toBeNull();
  });

  it("pullRequestEnvironment.detail and linkedPullRequestDetailAtom gate on forge capability and update live on pull_request_changed", async () => {
    expect(
      pullRequestEnvironment.detail({ environmentId: GOAT2_ENVIRONMENT_ID, input: { repository: "", number: 0 } }),
    ).toBeNull();

    const h = openForgeHost();

    const atom = linkedPullRequestDetailAtom({
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { ...reference(), url: "https://github.com/goat-si/goat/pull/7712" },
    });
    expect(atom).not.toBeNull();

    const unmount = appAtomRegistry.mount(atom!);
    try {
      // Before host_status.forge === true, no pull_request_get frame is sent
      expect(h.gets()).toHaveLength(0);
      expect(AsyncResult.isInitial(appAtomRegistry.get(atom!))).toBe(true);

      // Advertise forge capability
      expect(h.statusSubs().length).toBeGreaterThan(0);
      h.status({ forge: true });

      const prGetFrame = h.gets()[0];
      expect(prGetFrame).toBeDefined();
      expect(prGetFrame?.cwd).toBe("/repo");
      expect(prGetFrame?.pullRequest).toEqual({
        host: "github.com",
        repository: "goat-si/goat",
        number: 7712,
      });

      h.emit({
        type: "command_result",
        reqId: prGetFrame!.reqId,
        ok: true,
        value: {
          pullRequest: PR_OPEN,
          pullRequestDetail: {
            summary: PR_OPEN,
            body: "Initial body",
            checks: [{ name: "ci", status: "pending", description: null, url: null }],
          },
        },
      } as HostFrame);
      await Promise.resolve();
      await Promise.resolve();

      const first = appAtomRegistry.get(atom!);
      expect(AsyncResult.isSuccess(first)).toBe(true);
      if (AsyncResult.isSuccess(first)) {
        expect(first.value.state).toBe("open");
        expect(first.value.body).toBe("Initial body");
        expect(first.value.checks).toHaveLength(1);
      }

      // Live pull_request_changed push updates the detail atom
      const prSubFrame = h.sent.find((f) => f.type === "subscribe_pull_request") as
        | { subId: string }
        | undefined;
      expect(prSubFrame).toBeDefined();
      h.emit({
        type: "pull_request_changed",
        subId: prSubFrame!.subId,
        detail: {
          summary: PR_MERGED,
          body: "Merged body",
          checks: [{ name: "ci", status: "success", description: "ok", url: null }],
        },
      } as HostFrame);

      const updated = appAtomRegistry.get(atom!);
      expect(AsyncResult.isSuccess(updated)).toBe(true);
      if (AsyncResult.isSuccess(updated)) {
        expect(updated.value.state).toBe("merged");
        expect(updated.value.body).toBe("Merged body");
      }
    } finally {
      unmount();
    }
  });

  it("reads an open pull request detail again with refresh when the host's pull_request_refreshes epoch moves, never on its first or a repeated epoch, and not while forge is off", async () => {
    const h = openForgeHost();
    const { gets, status, answer } = h;
    const atom = linkedPullRequestDetailAtom({
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { ...reference(), host: "github.com" },
    });
    const unmount = appAtomRegistry.mount(atom!);
    try {
      status({ forge: true, threadPrTracking: true });
      expect(gets()).toHaveLength(1);
      // The first read takes what the host has; only a refresh read asks for fresh data.
      expect(gets()[0]!.refresh).toBeUndefined();
      await answer(gets()[0]!.reqId, PR_OPEN, "Initial body");
      // The detail view watches the host's refresh feed (one subscription for the client).
      const feedSubs = h.sent.filter((f) => f.type === "subscribe_pull_request_refreshes") as Array<{ subId: string }>;
      expect(feedSubs).toHaveLength(1);
      const feedSubId = feedSubs[0]!.subId;
      // The first epoch only says where the host is; the same epoch again is no refresh.
      h.emit({ type: "pull_request_refreshes", subId: feedSubId, epoch: 41 } as HostFrame);
      h.emit({ type: "pull_request_refreshes", subId: feedSubId, epoch: 41 } as HostFrame);
      expect(gets()).toHaveLength(1);
      // A moved epoch reads the pull request again, past the caches, and the view shows the new state.
      h.emit({ type: "pull_request_refreshes", subId: feedSubId, epoch: 42 } as HostFrame);
      expect(gets()).toHaveLength(2);
      expect(gets()[1]).toMatchObject({ cwd: "/repo", refresh: true, pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 } });
      await answer(gets()[1]!.reqId, PR_MERGED, "Merged body");
      const updated = appAtomRegistry.get(atom!);
      expect(AsyncResult.isSuccess(updated) && updated.value.state).toBe("merged");
      expect(AsyncResult.isSuccess(updated) && updated.value.body).toBe("Merged body");
      // Re-reading does not open a second live pull request subscription.
      expect(h.sent.filter((f) => f.type === "subscribe_pull_request")).toHaveLength(1);
      // A refresh read that fails keeps the last good detail (the first read's failure is still shown).
      h.emit({ type: "pull_request_refreshes", subId: feedSubId, epoch: 43 } as HostFrame);
      expect(gets()).toHaveLength(3);
      h.emit({ type: "command_result", reqId: gets()[2]!.reqId, ok: false, error: { code: "forge_unavailable", message: "GitHub is unreachable." } } as unknown as HostFrame);
      await Promise.resolve();
      await Promise.resolve();
      const afterFailure = appAtomRegistry.get(atom!);
      expect(AsyncResult.isSuccess(afterFailure) && afterFailure.value.state).toBe("merged");

      // Forge goes off while the host still tracks pull requests: the view stops following the feed (its last watcher,
      // so the client leaves it) and a later epoch reads nothing, keeping the last good detail.
      status({ forge: false, threadPrTracking: true });
      expect(h.sent.some((f) => f.type === "unsubscribe" && (f as { subId: string }).subId === feedSubId)).toBe(true);
      h.emit({ type: "pull_request_refreshes", subId: feedSubId, epoch: 44 } as HostFrame);
      expect(gets()).toHaveLength(3);
      const kept = appAtomRegistry.get(atom!);
      expect(AsyncResult.isSuccess(kept) && kept.value.state).toBe("merged");
    } finally {
      unmount();
    }
  });

  it("useSharedPullRequestSummary reads past the ForgePort cache with refresh when the refresh epoch moves", async () => {
    const h = openForgeHost();
    const { gets } = h;
    await act(async () => {
      root.render(<Summary host="github.com" />);
    });
    // The app's own ForgePort (no override installed) over the real client.
    await act(async () => {
      h.status({ forge: true, threadPrTracking: true });
    });
    expect(gets()).toHaveLength(1);
    expect(gets()[0]).toMatchObject({ includeDetail: false });
    expect(gets()[0]!.refresh).toBeUndefined();
    await act(() => h.answer(gets()[0]!.reqId, PR_OPEN));
    expect(observed).toMatchObject({ state: "open" });
    const feedSub = h.sent.find((f) => f.type === "subscribe_pull_request_refreshes") as { subId: string } | undefined;
    expect(feedSub).toBeDefined();
    await act(async () => {
      h.emit({ type: "pull_request_refreshes", subId: feedSub!.subId, epoch: 7 } as HostFrame);
    });
    expect(gets()).toHaveLength(1);
    // Within the port's cache lifetime a plain read would answer from cache; the refresh read reaches the host.
    await act(async () => {
      h.emit({ type: "pull_request_refreshes", subId: feedSub!.subId, epoch: 8 } as HostFrame);
    });
    expect(gets()).toHaveLength(2);
    expect(gets()[1]).toMatchObject({ includeDetail: false, refresh: true });
    await act(() => h.answer(gets()[1]!.reqId, PR_MERGED));
    expect(observed).toMatchObject({ state: "merged" });
  });

  it("enables useSupportsMultiplePullRequests and hydrates observations for all pullRequests[]", async () => {
    expect(useSupportsMultiplePullRequests(GOAT2_ENVIRONMENT_ID)).toBe(true);

    const prSecondary: WirePullRequestSummary = {
      ...PR_OPEN,
      number: 7713,
      url: "https://github.com/goat-si/goat/pull/7713",
      title: "Second linked PR",
      headBranch: "goat2_stream_7_b",
      checksState: "passing",
    };

    const recorded = recordThreadPullRequestObservations(
      {
        pullRequest: PR_OPEN,
        pullRequests: [PR_OPEN, prSecondary],
      },
      { cwd: "/repo", currentBranch: "goat2_stream_7_b" },
    );
    expect(recorded.map((pr) => pr.number)).toEqual([7713, 7712]);

    await act(async () => {
      root.render(<Summary host="github.com" number={7713} />);
    });
    expect(observed).toMatchObject({
      number: 7713,
      title: "Second linked PR",
      checksState: "passing",
    });
  });

  it("notifies detail subscribers when one check changes status with the same count, body and summary", () => {
    const atom = linkedPullRequestDetailAtom({
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { ...reference(), host: "github.com" },
    });
    const detailWith = (checks: WirePullRequestDetail["checks"], reviewers: WirePullRequestDetail["reviewers"] = []) => ({
      pullRequest: PR_OPEN,
      detail: { summary: PR_OPEN, body: "Same body", checks, reviewers },
    } as unknown as Parameters<typeof recordThreadPullRequestObservations>[0]);
    recordThreadPullRequestObservations(
      detailWith([{ name: "ci", status: "pending", description: null, url: null }]),
      { cwd: "/repo" },
    );
    const seen: string[] = [];
    const unmount = appAtomRegistry.mount(atom!);
    const stop = appAtomRegistry.subscribe(atom!, (result) => {
      if (AsyncResult.isSuccess(result)) seen.push(result.value.checks.map((check) => check.status).join(","));
    });
    try {
      const first = appAtomRegistry.get(atom!);
      expect(AsyncResult.isSuccess(first) && first.value.checks[0]?.status).toBe("pending");

      const recordSuccess = (reviewers: WirePullRequestDetail["reviewers"] = []) => {
        const checks: WirePullRequestDetail["checks"] = [
          { name: "ci", status: "success", description: "All good", url: "https://ci.example/1" },
        ];
        recordThreadPullRequestObservations(detailWith(checks, reviewers), { cwd: "/repo" });
      };
      recordSuccess();
      const updated = appAtomRegistry.get(atom!);
      expect(AsyncResult.isSuccess(updated)).toBe(true);
      if (AsyncResult.isSuccess(updated)) {
        expect(updated.value.checks[0]).toMatchObject({ status: "success", description: "All good", url: "https://ci.example/1" });
      }
      expect(seen).toContain("success");

      // A requested reviewer added on its own also reaches subscribers.
      recordSuccess([{ login: "mira", name: null, avatarUrl: null }]);
      const withReviewer = appAtomRegistry.get(atom!);
      expect(AsyncResult.isSuccess(withReviewer) && withReviewer.value.reviewers.map((actor) => actor.login)).toEqual(["mira"]);

      // An identical observation does not notify again.
      const before = seen.length;
      recordSuccess([{ login: "mira", name: null, avatarUrl: null }]);
      expect(seen.length).toBe(before);

      // An older observation (stale read landing after a push) does not roll the checks back.
      recordThreadPullRequestObservations(
        {
          pullRequest: { ...PR_OPEN, updatedAt: "2026-12-01T09:00:00Z", syncedAt: "2026-12-01T09:00:00Z" },
          detail: {
            summary: { ...PR_OPEN, updatedAt: "2026-12-01T09:00:00Z", syncedAt: "2026-12-01T09:00:00Z" },
            body: "Same body",
            checks: [{ name: "ci", status: "pending", description: null, url: null }],
          },
        },
        { cwd: "/repo" },
      );
      const afterStale = appAtomRegistry.get(atom!);
      expect(AsyncResult.isSuccess(afterStale) && afterStale.value.checks[0]?.status).toBe("success");
    } finally {
      stop();
      unmount();
    }
  });
});
