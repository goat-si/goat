// Project windows are independent of the live CardCursor. Only a matching card_page
// can advance one window. Search and direct selection may warm cards but never page it.
import type { ProjectCardPage, ProjectCardRequest, ProjectCardScope, ThreadCard } from "@goat2/contracts-rs";
import { ArchivedThreadPages } from "./archivedPages.ts";

/** The host pages quiet launched threads per launcher (crates/goat2-contracts project_cards.rs). A client asks for it
 * (projectPage initial launchChildren) only from a host that advertises it: an older host refuses the field. */
export const GOAT2_LAUNCH_PAGES_CAPABILITY = "launch_pages/1";
/** The host rolls up and pages quiet launched threads per launcher across local and linked remote machines
 * (projectPage initial crossMachineLaunchChildren). */
export const GOAT2_CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY = "launch_pages/2";
/** The host serves cursor-paged all-threads / per-machine listing across the fleet (projectPage list). */
export const GOAT2_FLEET_THREAD_PAGES_CAPABILITY = "fleet_thread_pages/1";

export interface FleetThreadListQuery {
  readonly nodeId?: string;
  readonly localOnly?: boolean;
  readonly status?: "all" | "needs_you" | "active" | "quiet";
  readonly query?: string;
  readonly sort?: "updated_at" | "created_at" | "settled";
  readonly limit?: number;
}

export interface FleetThreadListWindow {
  readonly request: Extract<ProjectCardRequest, { kind: "list" }>;
  readonly totalCount: number;
  readonly remaining: number;
  readonly omittedCount: number;
  readonly partial: boolean;
  readonly loading: boolean;
  readonly failed: boolean;
}

export interface ProjectPageState extends ProjectCardPage {
  readonly loading: boolean;
  readonly failed: boolean;
  readonly sort: string;
}

export interface ProjectPageAnswer {
  readonly cards: readonly ThreadCard[];
  readonly pages: readonly ProjectCardPage[];
}

type Read = (request: ProjectCardRequest) => Promise<ProjectPageAnswer>;
type Accept = (cards: readonly ThreadCard[], request: ProjectCardRequest) => void;
type SearchWindow = {
  readonly request: Extract<ProjectCardRequest, { kind: "search" }>;
  readonly remaining: number;
  readonly loading: boolean;
  readonly failed: boolean;
};
type Flight = { result: Promise<boolean>; changed: Set<string> };
type ListFlight = {
  readonly generation: number;
  readonly key: string;
  readonly changed: Set<string>;
  result: Promise<boolean>;
};

const sameScope = (a: ProjectCardPage, b: ProjectCardPage) =>
  a.nodeId === b.nodeId && a.projectId === b.projectId && a.parentThreadId === b.parentThreadId &&
  (a.subagents ?? false) === (b.subagents ?? false) && !a.archived === !b.archived;

const identity = (id: string, node?: string) => JSON.stringify([node, id]);

const sameEntries = (a: readonly ProjectPageState[], b: readonly ProjectPageState[]) =>
  a.length === b.length && a.every((page, index) => page === b[index]);

export class ProjectCardPager {
  /** Every page: project and search windows, launch pages (parentThreadId) and the archived threads' counts. */
  private all: readonly ProjectPageState[] = [];
  /** Project and search windows only: what every project reader saw before launch pages. */
  private pages: readonly ProjectPageState[] = [];
  /** Launch pages: the quiet launched threads each launcher holds back. */
  private launches: readonly ProjectPageState[] = [];
  /** Subagent pages (launch_pages/3): the finished subagents each parent's row stands for. */
  private subagents: readonly ProjectPageState[] = [];
  private readonly listeners = new Set<() => void>();
  private readonly flights = new Map<string, Flight>();
  private ready = false;
  private fleetListReady = false;
  private crossMachineLaunchReady = false;
  private searchKey = "";
  private searchWindow: SearchWindow | null = null;
  private listGeneration = 0;
  private listFlight: ListFlight | null = null;
  private listWindow: FleetThreadListWindow | null = null;

  /** The archived threads the host leaves out of the subscription. */
  readonly archived: ArchivedThreadPages;
  private readonly load: Read;
  private readonly accept: Accept;

