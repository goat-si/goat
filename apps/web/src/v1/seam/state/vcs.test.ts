import { AsyncResult } from "effect/reactivity";
import { afterEach, describe, expect, it } from "vitest";
import type { ClientFrame, GitStatusResult, HostFrame, PullRequestSummary } from "@goat2/contracts-rs";
import { HostClient } from "../../../host/client.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../host/transport.ts";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { notifyWorkspaceMutation } from "../goat2/forge/forgePort";
import { timelineHostAtom } from "../goat2/timeline/hostItems";
import {
  bumpGoat2Refs,
  GOAT2_REFS_UNAVAILABLE,
  goat2RefsRevision,
  setGoat2RefsClient,
  subscribeGoat2Refs,
  vcsEnvironment,
} from "./vcs";

function fakeClient() {
  let connection = "closed";
  const listeners = new Set<() => void>();
  const client = {
    getSnapshot: () => ({ connection }),
    subscribe: (cb: () => void) => { listeners.add(cb); return () => { listeners.delete(cb); }; },
  } as unknown as HostClient;
  return { client, set: (c: string) => { connection = c; for (const l of listeners) l(); }, listeners };
}

function makeHostHarness() {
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

const SAMPLE_PR: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 7712,
  url: "https://github.com/goat-si/goat/pull/7712",
  state: "open",
  title: "Wire VCS status seam",
  headBranch: "feat/vcs-status",
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-01T10:00:00Z",
  syncedAt: "2026-12-01T10:00:00Z",
};

const SAMPLE_GIT_STATUS: GitStatusResult = {
  isRepo: true,
  hasPrimaryRemote: true,
  isDefaultRef: false,
  refName: "feat/vcs-status",
  hasUpstream: true,
  aheadCount: 2,
  behindCount: 0,
  aheadOfDefaultCount: 2,
  hasWorkingTreeChanges: true,
  workingTree: {
    rootPath: "/Users/dev/repo",
    files: [{ path: "apps/web/src/v1/seam/state/vcs.ts", insertions: 10, deletions: 2 }],
    insertions: 10,
    deletions: 2,
  },
  pr: SAMPLE_PR,
};

afterEach(() => {
  setGoat2RefsClient(null);
  appAtomRegistry.set(timelineHostAtom, null);
});

describe("refs revision (BranchToolbar seam)", () => {
  it("rises when the host connects again, once per reconnect, and on a picker refresh", async () => {
    const { client, set, listeners } = fakeClient();
    setGoat2RefsClient(client);
    setGoat2RefsClient(client); // installed on every render: one watcher
    expect(listeners.size).toBe(1);
    let heard = 0;
    const stop = subscribeGoat2Refs(() => { heard++; });
    const r0 = goat2RefsRevision();
    set("connecting");
    expect(goat2RefsRevision()).toBe(r0);
    set("open");
    set("open");
    expect(goat2RefsRevision()).toBe(r0 + 1);
    set("closed");
    set("open");
    expect(goat2RefsRevision()).toBe(r0 + 2);
    await vcsEnvironment.refreshLocalStatusForPicker.run(undefined as never, { environmentId: "e" as never, input: {} });
    expect(goat2RefsRevision()).toBe(r0 + 3);
    bumpGoat2Refs();
    expect(heard).toBe(4);
    stop();
    setGoat2RefsClient(null);
    expect(listeners.size).toBe(0);
  });
});

