// How the pages of apps hear of changes of their storage and of the calls of agents: a request that the host holds until it
// has news (Track A-Core's long poll). While it is held, the host counts the page as open. All pages of a window wait in
// one request, because a browser keeps only six connections to one address, and a storage call needs one too.
import { readHostAppToolCall } from "./toolRelay.ts";
import type { AppToolCallEvent, KvChangedEvent } from "./types.ts";

function readKvChangedEvent(raw: unknown): KvChangedEvent | null {
  if (!raw || typeof raw !== "object") return null;
  const ev = raw as Record<string, unknown>;
  if (ev.type !== "kv_changed" && ev.event !== "kv_changed") return null;
  if (typeof ev.key !== "string" || typeof ev.rev !== "number") return null;
  const op = ev.op === "delete" ? "delete" : "set";
  const source = typeof ev.source === "string" ? ev.source : "host";
  return { key: ev.key, rev: ev.rev, op, source };
}

/** The host ends a session when it starts again, after an hour, and when the app changes. Only the last one ends the page. */
export const isSessionLost = (code: unknown) => code === "forbidden" || code === "stale_frame";

/** What lets this window speak to the host for one page. */
export interface FrameSession {
  readonly bridgeHandle: string;
  readonly frameGeneration: number;
}

export interface EventsListener extends FrameSession {
  /** Asks for a new session after the host refused this one. Null: the page has ended. It fails while nobody can tell. */
  readonly renew?: ((unknown: FrameSession) => Promise<FrameSession | null>) | undefined;
  /** The host ended the page, and nothing more is heard. */
  readonly onEnd?: (() => void) | undefined;
  readonly onKvChanged: (ev: KvChangedEvent) => void;
  readonly onAppToolCall: (call: AppToolCallEvent) => void;
}

export interface EventsHost {
  readonly base: string;
  readonly token: string | null;
  readonly fetcher: typeof fetch;
  readonly retryDelayMs?: number | undefined;
}

/** The host gives a call up after 15 seconds. Until then it hands out every call that the window does not name. */
const CALL_KNOWN_MS = 60_000;

interface Waiting {
  readonly listener: EventsListener;
  session: FrameSession;
  since: number;
  /** The calls this page was given, so that one comes only once, also when an answer of the host got lost. */
  readonly calls: Set<string>;
  isRenewing: boolean;
}

interface News { readonly code?: unknown; readonly seq?: unknown; readonly events?: unknown }

class EventsFeed {
  private readonly waiting = new Set<Waiting>();
  private held: AbortController | null = null;
  private isRunning = false;
  private readonly host: EventsHost;
  private readonly together: boolean;

  constructor(host: EventsHost, together: boolean) {
    this.host = host;
    this.together = together;
  }

  add(listener: EventsListener): () => void {
    const one: Waiting = { listener, session: listener, since: 0, calls: new Set(), isRenewing: false };
    this.waiting.add(one);
    this.again();
    return () => {
      if (this.waiting.delete(one)) this.again();
    };
  }

  /** Asks again for the pages there are now. */
  private again(): void {
    this.held?.abort();
    if (!this.isRunning) void this.run();
  }

  private async run(): Promise<void> {
    this.isRunning = true;
    for (let asked = this.ready(); asked.length > 0; asked = this.ready()) {
      const held = (this.held = new AbortController());
      const news = await this.ask(asked, held.signal).catch(() => null);
      if (held.signal.aborted) continue;
      if (news) for (const [page, said] of news) this.deliver(page, said);
      else await this.pause(held.signal);
    }
    this.isRunning = false;
  }

  private ready(): Waiting[] {
    return [...this.waiting].filter((page) => !page.isRenewing);
  }

  private pause(signal: AbortSignal): Promise<void> {
    return new Promise((resolve) => {
      const timer = setTimeout(resolve, this.host.retryDelayMs ?? 750);
      signal.addEventListener("abort", () => { clearTimeout(timer); resolve(); }, { once: true });
    });
  }

  /** What the host has for each page. Null: it gave no answer that can be read. */
  private async ask(asked: readonly Waiting[], signal: AbortSignal): Promise<ReadonlyArray<readonly [Waiting, News]> | null> {
    const post = (path: string, bearer: string, body: unknown) => this.host.fetcher(this.host.base + path, {
      method: "POST", headers: { "content-type": "application/json", authorization: "Bearer " + bearer },
      body: JSON.stringify(body), credentials: "omit", cache: "no-store", signal,
    });
    if (this.together) {
      const pages = asked.map(({ session, since, calls }) => ({ ...session, since, calls: [...calls] }));
      const response = await post("/api/apps/rpc/events", this.host.token ?? "", { pages });
      const json = (await response.json()) as { readonly pages?: ReadonlyArray<News & { readonly page: number }> };
      if (!response.ok || !Array.isArray(json.pages)) return null;
      return json.pages.flatMap((said) => {
        const page = asked[said.page];
        return page ? [[page, said] as const] : [];
      });
    }
    const [page] = asked;
    if (!page) return null;
    const response = await post("/api/artifacts/storage/events", page.session.bridgeHandle, { frameGeneration: page.session.frameGeneration, since: page.since });
    const json = (await response.json().catch(() => null)) as (News & { readonly value?: News }) | null;
    if ([401, 403, 404].includes(response.status)) return [[page, { code: json?.code ?? "refused" }]];
    return response.ok && json ? [[page, json.value ?? json]] : null;
  }

  private deliver(page: Waiting, said: News): void {
    if (!this.waiting.has(page)) return;
    if (said.code !== undefined) return this.refused(page, said.code);
    if (typeof said.seq === "number" && Number.isFinite(said.seq)) page.since = said.seq;
    for (const event of Array.isArray(said.events) ? said.events : []) {
      const kv = readKvChangedEvent(event);
      if (kv) page.listener.onKvChanged(kv);
      const call = kv ? null : readHostAppToolCall(event);
      if (!call || page.calls.has(call.callId)) continue;
      page.calls.add(call.callId);
      setTimeout(() => page.calls.delete(call.callId), CALL_KNOWN_MS);
      page.listener.onAppToolCall(call);
    }
  }

  /** A page whose session is lost waits again with a new one. The others do not wait for it. */
  private refused(page: Waiting, code: unknown): void {
    const { renew, onEnd } = page.listener;
    const end = () => { if (this.waiting.delete(page)) onEnd?.(); };
    if (!isSessionLost(code) || !renew) return end();
    page.isRenewing = true;
    const asked = () => {
      void renew(page.session).then((next) => {
        if (!next) return end();
        page.session = next;
        page.since = 0;
        page.isRenewing = false;
        if (this.waiting.has(page)) this.again();
      }, () => { if (this.waiting.has(page)) setTimeout(asked, this.host.retryDelayMs ?? 750); });
    };
    asked();
  }
}

const feeds = new Map<string, EventsFeed>();

/**
 * Waits for the events of one page until the returned stop runs. `together`: the host holds one request for all pages.
 * An older one has to be asked for each.
 */
export function listenForAppEvents(host: EventsHost, together: boolean, listener: EventsListener): () => void {
  const key = host.base + "\0" + host.token;
  const feed = (together ? feeds.get(key) : undefined) ?? new EventsFeed(host, together);
  if (together) feeds.set(key, feed);
  return feed.add(listener);
}
