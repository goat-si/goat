// React access to the HostClient (useSyncExternalStore). Host choice: preload `window.goat2Host` or
// `?host=&token=` → real host; `?fake=<scene>` → fake host (verification); otherwise, only in the browser
// prototype, the fake host in demo mode with a visible "Demo" tag.
import { createContext, useContext, useEffect, useMemo, useRef, useSyncExternalStore, type ReactNode } from "react";
import { HostClient, localStorageCache, type HostSnapshot } from "./client.ts";
import { localStorageOutbox, memoryStorage } from "./outbox.ts";
import { OfflineTransport, WebSocketTransport } from "./transport.ts";
import { FakeHost } from "./fakeHost.ts";
import { FakeProviders, demoProviderEntries, firstRunProviderEntries } from "./fakeProviders.ts";
import { DEMO_NOW, demoWorld, withInterruptedRun, withPlanAndCompaction, withQueue } from "./demoWorld.ts";
import { deriveThread, type DerivedThread, type ThreadView } from "./store.ts";

export interface Goat2HostConfig { wsUrl: string | null; token: string; build?: { commit: string; branch: string; builtAt: string; dirty?: boolean } }
declare global { interface Window { goat2Host?: Goat2HostConfig } }

export interface HostContextValue { client: HostClient; now: () => Date; desktop: boolean; build: Goat2HostConfig["build"] | null }
const Ctx = createContext<HostContextValue | null>(null);

export function createHostFromLocation(loc: Location = window.location): HostContextValue {
  const params = new URLSearchParams(loc.search);
  const injected = window.goat2Host;
  const hostParam = params.get("host");
  if (injected && !injected.wsUrl) {
    // Desktop before the host printed its start line: the shell reloads the window once it has a URL.
    const client = new HostClient(new OfflineTransport(), { outbox: localStorageOutbox(), cache: localStorageCache(), demo: null });
    return { client, now: () => new Date(), desktop: true, build: injected.build ?? null };
  }
  if (injected || hostParam) {
    const url = injected?.wsUrl ?? hostParam!;
    const token = injected?.token ?? params.get("token") ?? "";
    const client = new HostClient(new WebSocketTransport(url, token), { outbox: localStorageOutbox(), cache: localStorageCache(), demo: null });
    return { client, now: () => new Date(), desktop: injected !== undefined, build: injected?.build ?? null };
  }
  const fakeScene = params.get("fake");
  if (fakeScene === null && import.meta.env.VITE_GOAT2_MODE !== "prototype") {
    // No host configured (e.g. a desktop build whose preload failed): show the real disconnected
    // state with whatever the last session cached. Never a fake host here.
    const client = new HostClient(new OfflineTransport(), { outbox: localStorageOutbox(), cache: localStorageCache(), demo: null });
    return { client, now: () => new Date(), desktop: false, build: null };
  }
  const scene = fakeScene ?? "demo";
  const world = scene === "1OXX-1" ? withQueue(demoWorld()) : scene === "v1-rows" ? withPlanAndCompaction(demoWorld()) : scene === "v1-interrupted" ? withInterruptedRun(demoWorld()) : demoWorld();
  // Scenes freeze the boards' clock so times read as on the boards; the prototype demo keeps real time.
  const frozen = fakeScene !== null;
  // Providers of Paper board 1PBB-2 (fakeProviders.ts); demo flows only, never a real provider.
  const nowIso = () => (frozen ? DEMO_NOW : new Date()).toISOString();
  world.providers = new FakeProviders(scene === "2LEV-2" ? firstRunProviderEntries(nowIso()) : demoProviderEntries(nowIso()), undefined, { now: nowIso });
  if (frozen && typeof window !== "undefined") (window as unknown as { __goat2FakeProviders?: FakeProviders }).__goat2FakeProviders = world.providers; // tests finish demo sign-ins
  const latency = Number(params.get("latency") ?? 0) || 0; // verification only: slow host replies
  const fake = new FakeHost(world, { connect: scene === "12P-1" || scene === "1N65-1" ? "never" : "open", latency, now: () => (frozen ? DEMO_NOW : new Date()).toISOString() });
  if (frozen && typeof window !== "undefined") (window as unknown as { __goat2Fake?: FakeHost }).__goat2Fake = fake; // tests count frames
  // 12P-1 is a cold start: the host is not up yet, the UI draws the last session's cache.
  const cache = scene === "12P-1" || scene === "1N65-1" ? {
    load: () => ({ cards: Object.fromEntries(Object.values(world.threads).map((t) => [t.card.id, t.card])), bots: Object.fromEntries(world.bots.map((b) => [b.botId, b])), lines: scene === "12P-1" ? { "t-reviewer": world.threads["t-reviewer"]!.lines } : {} }),
    save: () => {},
  } : null;
  const client = new HostClient(fake, { outbox: frozen ? memoryStorage() : localStorageOutbox("goat2.demo.outbox.v1"), cache, demo: scene });
  return { client, now: frozen ? () => DEMO_NOW : () => new Date(), desktop: false, build: null };
}

export function HostProvider({ value, children }: { value: HostContextValue; children: ReactNode }) {
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useHostContext(): HostContextValue {
  const v = useContext(Ctx);
  if (!v) throw new Error("HostProvider missing");
  return v;
}
/** The whole snapshot: re-renders on every host change. Prefer useHostSelector. */
export function useHost(): HostSnapshot {
  const { client } = useHostContext();
  return useSyncExternalStore(client.subscribe, client.getSnapshot);
}

/** One level deep equality: same keys with identical values (arrays compared item by item). */
export function shallowEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const ka = Object.keys(a), kb = Object.keys(b);
  if (ka.length !== kb.length) return false;
  for (const k of ka) if (!Object.is((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k])) return false;
  return true;
}

/**
 * A slice of the host snapshot: the component re-renders only when the slice changes (shallow compare by default).
 * The client already wakes listeners at most once per animation frame.
 */
export function useHostSelector<T>(select: (s: HostSnapshot) => T, equal: (a: T, b: T) => boolean = shallowEqual): T {
  const { client } = useHostContext();
  const last = useRef<{ snap: HostSnapshot; value: T } | null>(null);
  const read = () => {
    const snap = client.getSnapshot();
    const prev = last.current;
    if (prev && prev.snap === snap) return prev.value;
    const value = select(snap);
    if (prev && equal(prev.value, value)) { last.current = { snap, value: prev.value }; return prev.value; }
    last.current = { snap, value };
    return value;
  };
  return useSyncExternalStore(client.subscribe, read);
}
export function useClient(): HostClient { return useHostContext().client; }

/** Subscribe to a thread while mounted; returns its derived view. */
export function useThread(threadId: string | null): DerivedThread & { caughtUp: boolean; hasOlder: boolean } {
  const { client } = useHostContext();
  useEffect(() => (threadId ? client.watchThread(threadId) : undefined), [client, threadId]);
  const view = useThreadView(threadId);
  const derived = useMemo(() => deriveThread(view), [view]);
  return { ...derived, caughtUp: view?.caughtUp ?? false, hasOlder: view?.hasOlder ?? false };
}

/** The raw view of a thread (log lines, streaming text) for the v1 timeline; subscribe with useThread. */
export function useThreadView(threadId: string | null): ThreadView | undefined {
  // Only this thread's changes re-render (the store replaces a thread's view only when that thread changes).
  return useHostSelector((s) => (threadId ? s.state.threads[threadId] : undefined), Object.is);
}