describe("vcsEnvironment.status & vcsEnvironment.branch (live git_status)", () => {
  it("returns null for empty cwd and keeps createRef / switchRef honestly refused", async () => {
    expect(vcsEnvironment.status({ environmentId: GOAT2_ENVIRONMENT_ID, input: { cwd: "   " } })).toBeNull();
    expect(vcsEnvironment.branch({ environmentId: GOAT2_ENVIRONMENT_ID, input: { cwd: "" } })).toBeNull();

    const createResult = await vcsEnvironment.createRef.run(undefined as never, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd: "/repo", refName: "feat/x" },
    });
    expect(AsyncResult.isFailure(createResult)).toBe(true);
    const switchResult = await vcsEnvironment.switchRef.run(undefined as never, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd: "/repo", refName: "main" },
    });
    expect(AsyncResult.isFailure(switchResult)).toBe(true);
    expect(GOAT2_REFS_UNAVAILABLE).toContain("not available");
  });

  it("gates git_status on host_status.forge, maps VcsStatusResult & VcsBranchStatus, and refreshes on workspace mutations", async () => {
    const h = makeHostHarness();
    setGoat2RefsClient(h.client);
    h.open();

    const statusAtom = vcsEnvironment.status({
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd: "/Users/dev/repo" },
    });
    const branchAtom = vcsEnvironment.branch({
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd: "/Users/dev/repo" },
    });
    expect(statusAtom).not.toBeNull();
    expect(branchAtom).not.toBeNull();

    const unmountStatus = appAtomRegistry.mount(statusAtom!);
    const unmountBranch = appAtomRegistry.mount(branchAtom!);

    try {
      // Never sends git_status before host_status.forge === true
      expect(h.sent.filter((f) => f.type === "git_status")).toHaveLength(0);
      expect(AsyncResult.isInitial(appAtomRegistry.get(statusAtom!))).toBe(true);

      const capSub = h.sent.find((f) => f.type === "subscribe_host_status") as { subId: string };
      expect(capSub).toBeDefined();
      h.emit({ type: "host_status", subId: capSub.subId, forge: true } as HostFrame);

      const statusFrames = h.sent.filter((f) => f.type === "git_status") as Array<{
        reqId: string;
        cwd: string;
        includePr?: boolean;
      }>;
      expect(statusFrames).toHaveLength(2);
      const fullFrame = statusFrames.find((f) => f.includePr === true);
      const branchFrame = statusFrames.find((f) => f.includePr === false);
      expect(fullFrame?.cwd).toBe("/Users/dev/repo");
      expect(branchFrame?.cwd).toBe("/Users/dev/repo");

      h.emit({
        type: "command_result",
        reqId: fullFrame!.reqId,
        ok: true,
        value: { gitStatus: SAMPLE_GIT_STATUS },
      } as HostFrame);
      h.emit({
        type: "command_result",
        reqId: branchFrame!.reqId,
        ok: true,
        value: { gitStatus: { ...SAMPLE_GIT_STATUS, pr: null } },
      } as HostFrame);
      await Promise.resolve();
      await Promise.resolve();

      const statusVal = appAtomRegistry.get(statusAtom!);
      expect(AsyncResult.isSuccess(statusVal)).toBe(true);
      if (AsyncResult.isSuccess(statusVal)) {
        expect(statusVal.value.isRepo).toBe(true);
        expect(statusVal.value.refName).toBe("feat/vcs-status");
        expect(statusVal.value.hasWorkingTreeChanges).toBe(true);
        expect(statusVal.value.workingTree.rootPath).toBe("/Users/dev/repo");
        expect(statusVal.value.pr).toMatchObject({
          number: 7712,
          title: "Wire VCS status seam",
          headRef: "feat/vcs-status",
          baseRef: "goat2",
          state: "open",
        });
        expect(statusVal.value.sourceControlProvider).toMatchObject({
          kind: "github",
          name: "GitHub",
          baseUrl: "https://github.com",
        });
      }

      const branchVal = appAtomRegistry.get(branchAtom!);
      expect(AsyncResult.isSuccess(branchVal)).toBe(true);
      if (AsyncResult.isSuccess(branchVal)) {
        expect(branchVal.value).toEqual({
          refName: "feat/vcs-status",
          isRepo: true,
        });
      }

      // Workspace mutation triggers fresh git_status reads
      notifyWorkspaceMutation("/Users/dev/repo");
      const afterMutation = h.sent.filter((f) => f.type === "git_status");
      expect(afterMutation.length).toBe(4);
    } finally {
      unmountStatus();
      unmountBranch();
    }
  });

  it("respects includeRemote: false and degrades cleanly on git_status failure", async () => {
    const h = makeHostHarness();
    appAtomRegistry.set(timelineHostAtom, h.client);
    h.open();

    const localOnlyAtom = vcsEnvironment.status({
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd: "/Users/dev/local-only", includeRemote: false },
    });
    const unmount = appAtomRegistry.mount(localOnlyAtom!);
    try {
      const capSub = h.sent.find((f) => f.type === "subscribe_host_status") as { subId: string };
      h.emit({ type: "host_status", subId: capSub.subId, forge: true } as HostFrame);

      const req = h.sent.find((f) => f.type === "git_status") as { reqId: string; includePr?: boolean };
      expect(req.includePr).toBe(false);

      h.emit({
        type: "command_result",
        reqId: req.reqId,
        ok: false,
        error: { code: "not_a_repo", message: "Not a git repository." },
      } as HostFrame);
      await Promise.resolve();
      await Promise.resolve();

      const res = appAtomRegistry.get(localOnlyAtom!);
      expect(AsyncResult.isFailure(res)).toBe(true);
    } finally {
      unmount();
    }
  });
});
