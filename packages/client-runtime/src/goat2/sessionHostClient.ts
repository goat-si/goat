// Session boundary for renderers sharing the same client across socket reconnects.
// Keep ordinary subscription replay on transport loss. A revoked owner cannot replay
// an old feed, accept a late result or reconnect a retired transport.
import type { HostFrame, Project } from "@goat2/contracts-rs";
import { HostClientCore, type CacheSnapshot, type CacheStorage, type ProjectsFeed, type HostAccessRefusal, type HostConnectionState } from "@goat2/client";

type DisplaySnapshot = CacheSnapshot & { readonly sidebarProjects?: readonly Project[] };

// Attach labels to the existing coalesced shell write. Do not replay projects to the
// command palette, script runner, Settings, or any RPC consumer before a live answer.
function sidebarCache(cache: CacheStorage | null) {
  const display = { projects: [] as readonly Project[] };
  const storage: CacheStorage | null = cache && {
    ...cache,
    load() {
      const saved: DisplaySnapshot | null = cache.load();
      display.projects = saved?.sidebarProjects ?? [];
      return saved;
    },
    save(snapshot) {
      const saved: DisplaySnapshot = { ...snapshot, sidebarProjects: display.projects };
      cache.save(saved);
    },
    clear() { display.projects = []; cache.clear?.(); },
  };
  return { display, storage };
}

let nextRendererSession = 0;

export class SessionHostClient extends HostClientCore {
  readonly rendererSession = ++nextRendererSession;
  readonly storageScope: string | null;
  private readonly display: { projects: readonly Project[] };
  private retired = false;

  get sidebarProjects() { return this.lastProjects?.projects ?? this.display.projects; }

  protected override publishProjects(feed: ProjectsFeed) {
    super.publishProjects(feed);
    if (!this.cache || this.snapshot.accessRefused) return;
    this.display.projects = feed.projects.slice(0, 200).map(({ id, title, workspaceRoot, pinnedAt, archivedAt, createdAt, updatedAt, deletedAt }) => ({
      id, title, workspaceRoot, pinnedAt: pinnedAt ?? null, archivedAt: archivedAt ?? null,
      createdAt, updatedAt, deletedAt, scripts: [], defaultModelSelection: null, repositoryActionsEnabled: false,
    }));
    this.saveCache();
  }

  protected override onFrame(frame: HostFrame) {
    if (this.retired || this.snapshot.accessRefused) return;
    if (frame.type === "error" && frame.subId && ["permission_denied", "unauthenticated", "access_denied", "forbidden"].includes(frame.code)) {
      // The base fleet reducer keeps history on ordinary feed failures. A denial has no history.
      if (frame.subId === this.fleetSubId) this.lastFleet = null;
      if (frame.subId === this.inboxSubId) {
        this.inboxSubId = null;
        this.clearInboxPartial();
        this.publishInbox({ loaded: true, items: [], unavailable: frame.code });
        return;
      }
    }
    super.onFrame(frame);
  }

  // Inbox contains private question bodies. Card counts are a separate display feed.
  protected override onState(state: HostConnectionState) {
    if (this.retired) return;
    if (state !== "open") this.lastInbox = null;
    super.onState(state);
  }

  get liveInbox() {
    return this.snapshot.connection === "open" && !this.snapshot.accessRefused ? this.lastInbox : null;
  }

  protected override onRefusal(reason: HostAccessRefusal) {
    super.onRefusal(reason);
    this.set({ usageLedger: null });
    this.lastProviders = null;
    this.lastSettings = null;
    this.lastAppearance = null;
    this.publishProviderFeed({ providers: null, status: "refused", refusal: reason });
    this.publishProjects({ projects: [], unavailable: reason });
    this.publishProjectClones({ clones: [], unavailable: reason });
    this.publishFleet({ snapshot: null, unavailable: reason });
    this.publishInbox({ loaded: false, items: [], unavailable: reason });
    this.lastInbox = null;
    for (const notify of this.connectionListeners) notify();
  }

  retire() {
    if (this.retired) return;
    this.onRefusal("authentication");
    this.onState("closed");
    this.retired = true;
    this.close();
  }

  constructor(transport: ConstructorParameters<typeof HostClientCore>[0], opts: ConstructorParameters<typeof HostClientCore>[1] & { storageScope?: string | null }) {
    const { display, storage } = sidebarCache(opts.cache);
    super(transport, { ...opts, cache: storage });
    this.display = display;
    this.storageScope = opts.storageScope ?? null;
    this.watchHostStatus((status, event) => {
      if (event === "reset" || status?.botWorkLedger || !this.snapshot.state.botWork) return;
      const { botWork: _removed, ...state } = this.snapshot.state;
      this.setState(state);
    });
  }
}
