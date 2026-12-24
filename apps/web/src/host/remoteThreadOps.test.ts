// The structural guard for remote threads (owner 2026-12-04): every thread-scoped client frame declares what happens
// for a thread on another machine (REMOTE_THREAD_OPS in @goat2/contracts-rs), and the web client refuses an unsupported
// one with its reason instead of sending it to this host. The typecheck already fails on a missing entry; this test
// ties the table to the wire schema the host is generated from.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { MACHINE_SCOPED_BUT_REFUSED, REMOTE_THREAD_OPS, remoteThreadOp } from "@goat2/contracts-rs";
import { threadKey } from "./threadIdentity.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "./wire.ts";

type Variant = { properties?: Record<string, { const?: string; enum?: string[] }> };
const schema = JSON.parse(readFileSync(new URL("../../../../packages/contracts-rs/schema/ClientFrame.schema.json", import.meta.url), "utf8")) as { oneOf?: Variant[]; anyOf?: Variant[] };
const variants = (schema.oneOf ?? schema.anyOf ?? []).map((v) => ({ type: v.properties?.type?.const ?? v.properties?.type?.enum?.[0] ?? "", props: Object.keys(v.properties ?? {}) }));

describe("REMOTE_THREAD_OPS", () => {
  it("declares every thread-scoped ClientFrame of the wire schema, and nothing else", () => {
    const threadScoped = variants.filter((v) => v.props.includes("threadId")).map((v) => v.type).sort();
    expect(threadScoped.length).toBeGreaterThan(50);
    expect(Object.keys(REMOTE_THREAD_OPS).sort()).toEqual(threadScoped);
  });

  it("routes to the owner exactly the frames that can carry the thread's machine, minus the ones the host still refuses", () => {
    const refused = new Set<string>(MACHINE_SCOPED_BUT_REFUSED);
    const machineScoped = variants.filter((v) => v.props.includes("threadId") && v.props.includes("machine") && !refused.has(v.type)).map((v) => v.type).sort();
    const owner = Object.entries(REMOTE_THREAD_OPS).filter(([, op]) => op.remote === "owner").map(([type]) => type).sort();
    expect(owner).toEqual(machineScoped);
  });

  it("knows nothing about frames that name no thread", () => {
    expect(remoteThreadOp("start_thread")).toBeNull();
    expect(remoteThreadOp("subscribe_fleet")).toBeNull();
  });

  it("refuses stall Stop for workers on another host until routing is available", () => {
    expect(remoteThreadOp("work_stall_stop")?.remote).toBe("unsupported");
    expect(remoteThreadOp("work_stall_wait")?.remote).toBe("local");
  });
});

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() {}
}

const card = (id: string, machine?: { nodeId: string; name: string }): ThreadCard => ({
  id, kind: "user", title: id, projectId: null, botId: null, parent: null, ...(machine ? { machine } : {}),
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" }, runtimeMode: "full-access", cwd: "/tmp" },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", latestRunCompletedAt: null, children: { running: 0, total: 0 },
  followUpMode: "steer", archivedAt: null, updatedAt: "2026-12-04T00:00:00Z", epoch: "e1", appliedSeq: 1, cardSeq: 1,
} as ThreadCard);

