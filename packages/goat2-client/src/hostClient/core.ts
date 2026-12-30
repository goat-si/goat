// HostClientCore: the host client (transport, folded state, outbox and every feed) built as a chain of layers (state ->
// snapshot -> commands -> threads -> workspace -> feeds -> watches -> settings -> forge -> connection -> frames -> core).
// Platform-neutral: the runtime comes in as a HostClientPlatform (platform.ts). Web's HostClient
// (apps/web/src/host/client/hostClient.ts) is this class with the browser platform.
import { hydrateCachedState } from "../cacheHydration.ts";
import { CLOSED_THREADS_KEPT } from "../clientSharedTypes.ts";
import { createChunkedCowMap } from "../chunkedCow.ts";
import { INITIAL_COMPUTER_USE_STATE } from "../computerUseState.ts";
import type { ThreadView } from "../hostStore.ts";
import { applyHostStatusFlagStage, readHostStatusFlags } from "../hostStatusFlags.ts";
import type { HostClientOptions, HostClientTransport } from "./platform.ts";
import { createHostClientActions, type HostClientActions } from "./actions.ts";
import { HostClientFrames } from "./frames.ts";

export class HostClientCore extends HostClientFrames {
  /** Frozen static action object separated from reactive HostSnapshot state (H-21). */
  readonly actions: HostClientActions;

  constructor(transport: HostClientTransport, opts: HostClientOptions) {
    super(transport, opts);
    // A refusal remembered from an earlier run hides the cache, offline too (GOAT 1 #3473).
    const refusedAtStart = opts.cache?.refusal?.() ?? null;
    if (refusedAtStart) opts.cache?.clear?.();
    const cached = refusedAtStart ? null : (opts.cache?.load() ?? null);
    // Remote cards re-keyed, cached transcripts as closed threads (the newest CLOSED_THREADS_KEPT): cacheHydration.ts.
    const { state, acceptedIds, closedThreads } = hydrateCachedState(cached, CLOSED_THREADS_KEPT);
    if (cached) {
      if (acceptedIds.size > 0) this.outbox.onAccepted(new Set(acceptedIds));
      this.closedThreads = closedThreads;
    }
    this.snapshot = { state, connection: transport.state, everConnected: transport.state === "open", disconnectCount: 0, intentionallyClosed: false, fromCache: cached !== null, accessRefused: refusedAtStart, outbox: this.outbox.list(), demo: opts.demo, usageLedger: null, computerUseState: INITIAL_COMPUTER_USE_STATE };
    this.lastNotifiedSnapshot = this.snapshot;
    this.threadChunks = createChunkedCowMap<ThreadView>({ initial: state.threads });
    this.lastNotifiedThreadChunks = this.threadChunks;
    this.threadChunksSyncedRef = state.threads;
    this.actions = createHostClientActions(this);
    this.outbox.subscribe(() => {
      const sending = this.outbox.list().some((entry) => entry.status === "sending");
      if (this.outboxSending && !sending) this.outboxLastSendEnd = Date.now();
      this.outboxSending = sending;
      this.set({ outbox: this.outbox.list() });
    });
    // The flags go out in the order this client always took them (applyHostStatusFlagStage): each effect runs after its
    // stage, so a callback it calls synchronously reads the flags it read before. Effects read the current flags (a nested status during an effect wins), each change against its value before its stage.
    this.hostStatusFeed.watch((status, event) => {
      const next = readHostStatusFlags(status, event);
      const open = this.connectionOpen;
      const stage = (n: number) => { const before = this.hostFlags; this.hostFlags = applyHostStatusFlagStage(before, next, n); return before; };
      if (stage(0).remotePanelsSupported !== this.hostFlags.remotePanelsSupported && open()) this.syncDeferredRemotePanelWatches();
      const beforeSettings = stage(1);
      if (beforeSettings.remoteStorageSupported !== this.hostFlags.remoteStorageSupported && open()) this.remoteStorage.onCapabilityChanged();
      stage(2);
      if (beforeSettings.remoteSettingsSupported !== this.hostFlags.remoteSettingsSupported && open()) this.remoteSettingsFeeds.onCapabilityChanged();
      stage(3);
      // A remote card's preview that waited for this host's status starts once the host relays it.
      if (this.hostFlags.remotePreviewSupported === true && open()) {
        for (const watch of this.previewFrameWatches) if (watch.subId === null && watch.remoteMachine) this.subscribePreviewFrameWatch(watch);
      }
      stage(4);
      if (this.hostFlags.remoteThreadContextSupported !== null || this.hostFlags.botModelPolicySupported !== null || this.hostFlags.quotedReplySupported !== null) this.flushOutbox();
    });
    transport.onState((s) => this.onState(s));
    transport.onFrame((f) => this.onFrame(f));
    transport.onRefusal?.((reason) => this.onRefusal(reason));
    if (transport.state === "open") this.onState("open");
    else if (transport.state === "closed") this.memoryFeed.onClosed();
  }
}
