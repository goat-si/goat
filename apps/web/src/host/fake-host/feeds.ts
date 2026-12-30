// FakeHost layer 3: connection callbacks, uploads, the usage ledger, cleanup runs and the pushed feeds
// (preview frames, computer use state, agent cursor, browser tab owners).
import type { ConnectionState } from "../transport.ts";
import { ATTACHMENT_IMAGE_MAX_BYTES,ATTACHMENT_FILE_MAX_BYTES } from "@goat2/contracts-rs";
import type { AgentCursorSnapshot,AttachmentUploadRequest,ChatAttachment,PromptSuggestion } from "@goat2/contracts-rs";
import { installFakeUploadXhr } from "../fakeUploadXhr.ts";
import type { ServerProviderEntry } from "../../providers/wire.ts";
import type { CommandResult,HostFrame,ThreadCard,UsageLedgerAggregate,UsageLedgerBucket,UsageLedgerSnapshot } from "../wire.ts";
import { fakeHostCounters } from "./helpers.ts";
import { FakeHostScenes } from "./scenes.ts";

export abstract class FakeHostFeeds extends FakeHostScenes {

  // ------------------------------------------------------------ Transport
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  close() { this.closed = true; this.restoreUploadXhr?.(); this.restoreUploadXhr = null; this.drop(); }

  /** Install only for the composer-attachments scene. */
  enableComposerAttachments() {
    this.uploadScene = true;
    if (typeof window !== "undefined") this.uploadHttpBase = window.location.origin;
    if (typeof window !== "undefined" && !this.restoreUploadXhr) this.restoreUploadXhr = installFakeUploadXhr((token, bytes) => this.uploadBytes(token, bytes));
  }

