// @vitest-environment jsdom
import { ProjectId, type PullRequestSummary as V1PullRequestSummary } from "@goat/contracts";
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
import { HostClient } from "../../../host/client.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../host/transport.ts";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { installForgePort, type ForgePort } from "../goat2/forge/forgePort";
import { installPalettePort, type PaletteHostPort } from "../goat2/palette/palettePort";
import { timelineHostAtom } from "../goat2/timeline/hostItems";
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

function makeHarness() {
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
  return {
    client,
    sent,
    open: () => stateCb?.("open"),
    close: () => stateCb?.("closed"),
    emit: (frame: HostFrame) => frameCb?.(frame),
  };
}

describe("pullRequests seam", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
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
    const port: ForgePort = {
      isEnabled: () => true,
      getVersion: () => 1,
      subscribe: () => () => {},
      getGitStatus: async () => {
        throw new Error("unused");
      },
      initGit: async () => { throw new Error("not used"); },
      runGitAction: async () => {
        throw new Error("unused");
      },
      getThreadPullRequest: async () => ({ pullRequest: null }),
      getPullRequest,
      subscribePullRequest: (_input, cb) => {
        pushDetail = cb;
        return unsub;
      },
    };
    installForgePort(port);

    let observed: V1PullRequestSummary | null = null;
    function Harness() {
      observed = useSharedPullRequestSummary(GOAT2_ENVIRONMENT_ID, {
        projectId: ProjectId.make("forge"),
        host: "github.com",
        repository: "goat-si/goat",
        number: 7712,
      });
      return null;
    }

    await act(async () => {
      root.render(<Harness />);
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
    const port: ForgePort = {
      isEnabled: () => false,
      getVersion: () => 1,
      subscribe: () => () => {},
      getGitStatus: async () => {
        throw new Error("unused");
      },
      initGit: async () => { throw new Error("not used"); },
      runGitAction: async () => {
        throw new Error("unused");
      },
      getThreadPullRequest: async () => ({ pullRequest: null }),
      getPullRequest,
      subscribePullRequest: () => () => {},
    };
    installForgePort(port);

    let observed: V1PullRequestSummary | null = null;
    function Harness() {
      observed = useSharedPullRequestSummary(GOAT2_ENVIRONMENT_ID, {
        projectId: ProjectId.make("forge"),
        repository: "goat-si/goat",
        number: 7712,
      });
      return null;
    }

    await act(async () => {
      root.render(<Harness />);
      await Promise.resolve();
    });

    expect(getPullRequest).not.toHaveBeenCalled();
    expect(observed).toBeNull();

    // Now enable forge with failing getPullRequest: must degrade cleanly to null without unhandled rejection
    await act(async () => {
      installForgePort({ ...port, isEnabled: () => true });
      root.render(<Harness />);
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

    const h = makeHarness();
    appAtomRegistry.set(timelineHostAtom, h.client);
    h.open();

    const atom = linkedPullRequestDetailAtom({
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: {
        projectId: ProjectId.make("forge"),
        repository: "goat-si/goat",
        number: 7712,
        url: "https://github.com/goat-si/goat/pull/7712",
      },
    });
    expect(atom).not.toBeNull();

    const unmount = appAtomRegistry.mount(atom!);
    try {
      // Before host_status.forge === true, no pull_request_get frame is sent
      expect(h.sent.filter((f) => f.type === "pull_request_get")).toHaveLength(0);
      expect(AsyncResult.isInitial(appAtomRegistry.get(atom!))).toBe(true);

      // Advertise forge capability
      // The client keeps one host_status subscription per connection besides the feature's own; a host answers each.
      const hostStatusSubs = h.sent.filter((f) => f.type === "subscribe_host_status");
      expect(hostStatusSubs.length).toBeGreaterThan(0);
      for (const sub of hostStatusSubs) {
        h.emit({ type: "host_status", subId: (sub as { subId: string }).subId, forge: true } as HostFrame);
      }

      const prGetFrame = h.sent.find((f) => f.type === "pull_request_get") as
        | { reqId: string; cwd: string; pullRequest: { host: string; repository: string; number: number } }
        | undefined;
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

    let observedSecond: V1PullRequestSummary | null = null;
    function Harness() {
      observedSecond = useSharedPullRequestSummary(GOAT2_ENVIRONMENT_ID, {
        projectId: ProjectId.make("forge"),
        host: "github.com",
        repository: "goat-si/goat",
        number: 7713,
      });
      return null;
    }

    await act(async () => {
      root.render(<Harness />);
    });
    expect(observedSecond).toMatchObject({
      number: 7713,
      title: "Second linked PR",
      checksState: "passing",
    });
  });

  it("preserves real mergedAt and closedAt from wire PullRequestSummary instead of faking updatedAt", async () => {
    const mergedWithRealTimes: WirePullRequestSummary = {
      ...PR_MERGED,
      number: 7719,
      url: "https://github.com/goat-si/goat/pull/7719",
      updatedAt: "2026-12-01T10:30:00Z",
      mergedAt: "2026-12-01T10:05:00Z",
      closedAt: "2026-12-01T10:05:00Z",
    };
    const mergedWithoutTimes: WirePullRequestSummary = {
      ...PR_MERGED,
      number: 7720,
      url: "https://github.com/goat-si/goat/pull/7720",
      updatedAt: "2026-12-01T11:00:00Z",
    };
    const h = makeHarness();
    appAtomRegistry.set(timelineHostAtom, h.client);
    h.open();

    const atomWithTimes = linkedPullRequestDetailAtom({
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: {
        projectId: ProjectId.make("forge"),
        host: "github.com",
        repository: "goat-si/goat",
        number: 7719,
        url: "https://github.com/goat-si/goat/pull/7719",
      },
    });
    const atomWithoutTimes = linkedPullRequestDetailAtom({
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: {
        projectId: ProjectId.make("forge"),
        host: "github.com",
        repository: "goat-si/goat",
        number: 7720,
        url: "https://github.com/goat-si/goat/pull/7720",
      },
    });
    const unmountA = appAtomRegistry.mount(atomWithTimes!);
    const unmountB = appAtomRegistry.mount(atomWithoutTimes!);
    try {
      for (const sub of h.sent.filter((f) => f.type === "subscribe_host_status")) {
        h.emit({ type: "host_status", subId: (sub as { subId: string }).subId, forge: true } as HostFrame);
      }
      for (const frame of h.sent.filter((f) => f.type === "pull_request_get") as Array<{
        reqId: string;
        pullRequest: { number: number };
      }>) {
        const summary = frame.pullRequest.number === 7719 ? mergedWithRealTimes : mergedWithoutTimes;
        h.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: { pullRequest: summary, pullRequestDetail: { summary, body: "" } },
        } as HostFrame);
      }
      await Promise.resolve();
      await Promise.resolve();

      const resWithTimes = appAtomRegistry.get(atomWithTimes!);
      expect(AsyncResult.isSuccess(resWithTimes)).toBe(true);
      if (AsyncResult.isSuccess(resWithTimes)) {
        expect(resWithTimes.value.mergedAt).toBe("2026-12-01T10:05:00Z");
        expect(resWithTimes.value.closedAt).toBe("2026-12-01T10:05:00Z");
      }

      const resWithoutTimes = appAtomRegistry.get(atomWithoutTimes!);
      expect(AsyncResult.isSuccess(resWithoutTimes)).toBe(true);
      if (AsyncResult.isSuccess(resWithoutTimes)) {
        expect(resWithoutTimes.value.mergedAt).toBeNull();
        expect(resWithoutTimes.value.closedAt).toBeNull();
      }
    } finally {
      unmountA();
      unmountB();
    }
  });
});
