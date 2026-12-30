import { afterEach, describe, expect, it, vi } from "vitest";
import { AsyncResult } from "effect/reactivity";
import type { CommandValue, GitStatusResult, HostFrame } from "@goat2/contracts-rs";
import { makeHarness } from "../forge/testing/forgePortTestHarness.ts";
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

function connectRefs() {
  const h = makeHarness();
  h.open();
  setGoat2RefsClient(h.client);

  function enableForge() {
    // A host answers each subscription, including the client's own connection subscription.
    for (const sub of h.sent.filter((frame) => frame.type === "subscribe_host_status")) {
      h.emit({ type: "host_status", subId: sub.subId, forge: true } as HostFrame);
    }
  }

  function reply(frame: { reqId: string } | undefined, value: CommandValue) {
    if (!frame) throw new Error("Missing VCS request");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value });
  }

  return { ...h, enableForge, reply };
}

function singleRef(name: string, { current, hasPrimaryRemote }: { current: boolean; hasPrimaryRemote: boolean }) {
  return {
    refs: [{ name, current, isDefault: true, isRemote: false, worktreePath: null }],
    isRepo: true,
    hasPrimaryRemote,
    nextCursor: null,
    totalCount: 1,
  };
}

afterEach(() => {
  setGoat2RefsClient(null);
  vi.useRealTimers();
});

describe("vcs seam branch operations", () => {
  it("wires createRef and createGoat2Branch to git_create_branch and bumps refs + workspace revisions", async () => {
    const h = connectRefs();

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
    h.reply(frame, {
      gitCreateBranch: { branch: "feat/new-branch", checkedOut: true, commitSha: "abcdef1234567890" },
    });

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
    h.reply(restoreFrame, {
      gitCreateBranch: { branch: "feat/restored", checkedOut: false, commitSha: "deadbeef1234" },
    });
    await expect(restorePromise).resolves.toEqual({
      branch: "feat/restored",
      checkedOut: false,
      commitSha: "deadbeef1234",
    });
  });

  it("wires switchRef and checkoutGoat2Branch to git_checkout_branch and bumps revisions", async () => {
    const h = connectRefs();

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
    h.reply(frame, {
      gitCheckoutBranch: { branch: "feat/remote", upstreamRef: "origin/feat/remote", commitSha: "112233445566" },
    });

    const result = await pending;
    expect(AsyncResult.isSuccess(result)).toBe(true);
    if (AsyncResult.isSuccess(result)) {
      expect(result.value).toEqual({ refName: "feat/remote" });
    }
    expect(goat2RefsRevision()).toBeGreaterThan(refsBefore);
    expect(getWorkspaceMutationRevision(cwd)).toBeGreaterThan(mutBefore);

    const helperPromise = checkoutGoat2Branch({ cwd, branch: "main" });
    const helperFrame = h.sent.filter((f) => f.type === "git_checkout_branch").at(-1);
    h.reply(helperFrame, { gitCheckoutBranch: { branch: "main", commitSha: "998877665544" } });
    await expect(helperPromise).resolves.toMatchObject({ branch: "main" });
  });

  it("wires deleteRef and deleteGoat2Branch to git_delete_branch and surfaces unmerged errors", async () => {
    const h = connectRefs();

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
    h.reply(safeFrame, {
      gitDeleteBranch: { branch: "feat/merged", forced: false, deletedSha: "cafebabe00112233" },
    });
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
    const h = connectRefs();

    const refsBefore = goat2RefsRevision();
    const pending = vcsEnvironment.refreshLocalStatusForPicker.run(appAtomRegistry, {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd: "/repo", localOnly: true },
    });
    const statusFrame = h.sent.find((f) => f.type === "git_status");
    expect(statusFrame).toMatchObject({ type: "git_status", cwd: "/repo", includePr: false });
    h.reply(statusFrame, { gitStatus: SAMPLE_STATUS });

    const refreshed = await pending;
    expect(goat2RefsRevision()).toBeGreaterThan(refsBefore);
    expect(AsyncResult.isSuccess(refreshed)).toBe(true);
    if (AsyncResult.isSuccess(refreshed)) {
      expect(refreshed.value.refName).toBe("feat/demo");
      expect(refreshed.value.isRepo).toBe(true);
    }
  });

  it("enforces branch delete eligibility and parses unmerged branch error prompts", () => {
    type Flags = { current?: boolean; isDefault?: boolean; isRemote?: boolean };
    const eligible = (name: string, currentBranch: string, flags: Flags = {}) =>
      isBranchEligibleForDelete({ name, current: false, isDefault: false, isRemote: false, ...flags }, currentBranch);

    expect(eligible("feat/old", "feat/current")).toBe(true);
    expect(eligible("feat/current", "feat/current")).toBe(false);
    expect(eligible("feat/active", "feat/other", { current: true })).toBe(false);
    expect(eligible("develop", "feat/other", { isDefault: true })).toBe(false);
    expect(eligible("main", "feat/other")).toBe(false);
    expect(eligible("master", "feat/other")).toBe(false);
    expect(eligible("origin/feat/old", "feat/other", { isRemote: true })).toBe(false);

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
    const h = connectRefs();

    const atom = vcsEnvironment.branch({ environmentId: GOAT2_ENVIRONMENT_ID, input: { cwd: "/slow-branch-repo" } });
    expect(atom).not.toBeNull();
    if (!atom) return;
    const unsub = appAtomRegistry.subscribe(atom, () => {});
    h.enableForge();
    const req = h.sent.find((frame) => frame.type === "git_status");
    expect(req?.type).toBe("git_status");

    // Past both 15s and 120s while connected: stays pending with a single host request, no failure exposed.
    await vi.advanceTimersByTimeAsync(121_000);
    expect(AsyncResult.isFailure(appAtomRegistry.get(atom))).toBe(false);
    expect(h.sent.filter((frame) => frame.type === "git_status")).toHaveLength(1);

    // Late reply for req arrives: branch atom populates cleanly without needing manual retry.
    h.reply(req, { gitStatus: { ...SAMPLE_STATUS, refName: "goat2" } });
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
    const h = connectRefs();

    const atom = vcsEnvironment.status({ environmentId: GOAT2_ENVIRONMENT_ID, input: { cwd: "/local-first-status" } });
    expect(atom).not.toBeNull();
    if (!atom) return;
    const unsub = appAtomRegistry.subscribe(atom, () => {});
    h.enableForge();

    // 1. Local status (includePr: false) is sent first and resolves immediately.
    const localReq = h.sent.find((frame) => frame.type === "git_status");
    expect(localReq).toMatchObject({ type: "git_status", cwd: "/local-first-status", includePr: false });
    h.reply(localReq, { gitStatus: { ...SAMPLE_STATUS, refName: "feat/local-first", pr: null } });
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
    const h = connectRefs();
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
    h.reply(remoteFrame, { listRefs: singleRef("remote-main", { current: false, hasPrimaryRemote: true }) });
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
    h.reply(localFrame, { listRefs: singleRef("local-main", { current: true, hasPrimaryRemote: false }) });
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
