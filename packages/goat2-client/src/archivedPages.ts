// Archived threads on demand (archived_pages/1, crates/goat2-contracts project_cards.rs): a host that serves it leaves
// archived threads out of the cards subscription, and a list that shows them reads them in pages. Each list has a window
// of its own, because the sidebar and Settings can show different searches at the same time.
import type { ProjectCardPage, ProjectCardRequest, ProjectCardScope, ThreadCard } from "@goat2/contracts-rs";
import type { ProjectPageAnswer } from "./projectPages.ts";

/** What a host that serves it advertises. The first subscription asks for it before that is known (hostClient/connection.ts). */
export const GOAT2_ARCHIVED_PAGES_CAPABILITY = "archived_pages/1";
/** Threads one page asks for. */
export const ARCHIVED_PAGE_STEP = 50;
/** Most project scopes one read may name (ProjectCardScope in the contract). */
const MAX_SCOPES = 200;

type ArchivedRequest = Extract<ProjectCardRequest, { kind: "archived" }>;

export interface ArchivedThreadsQuery {
  /** Part of a title, any case. */
  readonly query?: string | undefined;
  /** Newest archive first (the default), or newest thread first. */
  readonly sort?: "archived_at" | "created_at" | undefined;
  /** Only these projects. An empty list matches nothing. */
  readonly scopes?: readonly ProjectCardScope[] | undefined;
}

export interface ArchivedThreadsState {
  /** False: the host does not page archived threads, so every archived card it has is already in the card list. */
  readonly supported: boolean;
  readonly loading: boolean;
  readonly failed: boolean;
  /** Matching threads after the last page read. */
  readonly remaining: number;
  /** Cards the host itself does not hold, because a linked machine has more than it sends. */
  readonly omittedCount: number;
  /** Cards the pages brought, by archivedCardKey. */
  readonly loaded: ReadonlySet<string>;
}

const NONE: ReadonlySet<string> = new Set();
const UNSUPPORTED: ArchivedThreadsState = {
  supported: false, loading: false, failed: false, remaining: 0, omittedCount: 0, loaded: NONE,
};

export const archivedCardKey = (id: string, nodeId?: string) => JSON.stringify([nodeId, id]);
/** A thread row as a card or a list's own shape names it. */
interface ArchivedRow {
  readonly id: string;
  readonly machine?: { readonly nodeId: string } | null | undefined;
  readonly sideChatOf?: string | null | undefined;
  readonly parent?: object | null | undefined;
}
const keyOf = (card: ArchivedRow) => archivedCardKey(card.id, card.machine?.nodeId);

/** Matching threads the list does not have yet. A thread opened from a link can already be in the list although no page
 * reached it: such rows sort after the last row a page brought, and are not counted twice. The host does not count side
 * chats and subagents, so a list that shows them does not count them here either. */
export function unseenArchived(state: ArchivedThreadsState, list: readonly ArchivedRow[]): number {
  if (state.remaining === 0) return 0;
  const rows = list.filter((row) => !row.sideChatOf && !row.parent);
  let beyond = 0;
  for (let index = rows.length - 1; index >= 0; index -= 1) {
    const row = rows[index];
    if (!row || state.loaded.has(keyOf(row))) break;
    beyond += 1;
  }
  return Math.max(0, state.remaining - (beyond === rows.length ? 0 : beyond));
}

function pageOf(answer: ProjectPageAnswer, before: string | undefined): ProjectCardPage {
  const [page, extra] = answer.pages;
  if (!page || extra || page.archived !== true) throw new Error("Expected one page of archived threads");
  if (page.remaining > 0 && (!page.before || page.before === before)) throw new Error("Missing archived threads cursor");
  return page;
}

interface Flight {
  /** Cards that changed live while the page was on its way: the live version wins. */
  readonly changed: Set<string>;
  /** The host's answer started over while this read ran: read again when it ends. */
  again: boolean;
}

/** One list's archived threads. It reads its first page when it gets its first listener. */
export class ArchivedThreadsWindow {
  private state: ArchivedThreadsState = UNSUPPORTED;
  private readonly listeners = new Set<() => void>();
  private flight: Flight | null = null;
  private before: string | undefined;
  private pages = 0;
  /** The owner's epoch these pages belong to. */
  private epoch = -1;
  private readonly owner: ArchivedThreadPages;
  private readonly request: ArchivedRequest | null;