  protected uploadBytes(token: string, bytes: Uint8Array): { status: number; attachment?: ChatAttachment } {
    const upload = this.uploads.get(token);
    if (!upload || Date.parse(this.opts.now()) >= upload.expiresAt) return { status: 404 };
    const limit = upload.attachment.type === "image" ? ATTACHMENT_IMAGE_MAX_BYTES : ATTACHMENT_FILE_MAX_BYTES;
    if (bytes.length > limit) return { status: 413 };
    if (bytes.length !== upload.attachment.sizeBytes) return { status: 400 };
    if (upload.bytes && (upload.bytes.length !== bytes.length || upload.bytes.some((byte, i) => byte !== bytes[i]))) return { status: 409 };
    if (upload.threadId !== null && !this.world.threads[upload.threadId]) return { status: 404 };
    upload.bytes = bytes.slice();
    if (upload.threadId !== null) this.storeUploadAsset(upload.threadId, upload);
    return { status: 200, attachment: { ...upload.attachment, id: upload.attachmentId } };
  }
  protected storeUploadAsset(threadId: string, upload: { attachment: AttachmentUploadRequest; attachmentId: string; bytes?: Uint8Array }) {
    const thread = this.world.threads[threadId];
    if (!thread || !upload.bytes) return;
    const chunks: string[] = [];
    for (let offset = 0; offset < upload.bytes.length; offset += 16384) chunks.push(String.fromCharCode(...upload.bytes.subarray(offset, offset + 16384)));
    (thread.assets ??= {})[upload.attachmentId] = { mime: upload.attachment.mimeType, body: "data:" + upload.attachment.mimeType + ";base64," + btoa(chunks.join("")) };
  }
  /** C5-36: every named attachment must be a finished upload of this thread or an unbound draft upload, which the
   * input binds to the thread as it is accepted; anything else refuses the whole input (and binds nothing). */
  protected bindUploads(threadId: string, attachments: ReadonlyArray<{ id: string }> | undefined): Omit<CommandResult, "reqId"> | null {
    if (!this.uploadScene || !attachments?.length) return null;
    const uploads = attachments.map((attachment) => [...this.uploads.values()].find((upload) => upload.attachmentId === attachment.id));
    // As goat2-host (assets/uploads.rs resolve_for_send, core/commands.rs:611-619): another thread's own upload is not an
    // upload of this thread (attachment_not_uploaded); a draft another thread's input bound is refused (invalid_request).
    if (uploads.some((upload) => upload && !upload.draft && upload.threadId !== threadId)) return this.unavailable("attachment_not_uploaded", "not_found", "Attachment has not been uploaded.");
    if (uploads.some((upload) => upload && upload.draft && upload.threadId !== null && upload.threadId !== threadId)) return this.fail("invalid_request", "An attachment belongs to another thread.");
    if (uploads.some((upload) => !upload?.bytes)) return this.unavailable("attachment_not_uploaded", "not_found", "Attachment has not been uploaded.");
    for (const upload of uploads) {
      if (upload && upload.threadId === null) { upload.threadId = threadId; this.storeUploadAsset(threadId, upload); }
    }
    return null;
  }
  /** Tests/E2E: inject or update the CLI usage ledger snapshot pushed to subscribe_usage / query_usage. */
  setUsageLedger(snapshot: UsageLedgerSnapshot | null) {
    this.usageRefused = null;
    this.usageLedgerOverride = snapshot;
    if (snapshot !== null) {
      for (const subId of this.usageSubs) {
        this.emit({ type: "usage", subId, snapshot });
      }
    }
  }
  /** Tests: simulate an older host or disabled usage ledger returning an error. */
  refuseUsageLedger(code = "not_available", message = "Usage ledger is not available on this host.") {
    this.usageRefused = { code, message };
    for (const subId of this.usageSubs) {
      this.emit({ type: "error", subId, code, message });
    }
    this.usageSubs.clear();
  }
  protected getUsageLedgerSnapshot(): UsageLedgerSnapshot {
    if (this.usageLedgerOverride !== null) return this.usageLedgerOverride;
    return this.buildDemoUsageLedgerSnapshot();
  }
  /**
   * The demo history's GOAT-run Codex session: the Usage page joins a CLI session to a GOAT thread only through the
   * thread's engineRef (goat2_ts_p6_usage_reconcile U2), so the linked demo thread names that session, as a real host
   * does once the engine starts one. Sets it once, without moving the thread in the list.
   */
  protected demoLinkedEngineSession(): string {
    const t = this.world.threads["t-reviewer"] ?? Object.values(this.world.threads)[0];
    if (!t) return "cli-codex-demo-1";
    if (t.card.engineRef?.driver === "codex") return t.card.engineRef.id;
    const id = `019ae0d1-demo-codex-${t.card.id}`;
    t.card = { ...t.card, engineRef: { driver: "codex", id }, cardSeq: ++fakeHostCounters.cardSeq };
    for (const sub of this.cardSubs) this.emit({ type: "card_changed", subId: sub, card: t.card });
    return id;
  }
  protected buildDemoUsageLedgerSnapshot(): UsageLedgerSnapshot {
    const nowIso = this.opts.now();
    const nowMs = Number.isFinite(Date.parse(nowIso)) ? Date.parse(nowIso) : Date.now();
    const dayStr = (offsetDays: number) => new Date(nowMs - offsetDays * 86_400_000).toISOString().slice(0, 10);
    const makeAgg = (
      eventCount: number,
      inputTokens: number,
      cacheReadTokens: number,
      cacheWriteTokens: number,
      outputTokens: number,
      reasoningTokens: number,
      estimatedCostUsd: number,
      reportedCostUsd?: number,
    ): UsageLedgerAggregate => {
      const totalTokens = inputTokens + cacheReadTokens + cacheWriteTokens + outputTokens + reasoningTokens;
      const denom = inputTokens + cacheReadTokens + cacheWriteTokens;
      const effectiveCostUsd = reportedCostUsd ?? estimatedCostUsd;
      return {
        eventCount,
        inputTokens,
        cacheReadTokens,
        cacheWriteTokens,
        outputTokens,
        reasoningTokens,
        totalTokens,
        cacheHitRate: denom > 0 ? cacheReadTokens / denom : 0,
        estimatedCostUsd,
        ...(reportedCostUsd !== undefined ? { reportedCostUsd } : {}),
        effectiveCostUsd,
        pricedEventCount: eventCount,
        unpricedEventCount: 0,
      };
    };
    const sumAgg = (items: ReadonlyArray<UsageLedgerAggregate>): UsageLedgerAggregate => {
      let eventCount = 0, inputTokens = 0, cacheReadTokens = 0, cacheWriteTokens = 0, outputTokens = 0, reasoningTokens = 0, estimatedCostUsd = 0, effectiveCostUsd = 0;
      let reportedSum = 0;
      let hasReported = false;
      for (const a of items) {
        eventCount += a.eventCount;
        inputTokens += a.inputTokens;
        cacheReadTokens += a.cacheReadTokens;
        cacheWriteTokens += a.cacheWriteTokens;
        outputTokens += a.outputTokens;
        reasoningTokens += a.reasoningTokens;
        estimatedCostUsd += a.estimatedCostUsd;
        effectiveCostUsd += a.effectiveCostUsd;
        if (a.reportedCostUsd !== undefined) { reportedSum += a.reportedCostUsd; hasReported = true; }
      }
      const totalTokens = inputTokens + cacheReadTokens + cacheWriteTokens + outputTokens + reasoningTokens;
      const denom = inputTokens + cacheReadTokens + cacheWriteTokens;
      return {
        eventCount,
        inputTokens,
        cacheReadTokens,
        cacheWriteTokens,
        outputTokens,
        reasoningTokens,
        totalTokens,
        cacheHitRate: denom > 0 ? cacheReadTokens / denom : 0,
        estimatedCostUsd,
        ...(hasReported ? { reportedCostUsd: reportedSum } : {}),
        effectiveCostUsd,
        pricedEventCount: eventCount,
        unpricedEventCount: 0,
      };
    };
    const linkedThreadId = this.demoLinkedEngineSession();

    const todayCodex = makeAgg(6, 95_000, 320_000, 0, 48_000, 12_000, 1.42);
    const todayClaude = makeAgg(4, 62_000, 180_000, 44_000, 36_000, 0, 1.85, 1.85);
    const today: UsageLedgerBucket = {
      window: "today",
      totals: sumAgg([todayCodex, todayClaude]),
      byProvider: [
        { provider: "codex", aggregate: todayCodex },
        { provider: "claude", aggregate: todayClaude },
      ],
      byModel: [
        { provider: "codex", model: "gpt-6.1-sol", aggregate: todayCodex },
        { provider: "claude", model: "claude-opus-4-6", aggregate: todayClaude },
      ],
      byDay: [
        { day: dayStr(0), provider: "codex", aggregate: todayCodex },
        { day: dayStr(0), provider: "claude", aggregate: todayClaude },
      ],
      bySession: [
        { provider: "codex", sessionId: linkedThreadId, models: ["gpt-6.1-sol"], firstSeen: nowIso, lastSeen: nowIso, aggregate: todayCodex },
        { provider: "claude", sessionId: "claude-cli-today-1", models: ["claude-opus-4-6"], firstSeen: nowIso, lastSeen: nowIso, aggregate: todayClaude },
      ],
    };

    const wCodex = makeAgg(24, 420_000, 1_480_000, 0, 210_000, 64_000, 6.18);
    const wClaude = makeAgg(16, 290_000, 860_000, 195_000, 165_000, 0, 8.45, 8.45);
    const week7d: UsageLedgerBucket = {
      window: "week7d",
      totals: sumAgg([wCodex, wClaude]),
      byProvider: [
        { provider: "codex", aggregate: wCodex },
        { provider: "claude", aggregate: wClaude },
      ],
      byModel: [
        { provider: "codex", model: "gpt-6.1-sol", aggregate: wCodex },
        { provider: "claude", model: "claude-opus-4-6", aggregate: wClaude },
      ],
      byDay: [
        { day: dayStr(5), provider: "codex", aggregate: makeAgg(5, 85_000, 310_000, 0, 42_000, 12_000, 1.24) },
        { day: dayStr(4), provider: "claude", aggregate: makeAgg(6, 110_000, 320_000, 75_000, 62_000, 0, 3.2, 3.2) },
        { day: dayStr(3), provider: "codex", aggregate: makeAgg(7, 130_000, 460_000, 0, 65_000, 20_000, 1.92) },
        { day: dayStr(2), provider: "claude", aggregate: makeAgg(6, 118_000, 360_000, 76_000, 67_000, 0, 3.4, 3.4) },
        { day: dayStr(1), provider: "codex", aggregate: makeAgg(6, 110_000, 390_000, 0, 55_000, 20_000, 1.6) },
        { day: dayStr(0), provider: "codex", aggregate: todayCodex },
        { day: dayStr(0), provider: "claude", aggregate: todayClaude },
      ],
      bySession: [
        { provider: "codex", sessionId: linkedThreadId, models: ["gpt-6.1-sol"], firstSeen: nowIso, lastSeen: nowIso, aggregate: wCodex },
        { provider: "claude", sessionId: "claude-cli-7d-session", models: ["claude-opus-4-6"], firstSeen: nowIso, lastSeen: nowIso, aggregate: wClaude },
      ],
    };

    const mCodex = makeAgg(78, 1_420_000, 5_100_000, 0, 710_000, 210_000, 21.4);
    const mClaude = makeAgg(52, 960_000, 2_900_000, 640_000, 540_000, 0, 28.9, 28.9);
    const month30d: UsageLedgerBucket = {
      window: "month30d",
      totals: sumAgg([mCodex, mClaude]),
      byProvider: [
        { provider: "codex", aggregate: mCodex },
        { provider: "claude", aggregate: mClaude },
      ],
      byModel: [
        { provider: "codex", model: "gpt-6.1-sol", aggregate: mCodex },
        { provider: "claude", model: "claude-opus-4-6", aggregate: mClaude },
      ],
      byDay: [
        { day: dayStr(18), provider: "codex", aggregate: makeAgg(18, 350_000, 1_200_000, 0, 175_000, 50_000, 5.2) },
        { day: dayStr(14), provider: "claude", aggregate: makeAgg(18, 330_000, 1_020_000, 220_000, 185_000, 0, 10.1, 10.1) },
        { day: dayStr(10), provider: "codex", aggregate: makeAgg(22, 410_000, 1_450_000, 0, 200_000, 62_000, 6.2) },
        ...week7d.byDay,
      ],
      bySession: [
        { provider: "codex", sessionId: linkedThreadId, models: ["gpt-6.1-sol"], firstSeen: nowIso, lastSeen: nowIso, aggregate: mCodex },
        { provider: "claude", sessionId: "claude-cli-30d-session", models: ["claude-opus-4-6"], firstSeen: nowIso, lastSeen: nowIso, aggregate: mClaude },
      ],
    };

    return {
      generatedAt: nowIso,
      today,
      week7d,
      month30d,
      quarter90d: { ...month30d, window: "quarter90d" },
      all: { ...month30d, window: "all" },
    };
  }