  constructor(load: Read, accept: Accept) {
    this.load = load;
    this.accept = accept;
    this.archived = new ArchivedThreadPages(load, accept);
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  getSnapshot = () => this.pages;

  getLaunchSnapshot = () => this.launches;

  getSearchSnapshot = () => this.searchWindow;

  getListSnapshot = () => this.listWindow;

  private setSearch(window: SearchWindow | null) {
    if (this.searchWindow === window) return;
    this.searchWindow = window;
    for (const listener of this.listeners) listener();
  }

  private setList(window: FleetThreadListWindow | null) {
    if (this.listWindow === window) return;
    this.listWindow = window;
    for (const listener of this.listeners) listener();
  }

  /** Sent with project pages to a host that serves external jobs: it then leaves their quiet threads out of pages and counts. */
  foldJobs = false;

  get supported() { return this.ready; }

  get fleetListSupported() { return this.ready && this.fleetListReady; }

  setFleetListSupport(supported: boolean) {
    this.fleetListReady = supported;
    if (!supported && (this.listFlight !== null || this.listWindow !== null)) {
      this.clearList();
    }
  }

  get crossMachineLaunchSupported() { return this.ready && this.crossMachineLaunchReady; }

  setCrossMachineLaunchSupport(supported: boolean) {
    const prev = this.crossMachineLaunchSupported;
    this.crossMachineLaunchReady = supported;
    if (this.crossMachineLaunchSupported !== prev) {
      for (const listener of this.listeners) listener();
    }
  }

  /** Whether the host holds threads this client does not. One that folds external jobs never counts their threads in a page. */
  get partial() { return this.foldJobs || this.all.some(page => page.remaining > 0); }

  private publish(pages: readonly ProjectPageState[]) {
    if (!pages.length && !this.all.length) return;
    this.all = pages;
    // A launch page update keeps the project snapshot's identity, and the other way round. An archived count is no
    // project window: nothing in it can be paged with a project read.
    const projects = pages.filter(page => page.parentThreadId === undefined && !page.archived);
    const launches = pages.filter(page => page.parentThreadId !== undefined && !page.subagents);
    this.subagents = pages.filter(page => page.subagents);
    if (!sameEntries(projects, this.pages)) this.pages = projects;
    if (!sameEntries(launches, this.launches)) this.launches = launches;
    for (const listener of this.listeners) listener();
  }

  private idle() {
    this.flights.clear();
    this.searchKey = "";
    this.setSearch(null);
    this.listGeneration += 1;
    this.listFlight = null;
    this.setList(null);
    return this.all.map(page => page.loading ? { ...page, loading: false } : page);
  }

  disconnect() {
    this.ready = false;
    this.fleetListReady = false;
    this.crossMachineLaunchReady = false;
    this.archived.setSupport(false);
    this.publish(this.idle());
  }

  reset(nodeId?: string) {
    if (nodeId === undefined) {
      this.ready = false;
      this.fleetListReady = false;
      this.crossMachineLaunchReady = false;
      this.archived.setSupport(false);
    }
    const kept = this.idle().filter(page => nodeId !== undefined && page.nodeId !== nodeId);
    const recount = this.countsArchived(this.all, nodeId);
    this.publish(kept);
    // The host connection drops every page read on its way when a machine starts over.
    this.archived.interrupt();
    if (recount) this.archived.restart();
  }

  replace(pages: readonly ProjectCardPage[], nodeId?: string, sort = "updated_at") {
    const kept = this.idle().filter(page => nodeId !== undefined && page.nodeId !== nodeId);
    const recount = this.countsArchived(this.all, nodeId) || this.countsArchived(pages, nodeId);
    this.ready = true;
    this.publish([...kept, ...pages.map(page => ({ ...page, loading: false, failed: false, sort }))]);
    if (recount) this.archived.restart();
  }

  /** Whether the pages of this machine, or of every machine without one, count archived threads. The ones a list read
   * are then out of date. */
  private countsArchived(pages: readonly ProjectCardPage[], nodeId: string | undefined) {
    return pages.some(page => page.archived === true && (nodeId === undefined || page.nodeId === nodeId));
  }

  /** Merges pages the host sent on its own or with an answer (launch_pages/3), each by its scope. A read in flight
   * keeps its cursor until its answer is merged here too, and so does a failed one until the retry. */
  merge(pages: readonly ProjectCardPage[], answered = false) {
    if (!this.ready || !pages.length) return;
    const next = [...this.all];
    for (const page of pages) {
      const at = next.findIndex(entry => sameScope(entry, page));
      const old = next[at];
      const keepsCursor = !answered && old !== undefined && (old.loading || old.failed) && page.remaining > 0;
      const state: ProjectPageState = {
        ...page,
        before: keepsCursor ? old.before : page.before,
        loading: !answered && (old?.loading ?? false),
        failed: !answered && page.remaining > 0 && (old?.failed ?? false),
        sort: old?.sort ?? "updated_at",
      };
      if (at < 0) { if (page.remaining > 0) next.push(state); }
      else if (page.remaining > 0 || state.loading) next[at] = state;
      else next.splice(at, 1);
    }
    this.publish(next);
  }

  // A live removal, same-sequence read refresh, or promotion wins over an
  // overlapping index read. Keep this set only for the lifetime of that read.
  changed(id: string, nodeId?: string) {
    this.archived.changed(id, nodeId);
    if (!this.flights.size && this.listFlight === null) return;
    const key = identity(id, nodeId);
    for (const flight of this.flights.values()) flight.changed.add(key);
    this.listFlight?.changed.add(key);
  }

  private read(request: ProjectCardRequest, page?: ProjectPageState, sort?: string): Promise<boolean> {
    if (!this.ready) return Promise.resolve(false);
    const key = JSON.stringify(request);
    const pending = this.flights.get(key);
    if (pending) return pending.result;
    const update = (replacement: ProjectPageState) => {
      this.publish(this.all.map(entry => sameScope(entry, replacement) ? replacement : entry));
    };
    const flight: Flight = { changed: new Set(), result: Promise.resolve(false) };
    this.flights.set(key, flight);
    flight.result = (async () => {
      try {
        const answer = await this.load(request);
        if (this.flights.get(key) !== flight) return false;
        if (request.kind === "search" && key !== this.searchKey) return false;
        const next = page && answer.pages.find(entry => sameScope(entry, page));
        if (page && (!next || (next.remaining > 0 && (!next.before ||
          (page.sort === sort && next.before === page.before))))) throw new Error("Missing project page cursor");
        const cards = answer.cards.filter(card => !flight.changed.has(identity(card.id, card.machine?.nodeId)));
        this.accept(cards, request);
        if (request.kind === "search" && key === this.searchKey) {
          const tail = answer.pages[0];
          this.setSearch(tail?.before && tail.remaining > 0 ? {
            request: { ...request, before: tail.before }, remaining: tail.remaining, loading: false, failed: false,
          } : null);
        }
        if (next && this.flights.get(key) === flight) {
          update({ ...next, loading: false, failed: false, sort: sort ?? "updated_at" });
        }
        return true;
      } catch {
        // The page may have been merged since: only this read's own marks change.
        if (page && this.flights.get(key) === flight) {
          this.publish(this.all.map(entry => sameScope(entry, page) ? { ...entry, loading: false, failed: true } : entry));
        }
        return false;
      } finally {
        if (this.flights.get(key) === flight) this.flights.delete(key);
      }
    })();
    if (page && this.flights.get(key) === flight) update({ ...page, loading: true, failed: false });
    return flight.result;
  }

  next(scope: ProjectCardPage, sort?: string): Promise<boolean> {
    const page = this.pages.find(entry => sameScope(entry, scope));
    if (!page || page.remaining <= 0 || !this.ready || page.parentThreadId !== undefined) return Promise.resolve(false);
    const order = sort ?? page.sort;
    const request: ProjectCardRequest = {
      kind: "next", projectId: page.projectId, sort: order,
      ...(page.nodeId === undefined ? {} : { nodeId: page.nodeId }),
      before: order === page.sort ? page.before : null,
      ...(this.foldJobs ? { foldExternalJobs: true } : {}),
    };
    if (page.loading) return this.flights.get(JSON.stringify(request))?.result ?? Promise.resolve(false);
    return this.read(request, page, order);
  }

  /** The page counting the quiet threads one launcher started that the host has not sent yet (launch_pages/1), or
   * undefined when every one of them is here. A collapsed launch group shows its total from this without the cards. */
  launchPage(parentThreadId: string, nodeId?: string): ProjectPageState | undefined {
    return this.launches.find(page => page.parentThreadId === parentThreadId && page.nodeId === nodeId);
  }

  /** Loads up to LAUNCH_PAGE_STEP more of one launcher's quiet launched threads (newest update first). */
  nextChildren(parentThreadId: string, nodeId?: string): Promise<boolean> {
    const page = this.launchPage(parentThreadId, nodeId);
    if (!page || page.remaining <= 0 || !this.ready) return Promise.resolve(false);
    const request: ProjectCardRequest = {
      kind: "children", parentThreadId,
      ...(nodeId === undefined ? {} : { nodeId }),
      before: page.before,
    };
    if (page.loading) return this.flights.get(JSON.stringify(request))?.result ?? Promise.resolve(false);
    return this.read(request, page, page.sort);
  }

  /** The page counting one parent's finished subagents that the host has not sent (launch_pages/3). */
  subagentPage(parentThreadId: string, nodeId?: string): ProjectPageState | undefined {
    return this.subagents.find(page => page.parentThreadId === parentThreadId && page.nodeId === nodeId);
  }

  /** Loads every finished subagent of one parent. False when a read failed or the connection ended. */
  async loadSubagents(parentThreadId: string, nodeId?: string): Promise<boolean> {
    for (;;) {
      const page = this.subagentPage(parentThreadId, nodeId);
      if (!page || page.remaining <= 0) return true;
      if (!this.ready) return false;
      const request: ProjectCardRequest = {
        kind: "children", parentThreadId,
        ...(nodeId === undefined ? {} : { nodeId }),
        before: page.before, subagents: true,
      };
      if (!await this.read(request, page, page.sort)) return false;
      if (this.subagentPage(parentThreadId, nodeId)?.before === page.before) return false;
    }
  }

  /** Loads every unread thread held anywhere under one launcher and returns them; null when a read failed. */
  async loadUnread(parentThreadId: string, nodeId?: string): Promise<readonly ThreadCard[] | null> {
    const cards: ThreadCard[] = [];
    while (this.launchPage(parentThreadId, nodeId)?.unreadCount) {
      if (!this.ready) return null;
      const request: ProjectCardRequest = {
        kind: "children", parentThreadId,
        ...(nodeId === undefined ? {} : { nodeId }),
        before: null, unreadOnly: true,
      };
      try {
        const answer = await this.load(request);
        this.accept(answer.cards, request);
        this.merge(answer.pages);
        if (!answer.cards.length) break;
        cards.push(...answer.cards);
      } catch {
        return null;
      }
    }
    return cards;
  }

  search(query: string, scopes?: readonly ProjectCardScope[]): Promise<boolean> {
    const request: ProjectCardRequest = {
      kind: "search", query: query.trim(),
      ...(scopes ? { scopes: [...scopes] } : {}),
    };
    this.searchKey = JSON.stringify(request);
    this.setSearch(null);
    if (!request.query || !this.partial || scopes?.length === 0) return Promise.resolve(true);
    return this.read(request);
  }

  async moreSearchResults(): Promise<boolean> {
    const current = this.searchWindow;
    if (!current || current.loading || !this.ready) return false;
    const { request } = current;
    const key = JSON.stringify(request);
    this.searchKey = key;
    this.setSearch({ ...current, loading: true, failed: false });
    const ok = await this.read(request);
    if (!ok && key === this.searchKey) this.setSearch({ ...current, loading: false, failed: true });
    return ok;
  }

  private validateListPage(
    answer: ProjectPageAnswer,
    request: Extract<ProjectCardRequest, { kind: "list" }>,
  ): { readonly page: ProjectCardPage; readonly omittedCount: number } {
    if (answer.pages.length !== 1) {
      throw new Error("Expected exactly one fleet list page");
    }
    const tail = answer.pages[0];
    if (!tail || tail.projectId !== null || tail.parentThreadId !== undefined) {
      throw new Error("Invalid fleet list page scope");
    }
    if ((tail.nodeId ?? undefined) !== request.nodeId) {
      throw new Error("Mismatched fleet list page machine");
    }
    if (
      !Number.isInteger(tail.totalCount) ||
      !Number.isInteger(tail.remaining) ||
      tail.totalCount < 0 ||
      tail.remaining < 0 ||
      tail.remaining > tail.totalCount
    ) {
      throw new Error("Invalid fleet list page counts");
    }
    const omittedCount = tail.omittedCount ?? 0;
    if (!Number.isInteger(omittedCount) || omittedCount < 0) {
      throw new Error("Invalid fleet list omitted count");
    }
    if (tail.remaining > 0) {
      if (typeof tail.before !== "string" || tail.before.length === 0 || tail.before === request.before) {
        throw new Error("Missing or non-advancing fleet list cursor");
      }
      if (answer.cards.length === 0) {
        throw new Error("Empty nonterminal fleet list page");
      }
    } else if (tail.before !== null) {
      throw new Error("Unexpected fleet list cursor at end of window");
    }
    const maxCards = Math.min(Math.max(request.limit ?? 50, 1), 100);
    if (answer.cards.length > maxCards || answer.cards.length > tail.totalCount) {
      throw new Error("Fleet list card count exceeds page bounds");
    }
    const seen = new Set<string>();
    for (const card of answer.cards) {
      const cardNode = card.machine?.nodeId;
      if (request.nodeId !== undefined && cardNode !== request.nodeId) {
        throw new Error("Fleet list card machine mismatch");
      }
      if (request.nodeId === undefined && request.localOnly === true && cardNode !== undefined) {
        throw new Error("Remote card returned in local-only fleet list");
      }
      const key = identity(card.id, cardNode);
      if (seen.has(key)) {
        throw new Error("Duplicate card in fleet list page");
      }
      seen.add(key);
    }
    return { page: tail, omittedCount };
  }

  private runListFlight(
    request: Extract<ProjectCardRequest, { kind: "list" }>,
    loadingWindow: FleetThreadListWindow,
    failureWindow: FleetThreadListWindow,
  ): Promise<boolean> {
    if (!this.fleetListSupported) {
      return Promise.resolve(false);
    }
    const key = JSON.stringify(request);
    if (this.listFlight && this.listFlight.key === key) {
      return this.listFlight.result;
    }
    const generation = ++this.listGeneration;
    const flight: ListFlight = {
      generation,
      key,
      changed: new Set(),
      result: Promise.resolve(false),
    };
    this.listFlight = flight;
    this.setList(loadingWindow);
    flight.result = (async () => {
      try {
        const answer = await this.load(request);
        if (this.listGeneration !== generation || this.listFlight !== flight) {
          return false;
        }
        const { page: tail, omittedCount } = this.validateListPage(answer, request);
        const cards = answer.cards.filter(
          (card) => !flight.changed.has(identity(card.id, card.machine?.nodeId)),
        );
        this.accept(cards, request);
        if (this.listGeneration !== generation || this.listFlight !== flight) {
          return false;
        }
        const { before: _prev, ...base } = request;
        this.setList({
          request: tail.before && tail.remaining > 0 ? { ...base, before: tail.before } : base,
          totalCount: tail.totalCount,
          remaining: tail.remaining,
          omittedCount,
          partial: omittedCount > 0,
          loading: false,
          failed: false,
        });
        return true;
      } catch {
        if (this.listGeneration === generation && this.listFlight === flight) {
          this.setList(failureWindow);
        }
        return false;
      } finally {
        if (this.listFlight === flight) {
          this.listFlight = null;
        }
      }
    })();
    return flight.result;
  }

  /** Cursor-paged listing across all machines (or one machine / status / title filter) beyond the initial cap. */
  list(options: FleetThreadListQuery = {}): Promise<boolean> {
    const trimmed = options.query?.trim();
    const request: Extract<ProjectCardRequest, { kind: "list" }> = {
      kind: "list",
      ...(options.nodeId !== undefined ? { nodeId: options.nodeId } : {}),
      ...(options.localOnly === true ? { localOnly: true } : {}),
      ...(options.status !== undefined ? { status: options.status } : {}),
      ...(trimmed ? { query: trimmed } : {}),
      ...(options.sort !== undefined ? { sort: options.sort } : {}),
      ...(options.limit !== undefined ? { limit: options.limit } : {}),
    };
    if (!this.fleetListSupported) {
      this.clearList();
      return Promise.resolve(false);
    }
    const baseWindow: FleetThreadListWindow = {
      request,
      totalCount: 0,
      remaining: 0,
      omittedCount: 0,
      partial: false,
      loading: true,
      failed: false,
    };
    return this.runListFlight(request, baseWindow, { ...baseWindow, loading: false, failed: true });
  }

  /** Fetches the next page of the current `list()` query using its opaque keyset cursor. */
  moreListResults(): Promise<boolean> {
    const current = this.listWindow;
    if (
      !current ||
      current.loading ||
      !this.fleetListSupported ||
      current.remaining <= 0 ||
      !current.request.before
    ) {
      return Promise.resolve(false);
    }
    return this.runListFlight(
      current.request,
      { ...current, loading: true, failed: false },
      { ...current, loading: false, failed: true },
    );
  }

  clearList(): void {
    this.listGeneration += 1;
    this.listFlight = null;
    this.setList(null);
  }

  async lookup(threadIds: readonly string[], nodeId?: string): Promise<boolean> {
    const ids = [...new Set(threadIds)].sort();
    for (let offset = 0; offset < ids.length; offset += 20) {
      const ok = await this.read({
        kind: "lookup", threadIds: ids.slice(offset, offset + 20),
        ...(nodeId === undefined ? {} : { nodeId }),
      });
      if (!ok) return false;
    }
    return true;
  }
}
