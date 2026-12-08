// HostClient: the public class; its constructor wires the transport, cache, outbox and host status capability feed.
import type { HostStatus } from "../hostStatus.ts";
import { threadKey } from "../threadIdentity.ts";
import { hostStatusBotModelPolicy } from "@goat2/contracts-rs";
import { emptyState, emptyThread } from "../store.ts";
import type { OutboxStorage } from "../outbox.ts";
import type { Transport } from "../transport.ts";
import { collectAcceptedClientRequestIds, extractRemoteHostCapabilities } from "@goat2/client";
import { type CacheStorage, INITIAL_COMPUTER_USE_STATE, CLOSED_THREADS_KEPT } from "./shared.ts";
import { HostClientFrames } from "./frames.ts";

export class HostClient extends HostClientFrames {
  constructor(transport: Transport, opts: { outbox: OutboxStorage; cache: CacheStorage | null; demo: string | null }) {
    super(transport, opts);
    // A refusal remembered from an earlier run hides the cache, offline too (GOAT 1 #3473).
    const refusedAtStart = opts.cache?.refusal?.() ?? null;
    if (refusedAtStart) opts.cache?.clear?.();
    const cached = refusedAtStart ? null : (opts.cache?.load() ?? null);
    const state = emptyState();
    if (cached) {
      // A cache written before machine-scoped keys (L1 S2) holds remote cards under their bare id: re-key them so a
      // remote card can never stand in for a local thread with the same id.
      state.cards = Object.fromEntries(Object.entries(cached.cards).map(([key, card]) => [card.machine && key === card.id ? threadKey(card.id, card.machine) : key, card]));
      state.bots = cached.bots;
      const cachedAcceptedIds = new Set<string>();
      for (const [threadId, lines] of Object.entries(cached.lines ?? {})) {
        const card = cached.cards[threadId];
        const last = lines.at(-1);
        const replayRule = cached.replayRules?.[threadId];
        for (const id of collectAcceptedClientRequestIds(lines)) cachedAcceptedIds.add(id);
        state.threads[threadId] = { ...emptyThread(threadId, null), lines, hasOlder: (lines[0]?.seq ?? 1) > 1,
          cursor: card && last ? { epoch: card.epoch, seq: last.seq } : null, ...(replayRule === undefined ? {} : { replayRule }) };
      }
      if (cachedAcceptedIds.size > 0) this.outbox.onAccepted(cachedAcceptedIds);
      // Cached transcripts are closed threads too: newest by card time are kept, the rest dropped (and not re-saved).
      const byAge = Object.keys(state.threads).sort((a, b) => (cached.cards[a]?.updatedAt ?? "").localeCompare(cached.cards[b]?.updatedAt ?? ""));
      for (const id of byAge.slice(0, Math.max(0, byAge.length - CLOSED_THREADS_KEPT))) delete state.threads[id];
      this.closedThreads = byAge.slice(-CLOSED_THREADS_KEPT);
    }
    this.snapshot = { state, connection: transport.state, everConnected: transport.state === "open", disconnectCount: 0, intentionallyClosed: false, fromCache: cached !== null, accessRefused: refusedAtStart, outbox: this.outbox.list(), demo: opts.demo, usageLedger: null, computerUseState: INITIAL_COMPUTER_USE_STATE };
    this.outbox.subscribe(() => {
      const sending = this.outbox.list().some((entry) => entry.status === "sending");
      if (this.outboxSending && !sending) this.outboxLastSendEnd = Date.now();
      this.outboxSending = sending;
      this.set({ outbox: this.outbox.list() });
    });
    this.hostStatusFeed.watch((status, event) => {
      const typed = status as (HostStatus & { workspaceFilesThreadScope?: boolean; checkpointRevertMarkers?: boolean; softDeleteReceipts?: boolean; vcsLiveStatus?: boolean; decisionFreeText?: boolean }) | null;
      const caps = event === "status" ? extractRemoteHostCapabilities(status) : null;
      this.remoteCaps = caps;
      this.workspaceFilesThreadScope = typed?.workspaceFilesThreadScope === true;
      this.vcsLiveStatusSupported =
        event === "status"
          ? typed?.vcsLiveStatus === true
          : event === "error"
            ? false
            : null;
      const prevRemotePanelsSupported = this.remotePanelsSupported;
      this.remotePanelsSupported = caps ? caps.remotePanels : event === "error" ? false : null;
      this.remotePanels = this.remotePanelsSupported === true;
      if (this.remotePanelsSupported !== prevRemotePanelsSupported && this.snapshot.connection === "open") {
        this.syncDeferredRemotePanelWatches();
      }
      const prevRemoteSettingsSupported = this.remoteSettingsSupported;
      this.remoteSettingsSupported = caps ? caps.remoteSettings : event === "error" ? false : null;
      this.remoteSettings = this.remoteSettingsSupported === true;
      this.remoteProviderSetup = caps?.remoteProviderSetup === true;
      const prevRemoteStorage = this.remoteStorageSupported;
      this.remoteStorageSupported = caps ? caps.remoteStorage : event === "error" ? false : null;
      if (this.remoteStorageSupported !== prevRemoteStorage && this.snapshot.connection === "open") {
        this.remoteStorage.onCapabilityChanged();
      }
      this.remoteSkillsMcp = caps?.remoteSkillsMcp === true;
      this.remoteMcpEdit = caps?.remoteMcpEdit === true;
      this.remoteSourceControl = caps?.remoteSourceControl === true;
      this.remoteComputerUse = caps?.remoteComputerUse === true;
      this.remoteDevices = caps?.remoteDevices === true;
      this.remoteMemory = caps?.remoteMemory === true;
      this.remoteSecrets = caps?.remoteSecrets === true;
      this.remoteArtifacts = caps?.remoteArtifacts === true;
      this.remoteBots = caps?.remoteBots === true;
      this.remoteFleetRouting = caps?.remoteFleetRouting === true;
      if (this.remoteSettingsSupported !== prevRemoteSettingsSupported && this.snapshot.connection === "open") {
        this.remoteSettingsFeeds.onCapabilityChanged();
      }
      this.remoteProviderFlowsSupported = caps ? caps.remoteProviderFlows : event === "error" ? false : null;
      this.remoteMarkReadSupported = caps?.remoteMarkRead ?? null;
      this.remoteThreadCommandsSupported = caps?.remoteThreadCommands ?? null;
      this.remoteDeleteArchiveSupported = caps?.remoteDeleteArchive ?? null;
      this.softDeleteReceiptsValue = event === "status" && typeof typed?.softDeleteReceipts === "boolean" ? typed.softDeleteReceipts : null;
      this.botChatTabsValue = event === "status" && typed?.botChatTabs === true;
      this.remoteSecretAnswersSupported = caps?.remoteSecretAnswers ?? null;
      this.remoteAssetsSupported = caps?.remoteAssets ?? null;
      this.remoteSkillsSupported = caps?.remoteSkills ?? null;
      this.remoteSideChatForkSupported = caps?.remoteSideChatFork ?? null;
      this.remoteMoreThreadCommandsSupported = caps?.remoteMoreThreadCommands ?? null;
      this.remoteThreadWorkspaceSupported = caps?.remoteThreadWorkspace ?? null;
      this.remoteMergeAndReceiptsSupported = caps?.remoteMergeAndReceipts ?? null;
      this.remoteRemoveWorktreeSupported = caps?.remoteRemoveWorktree ?? null;
      this.remoteWorktreeScriptsSupported = caps?.remoteWorktreeScripts ?? null;
      this.storageCleanupBackgroundSupported = event === "status" && typed?.storageCleanupBackground === true;
      this.checkpointRevertMarkersSupported = event === "status" ? typed?.checkpointRevertMarkers === true : null;
      this.remotePreviewSupported = caps?.remotePreview ?? null;
      // A remote card's preview that waited for this host's status starts once the host relays it.
      if (this.remotePreviewSupported === true && this.snapshot.connection === "open") {
        for (const watch of this.previewFrameWatches) if (watch.subId === null && watch.remoteMachine) this.subscribePreviewFrameWatch(watch);
      }
      this.decisionFreeTextSupported = event === "status" ? typed?.decisionFreeText === true : null;
      this.remoteThreadContextSupported = caps ? caps.remoteThreadContext : event === "error" ? false : null;
      this.botModelPolicySupported = event === "status" ? hostStatusBotModelPolicy(status) : event === "error" ? false : null;
      if (this.remoteThreadContextSupported !== null || this.botModelPolicySupported !== null) {
        this.flushOutbox();
      }
    });
    transport.onState((s) => this.onState(s));
    transport.onFrame((f) => this.onFrame(f));
    transport.onRefusal?.((reason) => this.onRefusal(reason));
    if (transport.state === "open") this.onState("open");
    else if (transport.state === "closed") this.memoryFeed.onClosed();
  }
}