  /** Tests: drop the connection (frames in flight are lost). */
  drop() {
    this.cleanupSubs.clear(); this.cardSubs.clear(); this.threadSubs.clear(); this.threadSubMachines.clear(); this.projectSubs.clear(); this.remoteProjectSubs.clear(); this.projectCloneSubs.clear(); this.hostStatusSubs.clear(); this.fleetSubs.clear(); this.fleetSummarySubs.clear(); this.fleetUsageSubs.clear(); this.threadGroupSubs.clear(); this.phoneSubs.clear(); this.usageSubs.clear(); this.previewFrameSubs.clear(); this.terminals.resetConnection();
    this.setState("closed");
  }
  reconnect() { this.setState("open"); }
  holdHostStatus() { this.hostStatusHeld = true; }
  releaseHostStatus() {
    this.hostStatusHeld = false;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Tests: the thread's native engine session (the real host sets it when the engine starts a session). */
  setEngineRef(threadId: string, engineRef: ThreadCard["engineRef"]) {
    const t = this.world.threads[threadId];
    if (!t) throw new Error(`No fake thread ${threadId}`);
    this.touch(t, { engineRef });
  }
  /** Tests/E2E: inject live ProviderUsage on a provider instance (e2e/usage.spec.ts). */
  setProviderUsage(instanceId: string, usage: ServerProviderEntry["usage"]) {
    this.world.providers?.setUsage(instanceId, usage);
  }
  /** Tests/E2E: inject live ThreadTokenUsageSnapshot onto a thread card (e2e/usage.spec.ts). */
  setCardContextUsage(
    threadId: string,
    contextUsage: ThreadCard["contextUsage"],
    engine?: ThreadCard["engine"],
  ) {
    const t = this.world.threads[threadId];
    if (!t) throw new Error(`No fake thread ${threadId}`);
    this.touch(t, {
      ...(contextUsage === undefined ? {} : { contextUsage }),
      ...(engine === undefined ? {} : { engine }),
    });
  }
  protected emitCleanup(subId: string) {
    this.emit({ type: "storage_cleanup_report", subId, ...(this.cleanupReport ? { report: this.cleanupReport } : {}) });
    if (this.cleanupRunsServed && this.cleanupRun) this.emit({ type: "storage_cleanup_run", subId, run: this.cleanupRun });
  }
  /** Answer cleanup at once and send run progress, as goat2-host does since lane WC. With `hold` a confirmed run stays
   * running until finishCleanupRun(). */
  serveCleanupRuns(opts: { hold?: boolean } = {}) {
    this.cleanupRunsServed = true;
    this.cleanupRunHeld = opts.hold === true;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Serve a remote thread's checkpoints, Restore/Undo and worktree forks as a host with the remote flags does. */
  serveRemoteCheckpoints() {
    this.remoteCheckpointsServed = true;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Ends the running cleanup run: the preview's worktrees are removed, then the report and the run's end go out. */
  finishCleanupRun() {
    const run = this.cleanupRun;
    if (!run || run.state !== "running") return;
    const removed = run.total;
    if (this.cleanupReport) {
      const { worktreePreview: _preview, ...report } = this.cleanupReport;
      const now = this.opts.now();
      this.cleanupReport = { ...report, trigger: "manual", startedAt: run.startedAt, finishedAt: now, counts: { removed, kept: 0, failed: 0 }, runId: run.runId };
    }
    this.cleanupRun = { ...run, state: "finished", finishedAt: this.opts.now(), checked: run.total, counts: { removed, kept: 0, failed: 0 } };
    for (const subId of this.cleanupSubs) this.emitCleanup(subId);
  }
  /** Tests: the running cleanup run ends without its end reaching any subscriber (a host that no longer keeps it), and
   * the next run starts and is sent. */
  endCleanupRunUnseen() {
    const run = this.cleanupRun;
    if (!run || run.state !== "running") return;
    this.cleanupRun = { ...run, runId: `run-demo-${++this.cleanupRunSeq}`, number: this.cleanupRunSeq, startedAt: this.opts.now(), checked: 0 };
    for (const subId of this.cleanupSubs) this.emitCleanup(subId);
  }
  /** Tests: the host refuses the storage cleanup feed from now on, as one without it does. */
  refuseCleanupFeed() {
    this.cleanupServed = false;
  }
  protected clearCleanupPreview() {
    if (!this.cleanupReport?.worktreePreview) return;
    const { worktreePreview: _preview, ...report } = this.cleanupReport;
    this.cleanupReport = report;
    for (const subId of this.cleanupSubs) this.emitCleanup(subId);
  }

  /** Tests/E2E: inspect the fake host's current computer-use emergency stop state. */
  /** Tests/E2E: push a live preview_frame event to active subscribe_preview_frames watchers for a thread. */
  emitPreviewFrame(threadId: string, event: import("@goat2/contracts-rs").PreviewFrameEvent) {
    for (const [subId, sub] of this.previewFrameSubs) {
      if (sub.threadId === threadId) {
        this.emit({ type: "preview_frame", subId, threadId, event });
      }
    }
  }
  getPreviewFrameSubscriptions() {
    return [...this.previewFrameSubs.entries()].map(([subId, sub]) => ({ subId, ...sub }));
  }
  getComputerUseState(): { readonly emergencyStopped: boolean; readonly reason: string | null; readonly stoppedAt: number | null } {
    return this.computerUseState;
  }
  /** Tests/E2E: push a computer_use_state frame to subscribers. */
  emitComputerUseState(state: { readonly emergencyStopped: boolean; readonly reason?: string | null; readonly stoppedAt?: number | null }) {
    const reason = typeof state.reason === "string" && state.reason.trim().length > 0 ? state.reason : null;
    const stoppedAt = typeof state.stoppedAt === "number" && Number.isFinite(state.stoppedAt) ? state.stoppedAt : null;
    this.computerUseState = {
      emergencyStopped: state.emergencyStopped,
      reason,
      stoppedAt,
    };
    this.emit({
      type: "computer_use_state",
      emergencyStopped: state.emergencyStopped,
      ...(reason !== null ? { reason } : {}),
      ...(stoppedAt !== null ? { stoppedAt } : {}),
    });
  }
  /** Tests/E2E: push an agent_cursor frame to active subscribers of a thread. */
  emitAgentCursor(threadId: string, snapshot: AgentCursorSnapshot) {
    for (const [subId, watchedThreadId] of this.threadSubs) {
      if (watchedThreadId === threadId) {
        this.emit({ type: "agent_cursor", subId, threadId, snapshot });
      }
    }
  }

  /** Tests/E2E: push the thread's next-prompt suggestion (null clears it) to its subscribers. */
  emitPromptSuggestion(threadId: string, suggestion: PromptSuggestion | null) {
    for (const [subId, watchedThreadId] of this.threadSubs) {
      if (watchedThreadId === threadId) {
        this.emit({ type: "prompt_suggestion", subId, threadId, suggestion });
      }
    }
  }

  /** Tests/E2E: change a tab's host-owned state and deliver it to every thread subscriber. */
  emitBrowserTabOwner(threadId: string, tabId: string, owner: string, options: { generation?: number; closed?: boolean } = {}) {
    const generation = options.generation ?? 1;
    const sequence = ++this.browserOwnerSequence;
    const owners = this.browserOwners.get(threadId) ?? new Map();
    if (options.closed) owners.delete(tabId); else owners.set(tabId, { generation, owner, sequence });
    this.browserOwners.set(threadId, owners);
    for (const [subId, watched] of this.threadSubs) if (watched === threadId) this.emit({ type: "browser_tab_owner", subId, threadId, tabId, generation, owner, sequence, ...(options.closed ? { closed: true } : {}) });
  }

  /** Ends whatever stream a subId names (unsubscribe, or a subscribe that reuses the subId). */
  protected dropSubscription(subId: string) {
    this.artifacts?.unsubscribe(subId);
    this.cleanupSubs.delete(subId);
    this.cardSubs.delete(subId);
    this.threadSubs.delete(subId);
    this.threadSubMachines.delete(subId);
    this.terminals.unsubscribe(subId);
    this.providerSubs.get(subId)?.();
    this.providerSubs.delete(subId);
    this.providerSubEmitters.delete(subId);
    this.settingsSubs.delete(subId);
    this.projectSubs.delete(subId);
    this.remoteProjectSubs.delete(subId);
    this.projectCloneSubs.delete(subId);
    this.hostStatusSubs.delete(subId);
    this.fleetSubs.delete(subId);
    this.fleetSummarySubs.delete(subId);
    this.fleetUsageSubs.delete(subId);
    this.threadGroupSubs.delete(subId);
    this.phoneSubs.delete(subId);
    this.usageSubs.delete(subId);
    this.previewFrameSubs.delete(subId);
    this.memory?.unsubscribe(subId);
  }
}