  constructor(owner: ArchivedThreadPages, query: ArchivedThreadsQuery) {
    this.owner = owner;
    const text = query.query?.trim();
    // More projects than one read may name: read all of them, the list filters its own rows.
    const scopes = query.scopes && query.scopes.length <= MAX_SCOPES ? query.scopes : undefined;
    this.request = query.scopes?.length === 0 ? null : {
      kind: "archived",
      limit: ARCHIVED_PAGE_STEP,
      ...(text ? { query: text } : {}),
      ...(query.sort ? { sort: query.sort } : {}),
      ...(scopes ? { scopes: [...scopes] } : {}),
    };
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    if (this.listeners.size === 1) {
      this.owner.attach(this);
      this.sync();
    }
    return () => {
      this.listeners.delete(listener);
      if (this.listeners.size > 0) return;
      this.owner.detach(this);
      if (!this.flight) return;
      this.flight = null;
      this.epoch = -1;
    };
  };

  getSnapshot = () => this.state;

  private publish(state: ArchivedThreadsState) {
    if (state === this.state) return;
    this.state = state;
    for (const listener of [...this.listeners]) listener();
  }

  /** Follows the owner: reads from the top when the host's answer started over. */
  sync() {
    if (!this.owner.supported) {
      this.flight = null;
      this.epoch = -1;
      this.publish(this.state.supported ? UNSUPPORTED : this.state);
      return;
    }
    if (this.epoch === this.owner.epoch) return;
    if (this.flight) {
      this.flight.again = true;
      return;
    }
    // As many pages as the person had open.
    const wanted = Math.max(1, this.pages);
    this.epoch = this.owner.epoch;
    this.pages = 0;
    this.before = undefined;
    void this.read(wanted);
  }

  /** The next page, or the page that failed. */
  more = (): Promise<void> => {
    const { supported, loading, failed, remaining } = this.state;
    if (!supported || loading || (!failed && remaining === 0)) return Promise.resolve();
    return this.read(this.pages + 1);
  };

  changed(key: string) {
    this.flight?.changed.add(key);
  }

  /** The read on its way was dropped, so it is no failure: it starts again. */
  interrupt() {
    if (!this.flight) return;
    this.flight.again = true;
    this.epoch = -1;
  }

  private async read(wanted: number): Promise<void> {
    if (!this.request) {
      this.publish({ ...UNSUPPORTED, supported: true });
      return;
    }
    const flight: Flight = { changed: new Set(), again: false };
    this.flight = flight;
    this.publish({ ...this.state, supported: true, loading: true, failed: false });
    let failed = false;
    try {
      let left = 1;
      while (left > 0 && this.pages < wanted && !flight.again) {
        flight.changed.clear();
        const request = this.before === undefined ? this.request : { ...this.request, before: this.before };
        const answer = await this.owner.load(request);
        if (this.flight !== flight) return;
        if (flight.again) break;
        const page = pageOf(answer, this.before);
        this.owner.accept(answer.cards.filter((card) => !flight.changed.has(keyOf(card))), request);
        const loaded = new Set(this.pages === 0 ? NONE : this.state.loaded);
        for (const card of answer.cards) loaded.add(keyOf(card));
        this.pages += 1;
        this.before = page.before ?? undefined;
        left = page.remaining;
        this.state = { ...this.state, loaded, remaining: page.remaining, omittedCount: page.omittedCount ?? 0 };
      }
    } catch {
      failed = true;
    }
    if (this.flight !== flight) return;
    this.flight = null;
    if (flight.again) {
      this.pages = Math.max(this.pages, wanted);
      this.sync();
      return;
    }
    this.publish({ ...this.state, loading: false, failed });
  }
}

/** The archived threads of one host connection, read by any number of windows. */
export class ArchivedThreadPages {
  /** Grows each time the host's answer starts over, because the client then dropped the cards pages brought. */
  epoch = 0;
  private on = false;
  private readonly windows = new Set<ArchivedThreadsWindow>();
  readonly load: (request: ProjectCardRequest) => Promise<ProjectPageAnswer>;
  readonly accept: (cards: readonly ThreadCard[], request: ProjectCardRequest) => void;

  constructor(load: ArchivedThreadPages["load"], accept: ArchivedThreadPages["accept"]) {
    this.load = load;
    this.accept = accept;
  }

  /** This connection's cards subscription leaves archived threads to pages. */
  get supported() { return this.on; }

  setSupport(on: boolean) {
    if (on === this.on) return;
    this.on = on;
    this.restart();
  }

  restart() {
    this.epoch += 1;
    for (const window of [...this.windows]) window.sync();
  }

  interrupt() {
    for (const window of this.windows) window.interrupt();
  }

  open(query: ArchivedThreadsQuery = {}): ArchivedThreadsWindow {
    return new ArchivedThreadsWindow(this, query);
  }

  attach(window: ArchivedThreadsWindow) { this.windows.add(window); }

  detach(window: ArchivedThreadsWindow) { this.windows.delete(window); }

  changed(id: string, nodeId?: string) {
    if (this.windows.size === 0) return;
    const key = archivedCardKey(id, nodeId);
    for (const window of this.windows) window.changed(key);
  }
}