describe("HostClient remote thread guard", () => {
  function connected() {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const sub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_cards" }> => f.type === "subscribe_cards");
    if (!sub) throw new Error("expected subscribe_cards");
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 0 } });
    transport.emit({ type: "card_changed", subId: sub.subId, card: card("t-remote", { nodeId: "mbp-hub", name: "jun's MacBook Pro" }) });
    transport.emit({ type: "card_changed", subId: sub.subId, card: card("t-local") });
    return { transport, client };
  }

  it("refuses an action the host does not forward for a thread on another machine, with the reason, sending nothing", async () => {
    const { transport, client } = connected();
    const result = await client.command({ type: "rename_thread", threadId: "t-remote", title: "New name" });
    expect(result).toMatchObject({ ok: false, error: { code: "failed_precondition", reason: "remote_unsupported", message: "Renaming a thread on jun's MacBook Pro isn't available from here yet." } });
    expect(transport.sent.some((f) => f.type === "rename_thread")).toBe(false);
    client.close();
  });

  it("does not send stall Stop for a remote worker", async () => {
    const { transport, client } = connected();
    const result = await client.command({ type: "work_stall_stop", threadId: "t-remote", runId: "run-1", lastActivityAt: "2027-01-15T08:00:00.000Z" });
    expect(result).toMatchObject({ ok: false, error: { reason: "remote_unsupported" } });
    expect(transport.sent.some((f) => f.type === "work_stall_stop")).toBe(false);
    client.close();
  });

  it("sends a message with attachments for a thread on another machine (drafts of this host; the host carries the bytes to the owner)", () => {
    const { transport, client } = connected();
    expect(remoteThreadOp("send_input")?.remote).toBe("owner");
    const attachments = [{ type: "file" as const, id: "att_draft1", name: "Report.pdf", mimeType: "application/pdf", sizeBytes: 15 }];
    void client.command({ type: "send_input", threadId: "t-remote", machine: { nodeId: "mbp-hub", name: "jun's MacBook Pro" }, text: "see attached", mode: "followup", attachments });
    client.sendMessage({ threadId: "t-remote", machine: { nodeId: "mbp-hub", name: "jun's MacBook Pro" } }, "from the composer", "followup", attachments);
    const sends = transport.sent.filter((f): f is Extract<ClientFrame, { type: "send_input" }> => f.type === "send_input");
    expect(sends).toHaveLength(2);
    for (const send of sends) expect(send).toMatchObject({ threadId: "t-remote", machine: { nodeId: "mbp-hub" }, attachments });
    client.close();
  });

  it("never subscribes to preview frames of a thread on another machine (this host would stream its own desktop)", () => {
    const { transport, client } = connected();
    const stopRemote = client.subscribePreviewFrames({ threadId: "t-remote" }, () => {});
    expect(transport.sent.some((f) => f.type === "subscribe_preview_frames")).toBe(false);
    const stopLocal = client.subscribePreviewFrames({ threadId: "t-local" }, () => {});
    expect(transport.sent.filter((f) => f.type === "subscribe_preview_frames")).toHaveLength(1);
    stopRemote(); stopLocal(); client.close();
  });

  it("with a host that forwards thread commands, sends a remote rename with the thread's own id and machine", () => {
    const { transport, client } = connected();
    const statusSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
    if (!statusSub) throw new Error("expected subscribe_host_status");
    transport.emit({ type: "host_status", subId: statusSub.subId, remoteThreadCommands: true } as unknown as HostFrame);
    expect(client.remoteThreadCommands()).toBe(true);
    void client.command({ type: "rename_thread", threadId: "t-remote", title: "New name" });
    void client.command({ type: "rename_thread", threadId: "t-local", title: "Local name" });
    const renames = transport.sent.filter((f) => f.type === "rename_thread");
    expect(renames[0]).toMatchObject({ threadId: "t-remote", machine: { nodeId: "mbp-hub", name: "jun's MacBook Pro" }, title: "New name" });
    expect(renames[1]).not.toHaveProperty("machine");
    client.close();
  });

  it("still sends the same action for a local thread, and a forwarded one for the remote thread", () => {
    const { transport, client } = connected();
    void client.command({ type: "rename_thread", threadId: "t-local", title: "New name" });
    void client.command({ type: "stop_thread", threadId: "t-remote", machine: { nodeId: "mbp-hub", name: "jun's MacBook Pro" } });
    expect(transport.sent.filter((f) => f.type === "rename_thread" || f.type === "stop_thread").map((f) => f.type)).toEqual(["rename_thread", "stop_thread"]);
    client.close();
  });

  function hostStatus(transport: ScriptedTransport, extra: Record<string, unknown>) {
    const sub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
    if (!sub) throw new Error("expected subscribe_host_status");
    transport.emit({
      type: "host_status", subId: sub.subId,
      pressure: { level: "normal" }, disk: { totalBytes: 1, freeBytes: 1 }, admission: { running: 0, starting: 0 },
      ...extra,
    } as unknown as HostFrame);
  }

  it("routes merge and receipt to one owner and rejects a different scoped target before send", async () => {
    const { transport, client } = connected();
    const owner = { nodeId: "mbp-hub", name: "MacBook" };
    const source = threadKey("t-remote", owner);
    const target = threadKey("origin", owner);
    const merge = { type: "merge_back", threadId: source, targetThreadId: target, runId: "completed" } as const;
    const receipt = { type: "memory_turn_receipt", threadId: source, turnId: "completed" } as const;
    for (const body of [merge, receipt]) {
      expect((await client.command(body)).error?.message).toContain("Update GOAT 2");
    }
    expect(transport.sent.filter(f => f.type === "merge_back" || f.type === "memory_turn_receipt")).toHaveLength(0);
    hostStatus(transport, { remoteMergeAndReceipts: true });
    for (const bad of [
      { ...merge, targetThreadId: threadKey("origin", { nodeId: "other" }) },
      { ...merge, threadId: "t-local" },
    ]) {
      expect((await client.command(bad)).error?.reason).toBe("cross_machine_merge");
    }
    void client.command(merge);
    void client.command(receipt);
    expect(transport.sent.filter(f => f.type === "merge_back" || f.type === "memory_turn_receipt")).toMatchObject([
      { type: "merge_back", threadId: "t-remote", targetThreadId: "origin", runId: "completed", machine: { nodeId: "mbp-hub" } },
      { type: "memory_turn_receipt", threadId: "t-remote", turnId: "completed", machine: { nodeId: "mbp-hub" } },
    ]);
    client.close();
  });

  it("rewinds, switches and restores files on a remote thread's machine only through a host that forwards branching", async () => {
    const older = connected();
    hostStatus(older.transport, { conversationBranching: true, checkpointRestorePlan: true, remotePanels: true, remoteThreadCommands: true });
    expect(older.client.remoteConversationBranching()).toBe(false);
    expect(await older.client.rewindBranch({ threadId: "t-remote", targetRunId: "r-1", newText: "x" })).toMatchObject({ ok: false, error: { reason: "remote_unsupported" } });
    expect(await older.client.switchBranch({ threadId: "t-remote", targetRunId: "r-1" })).toMatchObject({ ok: false, error: { reason: "remote_unsupported" } });
    await expect(older.client.checkpointRestore({ threadId: "t-remote", checkpointId: "turn:0", dryRun: true })).rejects.toThrow("jun's MacBook Pro");
    await expect(older.client.checkpointRedo({ threadId: "t-remote", redoId: "a".repeat(40) })).rejects.toThrow("jun's MacBook Pro");
    const branching = (f: ClientFrame) => ["rewind_branch", "switch_branch", "checkpoint_restore", "checkpoint_redo"].includes(f.type);
    expect(older.transport.sent.filter(branching)).toEqual([]);
    older.client.close();

    const { transport, client } = connected();
    expect(client.remoteConversationBranching()).toBeNull();
    hostStatus(transport, { remotePanels: true, remoteConversationBranching: true });
    expect(client.remoteConversationBranching()).toBe(true);
    void client.rewindBranch({ threadId: "t-remote", targetRunId: "r-1", newText: "x", restoreCheckpointTurn: 0, expectedPlanHash: "a".repeat(64) });
    void client.switchBranch({ threadId: "t-remote", targetRunId: "r-1" });
    void client.checkpointRestore({ threadId: "t-remote", checkpointId: "turn:0", dryRun: true }).catch(() => {});
    void client.checkpointRedo({ threadId: "t-remote", redoId: "a".repeat(40) }).catch(() => {});
    await Promise.resolve();
    const sent = transport.sent.filter(branching);
    expect(sent.map((f) => f.type).sort()).toEqual(["checkpoint_redo", "checkpoint_restore", "rewind_branch", "switch_branch"]);
    for (const frame of sent) expect(frame).toMatchObject({ threadId: "t-remote", machine: { nodeId: "mbp-hub" } });
    void client.rewindBranch({ threadId: "t-local", targetRunId: "r-1" });
    expect(transport.sent.at(-1)).not.toHaveProperty("machine");
    client.close();
  });

  it("gates remote memory and artifact searches on their own host capabilities", async () => {
    const { transport, client } = connected();
    const memory = { type: "memory_search", threadId: "t-remote", query: "term" } as const;
    const artifacts = { type: "artifact_list", threadId: "t-remote" } as const;
    expect((await client.command(memory)).ok).toBe(false);
    expect((await client.command(artifacts)).ok).toBe(false);
    hostStatus(transport, { remoteMemory: true, remoteArtifacts: true });
    void client.command(memory);
    void client.command(artifacts);
    expect(transport.sent.filter(f => f.type === "memory_search" || f.type === "artifact_list")).toMatchObject([
      { type: "memory_search", machine: { nodeId: "mbp-hub" } },
      { type: "artifact_list", machine: { nodeId: "mbp-hub" } },
    ]);
    client.close();
  });

  it("gates remote worktree removal and sends only the owner thread and requested flags", async () => {
    const { transport, client } = connected();
    const refused = await client.command({ type: "remove_worktree", threadId: "t-remote", force: true });
    expect(refused).toMatchObject({ ok: false, error: { message: expect.stringContaining("Update GOAT 2") } });
    expect(transport.sent.filter(f => f.type === "remove_worktree")).toHaveLength(0);
    hostStatus(transport, { remoteRemoveWorktree: true });
    void client.command({ type: "remove_worktree", threadId: "t-remote", force: true, deleteBranch: true, deleteUnsavedBranch: false });
    expect(transport.sent.filter(f => f.type === "remove_worktree")).toMatchObject([{ threadId: "t-remote", machine: { nodeId: "mbp-hub" }, force: true, deleteBranch: true, deleteUnsavedBranch: false }]);
    client.close();
  });

  it("promotes a remote thread's file to an artifact on its machine only on a host that forwards artifacts", async () => {
    const { transport, client } = connected();
    const promote = { type: "artifact_promote", threadId: "t-remote", path: "notes.md" } as const;
    expect(await client.command(promote)).toMatchObject({ ok: false, error: { reason: "remote_unsupported" } });
    expect(transport.sent.filter(f => f.type === "artifact_promote")).toHaveLength(0);
    hostStatus(transport, { remoteArtifacts: true });
    void client.command(promote);
    expect(transport.sent.filter(f => f.type === "artifact_promote")).toMatchObject([{ threadId: "t-remote", path: "notes.md", machine: { nodeId: "mbp-hub" } }]);
    client.close();
  });

  it("sends Approve & Run for a remote thread to its machine only on a host that forwards it", async () => {
    const { transport, client } = connected();
    const digest = "ab".repeat(32);
    const approve = { type: "approve_worktree_script", threadId: "t-remote", expectedRunId: "prep-1", expectedDigest: digest } as const;
    // An older connected host would refuse the machine field (or approve a same-id local thread): nothing is sent.
    const refused = await client.command(approve);
    expect(refused).toMatchObject({ ok: false, error: { reason: "remote_unsupported", message: "Update GOAT 2 on the connected host to approve setup scripts and Git hooks on jun's MacBook Pro." } });
    hostStatus(transport, { remoteThreadCommands: true, remoteRemoveWorktree: true });
    expect(await client.command(approve)).toMatchObject({ ok: false, error: { reason: "remote_unsupported" } });
    expect(transport.sent.filter(f => f.type === "approve_worktree_script")).toHaveLength(0);
    hostStatus(transport, { remoteWorktreeScripts: true });
    void client.command(approve);
    void client.command({ ...approve, threadId: "t-local" });
    const sent = transport.sent.filter(f => f.type === "approve_worktree_script");
    expect(sent).toMatchObject([
      { threadId: "t-remote", machine: { nodeId: "mbp-hub" }, expectedRunId: "prep-1", expectedDigest: digest },
      { threadId: "t-local", expectedRunId: "prep-1", expectedDigest: digest },
    ]);
    expect(sent[1]).not.toHaveProperty("machine");
    expect(client.remoteWorktreeScripts()).toBe(true);
    client.close();
  });

  it("gates workspace actions on remoteThreadWorkspace and scopes them to the owner", async () => {
    const { transport, client } = connected();
    const frames = [
      { type: "get_thread_workspace_status", threadId: "t-remote" },
      { type: "restore_thread_workspace", threadId: "t-remote", mode: "restore" },
      { type: "change_thread_workspace", threadId: "t-remote", workspaceStrategy: { type: "root" } },
      { type: "handoff_worktree", threadId: "t-remote", branch: "feature" },
    ] as const;
    const refused = frames.map(frame => client.command(frame));
    expect(transport.sent.filter(f => frames.some(frame => frame.type === f.type))).toHaveLength(0);
    for (const pending of refused) {
      const result = await pending;
      expect(result).toMatchObject({ ok: false, error: { reason: "remote_unsupported", message: expect.stringContaining("Update GOAT 2 on the connected host") } });
    }
    expect(transport.sent.filter(f => frames.some(frame => frame.type === f.type))).toHaveLength(0);
    hostStatus(transport, { remoteThreadWorkspace: true });
    for (const frame of frames) void client.command(frame);
    expect(transport.sent.filter(f => frames.some(frame => frame.type === f.type))).toMatchObject(
      frames.map(frame => ({ type: frame.type, threadId: "t-remote", machine: { nodeId: "mbp-hub" } })),
    );
    client.close();
  });

  it("sends archive and delete of a thread on another machine to that machine, once the host forwards them", async () => {
    const { transport, client } = connected();
    // No host_status yet (or a host before remoteDeleteArchive): an update message, nothing sent.
    const refused = await client.command({ type: "delete_thread", threadId: "t-remote" });
    expect(refused).toMatchObject({ ok: false, error: { reason: "remote_outdated", message: "Update the GOAT 2 host this app is connected to before deleting or archiving threads on jun's MacBook Pro." } });
    expect(transport.sent.some((f) => f.type === "delete_thread")).toBe(false);
    hostStatus(transport, { remoteDeleteArchive: true });
    void client.command({ type: "delete_thread", threadId: "t-remote" });
    void client.command({ type: "archive_thread", threadId: "t-remote", archived: true });
    void client.command({ type: "delete_thread", threadId: "t-local" });
    const sent = transport.sent.filter((f) => f.type === "delete_thread" || f.type === "archive_thread");
    expect(sent).toMatchObject([
      { type: "delete_thread", threadId: "t-remote", machine: { nodeId: "mbp-hub" } },
      { type: "archive_thread", threadId: "t-remote", archived: true, machine: { nodeId: "mbp-hub" } },
      { type: "delete_thread", threadId: "t-local" },
    ]);
    expect(sent[2]).not.toHaveProperty("machine");
    client.close();
  });

  it("reports the host's soft delete setting for the delete dialog", () => {
    const { transport, client } = connected();
    expect(client.softDeleteReceipts()).toBeNull();
    hostStatus(transport, { softDeleteReceipts: false });
    expect(client.softDeleteReceipts()).toBe(false);
    hostStatus(transport, { softDeleteReceipts: true });
    expect(client.softDeleteReceipts()).toBe(true);
    client.close();
  });

  it("routes commit reads and commit diffs to the remote machine only with panel support", async () => {
    const { transport, client } = connected();
    await expect(client.vcsCommits({ threadId: "t-remote" })).rejects.toThrow(/update/i);
    expect(transport.sent.some((f) => f.type === "vcs_commits")).toBe(false);
    hostStatus(transport, { remotePanels: true });
    const commits = client.vcsCommits({ threadId: "t-remote", runId: "run" });
    const diff = client.vcsDiff({ threadId: "t-remote", scope: "commit", commitSha: "abc", ignoreWhitespace: true });
    const requests = transport.sent.filter((f) => f.type === "vcs_commits" || f.type === "vcs_diff");
    expect(requests).toMatchObject([
      { type: "vcs_commits", threadId: "t-remote", runId: "run", machine: { nodeId: "mbp-hub" } },
      { type: "vcs_diff", threadId: "t-remote", scope: "commit", commitSha: "abc", machine: { nodeId: "mbp-hub" } },
    ]);
    for (const request of requests) {
      if (request.type === "vcs_commits" || request.type === "vcs_diff") transport.emit({ type: "error", reqId: request.reqId, code: "not_available", message: "unsupported" });
    }
    await expect(commits).rejects.toThrow("unsupported");
    await expect(diff).rejects.toThrow("unsupported");
    client.close();
  });

  it("opens images and files of a remote thread through this host only when it serves them from that machine", async () => {
    const older = connected();
    const refused = await older.client.command({ type: "create_asset_url", threadId: "t-remote", attachmentId: "att_1" });
    expect(refused).toMatchObject({ ok: false, error: { reason: "remote_unsupported", message: "Opening images and files of a thread on jun's MacBook Pro isn't available from here yet." } });
    expect(older.transport.sent.some((f) => f.type === "create_asset_url")).toBe(false);
    older.client.close();

    const { transport, client } = connected();
    const statusSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
    if (!statusSub) throw new Error("expected subscribe_host_status");
    transport.emit({ type: "host_status", subId: statusSub.subId, remoteAssets: true, remotePanels: true } as unknown as HostFrame);
    void client.command({ type: "create_asset_url", threadId: "t-remote", attachmentId: "att_1" });
    void client.command({ type: "create_asset_url", threadId: "t-local", attachmentId: "att_2" });
    void client.workspaceAssetUrl("/Users/jun/repo", "shot.png", { threadId: "t-remote" });
    const minted = transport.sent.filter((f) => f.type === "create_asset_url");
    expect(minted[0]).toMatchObject({ threadId: "t-remote", machine: { nodeId: "mbp-hub" }, attachmentId: "att_1" });
    expect(minted[1]).not.toHaveProperty("machine");
    expect(transport.sent.find((f) => f.type === "workspace_asset_url")).toMatchObject({ threadId: "t-remote", machine: { nodeId: "mbp-hub" }, relativePath: "shot.png" });
    client.close();
  });


  it("watches a remote thread's live preview on its machine (thread id and machine) only when this host relays it", async () => {
    const { transport, client } = connected();
    const frames: unknown[] = [];
    let disconnected = 0;
    const stop = client.subscribePreviewFrames({ threadId: "t-remote" }, (event) => frames.push(event), () => { disconnected += 1; });
    // No host status yet: nothing goes out (this host would answer for its own desktop).
    expect(transport.sent.some((f) => f.type === "subscribe_preview_frames")).toBe(false);
    const statusSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
    if (!statusSub) throw new Error("expected subscribe_host_status");
    transport.emit({ type: "host_status", subId: statusSub.subId, remotePanels: true } as unknown as HostFrame);
    expect(transport.sent.some((f) => f.type === "subscribe_preview_frames")).toBe(false);
    transport.emit({ type: "host_status", subId: statusSub.subId, remotePanels: true, remotePreview: true } as unknown as HostFrame);
    const sent = transport.sent.filter((f) => f.type === "subscribe_preview_frames");
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ threadId: "t-remote", machine: { nodeId: "mbp-hub" } });
    void client.subscribePreviewFrames({ threadId: "t-local" }, () => {});
    const local = transport.sent.filter((f) => f.type === "subscribe_preview_frames")[1];
    expect(local).toMatchObject({ threadId: "t-local" });
    expect(local).not.toHaveProperty("machine");
    // Its stream to that machine failed: the card keeps no picture from before (fail closed).
    transport.emit({ type: "error", subId: (sent[0] as { subId: string }).subId, code: "remote_unreachable", message: "B is offline" } as unknown as HostFrame);
    expect(disconnected).toBe(1);
    expect(frames.at(-1)).toEqual({ type: "unavailable", reason: "unsupported" });
    stop();
    client.close();
  });


  it("reads a remote thread's skills from its machine (thread id and machine, never a cwd) only when this host can", async () => {
    const older = connected();
    expect(await older.client.listComposerSkills({ threadId: "t-remote", cwd: "/Users/jun/repo" })).toMatchObject({ ok: false, unsupported: true });
    expect(older.transport.sent.some((f) => f.type === "rescan_global_skills")).toBe(false);
    older.client.close();

    const { transport, client } = connected();
    const statusSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
    if (!statusSub) throw new Error("expected subscribe_host_status");
    transport.emit({ type: "host_status", subId: statusSub.subId, remoteSkills: true, remotePanels: true } as unknown as HostFrame);
    void client.listComposerSkills({ threadId: "t-remote", cwd: "/Users/jun/repo" });
    void client.listComposerSkills({ threadId: "t-local", cwd: "/tmp/local" });
    const sent = transport.sent.filter((f) => f.type === "rescan_global_skills");
    expect(sent[0]).toMatchObject({ threadId: "t-remote", machine: { nodeId: "mbp-hub" }, includeBuiltIn: true });
    expect(sent[0]).not.toHaveProperty("cwd");
    expect(sent[1]).toMatchObject({ threadId: "t-local", cwd: "/tmp/local" });
    expect(sent[1]).not.toHaveProperty("machine");
    client.close();
  });


  it("answers a secret request of a remote thread on its machine only when the host carries secret answers there", async () => {
    const answer = { type: "answer_secret_request" as const, threadId: "t-remote", requestId: "q-1", answer: { type: "save" as const, secret: "CANARY" } };
    const older = connected();
    const refused = await older.client.command(answer);
    expect(refused).toMatchObject({ ok: false, error: { reason: "remote_unsupported", message: "Answering a secret request of a thread on jun's MacBook Pro isn't available from here yet." } });
    expect(older.transport.sent.some((f) => f.type === "answer_secret_request")).toBe(false);
    older.client.close();

    const { transport, client } = connected();
    const statusSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
    if (!statusSub) throw new Error("expected subscribe_host_status");
    transport.emit({ type: "host_status", subId: statusSub.subId, remoteSecretAnswers: true } as unknown as HostFrame);
    void client.command(answer);
    void client.command({ ...answer, threadId: "t-local" });
    const sent = transport.sent.filter((f) => f.type === "answer_secret_request");
    expect(sent[0]).toMatchObject({ threadId: "t-remote", machine: { nodeId: "mbp-hub" } });
    expect(sent[1]).not.toHaveProperty("machine");

    // The check of the connection has to reach the same machine as the answer.
    void client.command({ type: "open_secret_intake", threadId: "t-remote", requestId: "q-1" });
    expect(transport.sent.find((f) => f.type === "open_secret_intake")).toMatchObject({ threadId: "t-remote", machine: { nodeId: "mbp-hub" } });
    client.close();
  });

  it("F-7: forwards mcp_app_request to the thread's owner when host_status.remoteProjects is true", async () => {
    const req = {
      type: "mcp_app_request" as const,
      threadId: "t-remote",
      itemId: "item-1",
      request: { op: "call_tool" as const, name: "ping", arguments: {} },
    };
    const older = connected();
    const refused = await older.client.command(req);
    expect(refused).toMatchObject({ ok: false, error: { reason: "remote_unsupported" } });
    expect(older.transport.sent.some((f) => f.type === "mcp_app_request")).toBe(false);
    older.client.close();

    const { transport, client } = connected();
    const statusSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
    if (!statusSub) throw new Error("expected subscribe_host_status");
    transport.emit({ type: "host_status", subId: statusSub.subId, remoteProjects: true } as unknown as HostFrame);
    void client.command(req);
    void client.command({ ...req, threadId: "t-local" });
    const sent = transport.sent.filter((f) => f.type === "mcp_app_request");
    expect(sent[0]).toMatchObject({ threadId: "t-remote", machine: { nodeId: "mbp-hub" } });
    expect(sent[1]).not.toHaveProperty("machine");
    client.close();
  });

  it("gates threadless remote listComposerSkills on remoteSkillsMcp (not remoteSkills)", async () => {
    const remoteMachine = { nodeId: "mbp-hub", name: "jun's MacBook Pro" };
    // Host with remoteSkills=true but remoteSkillsMcp=false must NOT send a threadless remote rescan
    const panelOnly = connected();
    const panelStatus = panelOnly.transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
    if (!panelStatus) throw new Error("expected subscribe_host_status");
    panelOnly.transport.emit({ type: "host_status", subId: panelStatus.subId, remoteSkills: true, remoteSkillsMcp: false } as unknown as HostFrame);
    expect(await panelOnly.client.listComposerSkills({ machine: remoteMachine })).toMatchObject({ ok: false, unsupported: true });
    expect(panelOnly.transport.sent.some((f) => f.type === "rescan_global_skills")).toBe(false);
    panelOnly.client.close();

    // Host with remoteSkillsMcp=true sends threadless rescan_global_skills with machine
    const { transport, client } = connected();
    const statusSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
    if (!statusSub) throw new Error("expected subscribe_host_status");
    transport.emit({ type: "host_status", subId: statusSub.subId, remoteSkillsMcp: true } as unknown as HostFrame);
    void client.listComposerSkills({ machine: remoteMachine });
    const sent = transport.sent.filter((f) => f.type === "rescan_global_skills");
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ machine: remoteMachine, includeBuiltIn: true });
    expect(sent[0]).not.toHaveProperty("threadId");
    client.close();
  });
});

