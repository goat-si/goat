import { afterEach, describe, expect, it, vi } from "vitest";
import { AsyncResult } from "effect/reactivity";
import type { ClientFrame, GitStatusResult, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { EnvironmentId } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { __resetNewThreadDraftForTests, targetNewThreadMachine } from "../newThreadDraft";
import { getWorkspaceMutationRevision } from "../forge/forgePort";
import {
  checkoutGoat2Branch,
  createGoat2Branch,
  deleteGoat2Branch,
  formatUnmergedDeletePrompt,
  goat2RefsRevision,
  isBranchEligibleForDelete,
  parseUnmergedBranchError,
  setGoat2RefsClient,
  vcsEnvironment,
} from "./vcs";

const SAMPLE_STATUS: GitStatusResult = {
  isRepo: true,
  hasPrimaryRemote: true,
  isDefaultRef: false,
  refName: "feat/demo",
  hasUpstream: true,
  aheadCount: 1,
  behindCount: 0,
  aheadOfDefaultCount: 1,
  hasWorkingTreeChanges: false,
  workingTree: { rootPath: "/repo", files: [], insertions: 0, deletions: 0 },
  pr: null,
};

function makeHarness() {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport = {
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
  } as Transport;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  return {
    client,
    sent,
    open: () => stateCb?.("open"),
    emit: (frame: HostFrame) => frameCb?.(frame),
  };
}

afterEach(() => {
  setGoat2RefsClient(null);
  vi.useRealTimers();
});

describe("vcs seam branch operations", () => {
  it("wires createRef and createGoat2Branch to git_create_branch and bumps refs + workspace revisions", async () => {
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);

    const cwd = "/repo-create-branch";
    const refsBefore = goat2RefsRevision();
    const mutBefore = getWorkspaceMutationRevision(cwd);

    const pending = vcsEnvironment.createRef.run(appAtomRegistry, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd, refName: "feat/new-branch", switchRef: true, ...{ cwdOnlyIntent: "local_draft" as const } },
    });
    const frame = h.sent.find((f) => f.type === "git_create_branch");
    expect(frame).toMatchObject({
      type: "git_create_branch",
      cwd,
      branch: "feat/new-branch",
      checkout: true,
      cwdOnlyIntent: "local_draft",
    });
    if (frame?.type === "git_create_branch") {
      h.emit({
        type: "command_result",
        reqId: frame.reqId,
        ok: true,
        value: {
          gitCreateBranch: {
            branch: "feat/new-branch",
            checkedOut: true,
            commitSha: "abcdef1234567890",
          },
        },
      });
    }

    const result = await pending;
    expect(AsyncResult.isSuccess(result)).toBe(true);
    if (AsyncResult.isSuccess(result)) {
      expect(result.value).toEqual({ refName: "feat/new-branch" });
    }
    expect(goat2RefsRevision()).toBeGreaterThan(refsBefore);
    expect(getWorkspaceMutationRevision(cwd)).toBeGreaterThan(mutBefore);

    // Direct helper supports startPoint + checkout: false (used by Undo restore).
    const restorePromise = createGoat2Branch({
      cwd,
      branch: "feat/restored",
      startPoint: "deadbeef1234",
      checkout: false,
    });
    const restoreFrame = h.sent.filter((f) => f.type === "git_create_branch").at(-1);
    expect(restoreFrame).toMatchObject({
      type: "git_create_branch",
      cwd,
      branch: "feat/restored",
      startPoint: "deadbeef1234",
      checkout: false,
    });
    if (restoreFrame?.type === "git_create_branch") {
      h.emit({
        type: "command_result",
        reqId: restoreFrame.reqId,
        ok: true,
        value: {
          gitCreateBranch: {
            branch: "feat/restored",
            checkedOut: false,
            commitSha: "deadbeef1234",
          },
        },
      });
    }
    await expect(restorePromise).resolves.toEqual({
      branch: "feat/restored",
      checkedOut: false,
      commitSha: "deadbeef1234",
    });
  });

  it("wires switchRef and checkoutGoat2Branch to git_checkout_branch and bumps revisions", async () => {
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);

    const cwd = "/repo-checkout-branch";
    const refsBefore = goat2RefsRevision();
    const mutBefore = getWorkspaceMutationRevision(cwd);

    const pending = vcsEnvironment.switchRef.run(appAtomRegistry, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd, refName: "origin/feat/remote", ...{ cwdOnlyIntent: "local_draft" as const } },
    });
    const frame = h.sent.find((f) => f.type === "git_checkout_branch");
    expect(frame).toMatchObject({
      type: "git_checkout_branch",
      cwd,
      branch: "origin/feat/remote",
      cwdOnlyIntent: "local_draft",
    });
    if (frame?.type === "git_checkout_branch") {
      h.emit({
        type: "command_result",
        reqId: frame.reqId,
        ok: true,
        value: {
          gitCheckoutBranch: {
            branch: "feat/remote",
            upstreamRef: "origin/feat/remote",
            commitSha: "112233445566",
          },
        },
      });
    }

    const result = await pending;
    expect(AsyncResult.isSuccess(result)).toBe(true);
    if (AsyncResult.isSuccess(result)) {
      expect(result.value).toEqual({ refName: "feat/remote" });
    }
    expect(goat2RefsRevision()).toBeGreaterThan(refsBefore);
    expect(getWorkspaceMutationRevision(cwd)).toBeGreaterThan(mutBefore);

    const helperPromise = checkoutGoat2Branch({ cwd, branch: "main" });
    const helperFrame = h.sent.filter((f) => f.type === "git_checkout_branch").at(-1);
    if (helperFrame?.type === "git_checkout_branch") {
      h.emit({
        type: "command_result",
        reqId: helperFrame.reqId,
        ok: true,
        value: {
          gitCheckoutBranch: {
            branch: "main",
            commitSha: "998877665544",
          },
        },
      });
    }
    await expect(helperPromise).resolves.toMatchObject({ branch: "main" });
  });

  it("wires deleteRef and deleteGoat2Branch to git_delete_branch and surfaces unmerged errors", async () => {
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);

    const cwd = "/repo-delete-branch";
    const refsBefore = goat2RefsRevision();
    const mutBefore = getWorkspaceMutationRevision(cwd);

    const safePending = deleteGoat2Branch({ cwd, branch: "feat/merged", force: false });
    const safeFrame = h.sent.find((f) => f.type === "git_delete_branch");
    expect(safeFrame).toMatchObject({
      type: "git_delete_branch",
      cwd,
      branch: "feat/merged",
      force: false,
    });
    if (safeFrame?.type === "git_delete_branch") {
      h.emit({
        type: "command_result",
        reqId: safeFrame.reqId,
        ok: true,
        value: {
          gitDeleteBranch: {
            branch: "feat/merged",
            forced: false,
            deletedSha: "cafebabe00112233",
          },
        },
      });
    }
    await expect(safePending).resolves.toEqual({
      branch: "feat/merged",
      forced: false,
      deletedSha: "cafebabe00112233",
    });
    expect(goat2RefsRevision()).toBeGreaterThan(refsBefore);
    expect(getWorkspaceMutationRevision(cwd)).toBeGreaterThan(mutBefore);

    // Unmerged refusal from host propagates through deleteRef cleanly.
    const unmergedPending = vcsEnvironment.deleteRef.run(appAtomRegistry, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd, branch: "feat/wip", force: false },
    });
    const unmergedFrame = h.sent.filter((f) => f.type === "git_delete_branch").at(-1);
    if (unmergedFrame?.type === "git_delete_branch") {
      h.emit({
        type: "command_result",
        reqId: unmergedFrame.reqId,
        ok: false,
        error: {
          code: "precondition" as import("../host/wire.ts").CommandError["code"],
          message: "Branch 'feat/wip' is not fully merged. Pass force: true to delete it anyway.",
          retryable: false,
        } as import("../host/wire.ts").CommandError,
      });
    }
    const unmergedRes = await unmergedPending;
    expect(AsyncResult.isFailure(unmergedRes)).toBe(true);
  });

  it("wires refreshLocalStatusForPicker to bump refs and query git_status when connected", async () => {
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);

    const refsBefore = goat2RefsRevision();
    const pending = vcsEnvironment.refreshLocalStatusForPicker.run(appAtomRegistry, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd: "/repo", localOnly: true },
    });
    const statusFrame = h.sent.find((f) => f.type === "git_status");
    expect(statusFrame).toMatchObject({ type: "git_status", cwd: "/repo", includePr: false });
    if (statusFrame?.type === "git_status") {
      h.emit({
        type: "command_result",
        reqId: statusFrame.reqId,
        ok: true,
        value: { gitStatus: SAMPLE_STATUS },
      });
    }

    const refreshed = await pending;
    expect(goat2RefsRevision()).toBeGreaterThan(refsBefore);
    expect(AsyncResult.isSuccess(refreshed)).toBe(true);
    if (AsyncResult.isSuccess(refreshed)) {
      expect(refreshed.value.refName).toBe("feat/demo");
      expect(refreshed.value.isRepo).toBe(true);
    }
  });

  it("enforces branch delete eligibility and parses unmerged branch error prompts", () => {
    expect(isBranchEligibleForDelete({ name: "feat/old", current: false, isDefault: false, isRemote: false }, "feat/current")).toBe(true);
    expect(isBranchEligibleForDelete({ name: "feat/current", current: false, isDefault: false, isRemote: false }, "feat/current")).toBe(false);
    expect(isBranchEligibleForDelete({ name: "feat/active", current: true, isDefault: false, isRemote: false }, "feat/other")).toBe(false);
    expect(isBranchEligibleForDelete({ name: "develop", current: false, isDefault: true, isRemote: false }, "feat/other")).toBe(false);
    expect(isBranchEligibleForDelete({ name: "main", current: false, isDefault: false, isRemote: false }, "feat/other")).toBe(false);
    expect(isBranchEligibleForDelete({ name: "master", current: false, isDefault: false, isRemote: false }, "feat/other")).toBe(false);
    expect(isBranchEligibleForDelete({ name: "origin/feat/old", current: false, isDefault: false, isRemote: true }, "feat/other")).toBe(false);

    const hostUnmerged = parseUnmergedBranchError(
      new Error("Branch 'feat/wip' is not fully merged. Pass force: true to delete it anyway."),
    );
    expect(hostUnmerged).toEqual({ isUnmerged: true, unmergedCount: null });
    expect(formatUnmergedDeletePrompt(hostUnmerged.unmergedCount)).toBe("Unmerged commits");

    const countedUnmerged = parseUnmergedBranchError(new Error("Branch has 3 unmerged commits."));
    expect(countedUnmerged).toEqual({ isUnmerged: true, unmergedCount: 3 });
    expect(formatUnmergedDeletePrompt(countedUnmerged.unmergedCount)).toBe("3 unmerged commits");

    expect(formatUnmergedDeletePrompt(1)).toBe("1 unmerged commit");
    expect(parseUnmergedBranchError(new Error("Branch does not exist."))).toEqual({
      isUnmerged: false,
      unmergedCount: null,
    });
  });

  it("populates vcsEnvironment.branch when a slow git_status reply arrives after the normal command deadline", async () => {
    vi.useFakeTimers();
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);

    const atom = vcsEnvironment.branch({ environmentId: GOAT2_ENVIRONMENT_ID, input: { cwd: "/slow-branch-repo" } });
    expect(atom).not.toBeNull();
    if (!atom) return;
    const unsub = appAtomRegistry.subscribe(atom, () => {});
    // The client keeps one host_status subscription per connection besides the feature's own; a host answers each.
    for (const sub of h.sent.filter((frame) => frame.type === "subscribe_host_status")) {
      if (sub.type === "subscribe_host_status") h.emit({ type: "host_status", subId: sub.subId, forge: true } as HostFrame);
    }
    const req = h.sent.find((frame) => frame.type === "git_status");
    expect(req?.type).toBe("git_status");

    // Past both 15s and 120s while connected: stays pending with a single host request, no failure exposed.
    await vi.advanceTimersByTimeAsync(121_000);
    expect(AsyncResult.isFailure(appAtomRegistry.get(atom))).toBe(false);
    expect(h.sent.filter((frame) => frame.type === "git_status")).toHaveLength(1);

    // Late reply for req arrives: branch atom populates cleanly without needing manual retry.
    if (req?.type === "git_status") {
      h.emit({
        type: "command_result",
        reqId: req.reqId,
        ok: true,
        value: { gitStatus: { ...SAMPLE_STATUS, refName: "goat2" } },
      } as HostFrame);
    }
    await Promise.resolve();
    await Promise.resolve();
    const result = appAtomRegistry.get(atom);
    expect(AsyncResult.isSuccess(result)).toBe(true);
    if (AsyncResult.isSuccess(result)) {
      expect(result.value).toEqual({ refName: "goat2", isRepo: true });
    }
    unsub();
    h.client.close();
  });

  it("emits local status immediately for vcsEnvironment.status while includePr lookup is delayed or fails", async () => {
    vi.useFakeTimers();
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);

    const atom = vcsEnvironment.status({ environmentId: GOAT2_ENVIRONMENT_ID, input: { cwd: "/local-first-status" } });
    expect(atom).not.toBeNull();
    if (!atom) return;
    const unsub = appAtomRegistry.subscribe(atom, () => {});
    for (const sub of h.sent.filter((frame) => frame.type === "subscribe_host_status")) {
      if (sub.type === "subscribe_host_status") {
        h.emit({ type: "host_status", subId: sub.subId, forge: true } as HostFrame);
      }
    }

    // 1. Local status (includePr: false) is sent first and resolves immediately.
    const localReq = h.sent.find((frame) => frame.type === "git_status");
    expect(localReq).toMatchObject({ type: "git_status", cwd: "/local-first-status", includePr: false });
    if (localReq?.type === "git_status") {
      h.emit({
        type: "command_result",
        reqId: localReq.reqId,
        ok: true,
        value: { gitStatus: { ...SAMPLE_STATUS, refName: "feat/local-first", pr: null } },
      } as HostFrame);
    }
    await Promise.resolve();
    await Promise.resolve();

    const afterLocal = appAtomRegistry.get(atom);
    expect(AsyncResult.isSuccess(afterLocal)).toBe(true);
    if (AsyncResult.isSuccess(afterLocal)) {
      expect(afterLocal.value.refName).toBe("feat/local-first");
      expect(afterLocal.value.pr).toBeNull();
    }

    // 2. Separate PR lookup (includePr: true) runs in background; 20s delay leaves local result intact.
    const prReq = h.sent.find((frame) => frame.type === "git_status" && frame.includePr === true);
    expect(prReq).toMatchObject({ type: "git_status", cwd: "/local-first-status", includePr: true });
    await vi.advanceTimersByTimeAsync(20_000);
    expect(AsyncResult.isSuccess(appAtomRegistry.get(atom))).toBe(true);

    // 3. When PR lookup fails with non-retryable error, local result stays intact (never fails).
    if (prReq?.type === "git_status") {
      h.emit({
        type: "command_result",
        reqId: prReq.reqId,
        ok: false,
        error: { code: "unavailable", reason: "gh_unavailable", message: "gh not installed", retryable: false },
      } as HostFrame);
    }
    await Promise.resolve();
    await Promise.resolve();
    const afterPrFail = appAtomRegistry.get(atom);
    expect(AsyncResult.isSuccess(afterPrFail)).toBe(true);
    if (AsyncResult.isSuccess(afterPrFail)) {
      expect(afterPrFail.value.refName).toBe("feat/local-first");
      expect(afterPrFail.value.pr).toBeNull();
    }

    unsub();
    h.client.close();
  });

  it("isolates remote environmentId reads from local git_status and forwards machine on list_refs", async () => {
    __resetNewThreadDraftForTests();
    const h = makeHarness();
    h.open();
    setGoat2RefsClient(h.client);
    const remoteEnv = EnvironmentId.make("studio-node");
    targetNewThreadMachine({ nodeId: "studio-node", name: "Mac Studio" });

    // Remote environment never issues local git_status reads.
    expect(vcsEnvironment.status({ environmentId: remoteEnv, input: { cwd: "/shared/repo" } })).toBeNull();
    expect(vcsEnvironment.branch({ environmentId: remoteEnv, input: { cwd: "/shared/repo" } })).toBeNull();

    // refreshLocalStatusForPicker bumps refs revision without calling local git_status.
    const revBefore = goat2RefsRevision();
    const refreshResult = await vcsEnvironment.refreshLocalStatusForPicker.run(appAtomRegistry, {
      environmentId: remoteEnv,
      input: { cwd: "/shared/repo", localOnly: true },
    });
    expect(goat2RefsRevision()).toBe(revBefore + 1);
    expect(AsyncResult.isFailure(refreshResult)).toBe(true);
    expect(h.sent.filter((frame) => frame.type === "git_status")).toHaveLength(0);

    // readRefs sends machine for remote environment and omits machine for local environment (even while a remote draft is active).
    const remotePending = vcsEnvironment.readRefs.run(appAtomRegistry, {
      environmentId: remoteEnv,
      input: { cwd: "/shared/repo" },
    });
    const remoteFrame = h.sent.find((frame) => frame.type === "list_refs");
    expect(remoteFrame).toMatchObject({
      type: "list_refs",
      cwd: "/shared/repo",
      machine: { nodeId: "studio-node", name: "Mac Studio" },
    });
    if (remoteFrame?.type === "list_refs") {
      h.emit({
        type: "command_result",
        reqId: remoteFrame.reqId,
        ok: true,
        value: {
          listRefs: {
            refs: [{ name: "remote-main", current: false, isDefault: true, isRemote: false, worktreePath: null }],
            isRepo: true,
            hasPrimaryRemote: true,
            nextCursor: null,
            totalCount: 1,
          },
        },
      } as HostFrame);
    }
    const remoteAnswer = await remotePending;
    expect(AsyncResult.isSuccess(remoteAnswer)).toBe(true);
    if (AsyncResult.isSuccess(remoteAnswer)) {
      expect(remoteAnswer.value.refs.map((r) => r.name)).toEqual(["remote-main"]);
    }

    const localPending = vcsEnvironment.readRefs.run(appAtomRegistry, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd: "/shared/repo" },
    });
    const localFrame = h.sent.filter((frame) => frame.type === "list_refs").at(-1);
    expect(localFrame).toMatchObject({ type: "list_refs", cwd: "/shared/repo" });
    expect((localFrame as { machine?: unknown }).machine).toBeUndefined();
    if (localFrame?.type === "list_refs") {
      h.emit({
        type: "command_result",
        reqId: localFrame.reqId,
        ok: true,
        value: {
          listRefs: {
            refs: [{ name: "local-main", current: true, isDefault: true, isRemote: false, worktreePath: null }],
            isRepo: true,
            hasPrimaryRemote: false,
            nextCursor: null,
            totalCount: 1,
          },
        },
      } as HostFrame);
    }
    const localAnswer = await localPending;
    expect(AsyncResult.isSuccess(localAnswer)).toBe(true);
    if (AsyncResult.isSuccess(localAnswer)) {
      expect(localAnswer.value.refs.map((r) => r.name)).toEqual(["local-main"]);
    }

    // Remote list_refs failure propagates cleanly.
    const failedPending = vcsEnvironment.readRefs.run(appAtomRegistry, {
      environmentId: remoteEnv,
      input: { cwd: "/shared/offline" },
    });
    const failedFrame = h.sent.filter((frame) => frame.type === "list_refs").at(-1);
    if (failedFrame?.type === "list_refs") {
      h.emit({
        type: "command_result",
        reqId: failedFrame.reqId,
        ok: false,
        error: { code: "unavailable", reason: "not_available", message: "Studio offline", retryable: true },
      } as HostFrame);
    }
    expect(AsyncResult.isFailure(await failedPending)).toBe(true);

    // listRefs atoms for the same cwd on local vs remote are distinct and forward machine only for remote.
    const localAtom = vcsEnvironment.listRefs({ environmentId: GOAT2_ENVIRONMENT_ID, input: { cwd: "/shared/atom-repo", limit: 10 } });
    const remoteAtom = vcsEnvironment.listRefs({ environmentId: remoteEnv, input: { cwd: "/shared/atom-repo", limit: 10 } });
    expect(localAtom).not.toBe(remoteAtom);
    const unsubLocal = appAtomRegistry.subscribe(localAtom, () => {});
    const unsubRemote = appAtomRegistry.subscribe(remoteAtom, () => {});
    await Promise.resolve();
    const atomFrames = h.sent.filter((frame) => frame.type === "list_refs" && frame.cwd === "/shared/atom-repo");
    expect(atomFrames).toHaveLength(2);
    expect(atomFrames.some((f) => (f as { machine?: { nodeId: string } }).machine?.nodeId === "studio-node")).toBe(true);
    expect(atomFrames.some((f) => (f as { machine?: unknown }).machine === undefined)).toBe(true);
    unsubLocal();
    unsubRemote();

    // Branch write mutations refuse remote environments without issuing local git commands.
    expect(AsyncResult.isFailure(await vcsEnvironment.createRef.run(appAtomRegistry, { environmentId: remoteEnv, input: { cwd: "/shared/repo", refName: "x" } }))).toBe(true);
    expect(AsyncResult.isFailure(await vcsEnvironment.switchRef.run(appAtomRegistry, { environmentId: remoteEnv, input: { cwd: "/shared/repo", refName: "x" } }))).toBe(true);
    expect(AsyncResult.isFailure(await vcsEnvironment.deleteRef.run(appAtomRegistry, { environmentId: remoteEnv, input: { cwd: "/shared/repo", branch: "x" } }))).toBe(true);
    expect(h.sent.filter((f) => f.type === "git_create_branch" || f.type === "git_checkout_branch" || f.type === "git_delete_branch")).toHaveLength(0);

    __resetNewThreadDraftForTests();
    h.client.close();
  });
});
