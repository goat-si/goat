import type { HostClient } from "./client.ts";
import type { FleetUpdateCheckAnswer, FleetUpdateCheckInput, FleetUpdateCheckResult } from "./fleetUpdateRpc.ts";

const BACKOFF = [5_000, 15_000, 60_000] as const;
const PERIOD = 30 * 60_000;
const QUIET = 2_000;
const unavailable: FleetUpdateCheckAnswer = { ok: false, unsupported: false };
type AutoUpdateEntries = NonNullable<FleetUpdateCheckResult["autoUpdate"]>;
/** A per-host retry replaces the asked hosts and every host the answer reports (it always includes its own). */
function mergeAutoUpdate(previous: AutoUpdateEntries | undefined, fresh: AutoUpdateEntries, asked: readonly string[]): AutoUpdateEntries {
  const reported = new Set(fresh.map((entry) => entry.host));
  return [...(previous ?? []).filter((entry) => !asked.includes(entry.host) && !reported.has(entry.host)), ...fresh];
}

export interface FleetProbeSnapshot {
  readonly answer: FleetUpdateCheckAnswer | null;
  readonly latest: FleetUpdateCheckResult | null;
  readonly settled: FleetUpdateCheckResult | null;
  readonly checking: boolean;
  readonly stopped: boolean;
  readonly capability: "unknown" | "supported" | "unsupported";
  readonly displayedCount: number | null;
}
const EMPTY: FleetProbeSnapshot = { answer: null, latest: null, settled: null, checking: false, stopped: false, capability: "unknown", displayedCount: null };

/** One scheduler per host client, independent of how often the rail or dialog mounts. */
export class FleetUpdateProbe {
  private state = EMPTY;
  private listeners = new Set<() => void>();
  private timer: ReturnType<typeof setTimeout> | undefined;
  private inFlight: Promise<FleetUpdateCheckAnswer> | null = null;
  private inFlightInput: FleetUpdateCheckInput | null = null;
  private pending: Array<{ input: FleetUpdateCheckInput; resolve: (answer: FleetUpdateCheckAnswer) => void; promise: Promise<FleetUpdateCheckAnswer> }> = [];
  private generation = 0;
  private active = false;
  private connected: boolean;
  private sending: boolean;
  private quietUntil = 0;
  private retries = 0;
  private lastCheck = 0;

  private readonly client: HostClient;

  constructor(client: HostClient) {
    this.client = client;
    this.connected = client.getSnapshot().connection === "open";
    this.sending = client.outbox.list().some((entry) => entry.status === "sending");
    const lastSendEnd = client.getOutboxLastSendEnd();
    this.quietUntil = lastSendEnd ? lastSendEnd + QUIET : 0;
    client.outbox.subscribe(() => this.onOutbox());
    client.subscribeConnection(() => this.onConnection());
  }

  getSnapshot = () => this.state;
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  subscribeAuto = (listener: () => void) => {
    const unsubscribe = this.subscribe(listener);
    this.start();
    return unsubscribe;
  };
  subscribeView = (listener: () => void) => {
    const unsubscribe = this.subscribe(listener);
    this.start();
    return unsubscribe;
  };
  setDisplayedCount(count: number) { this.publish({ displayedCount: count }); }
  private publish(patch: Partial<FleetProbeSnapshot>) {
    this.state = { ...this.state, ...patch };
    for (const listener of this.listeners) listener();
  }
  start() {
    if (this.active) return;
    this.active = true;
    if (this.connected) void this.request();
  }
  private onConnection() {
    const open = this.client.getSnapshot().connection === "open";
    if (open === this.connected) return;
    this.connected = open;
    if (!open) {
      this.generation++;
      clearTimeout(this.timer);
      this.timer = undefined;
      this.inFlight = null;
      this.inFlightInput = null;
      for (const item of this.pending.splice(0)) item.resolve(unavailable);
      this.retries = 0;
      this.lastCheck = 0;
      this.state = { ...EMPTY, latest: this.state.latest, settled: this.state.settled, displayedCount: this.state.displayedCount,
        capability: this.state.latest && this.state.capability === "supported" ? "supported" : "unknown" };
      for (const listener of this.listeners) listener();
    } else if (this.active) void this.request();
  }
  private onOutbox() {
    const sending = this.client.outbox.list().some((entry) => entry.status === "sending");
    if (this.sending && !sending) this.quietUntil = Date.now() + QUIET;
    this.sending = sending;
    if (this.pending.length && !sending) this.drain();
  }
  private schedule(delay: number, retry: boolean) {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = undefined;
      if (!retry) this.retries = 0;
      void this.enqueue({}, retry);
    }, delay);
  }
  /** Explicit requests join an ordinary check; force/host checks queue behind it and keep their arguments. */
  request(input: FleetUpdateCheckInput = {}): Promise<FleetUpdateCheckAnswer> {
    this.active = true;
    this.retries = 0;
    return this.enqueue(input, false);
  }
  private enqueue(input: FleetUpdateCheckInput, retry: boolean): Promise<FleetUpdateCheckAnswer> {
    if (!this.connected) return Promise.resolve(unavailable);
    if (!input.force && !input.hosts && this.inFlight && !this.inFlightInput?.force && !this.inFlightInput?.hosts) return this.inFlight;
    const queued = this.pending.find((item) => !item.input.force && !item.input.hosts);
    if (!input.force && !input.hosts && queued) return queued.promise;
    if (!retry) { clearTimeout(this.timer); this.timer = undefined; }
    let resolve!: (answer: FleetUpdateCheckAnswer) => void;
    const promise = new Promise<FleetUpdateCheckAnswer>((done) => { resolve = done; });
    this.pending.push({ input, resolve, promise });
    this.drain(retry);
    return promise;
  }
  private drain(retry = false) {
    if (!this.connected || this.inFlight || !this.pending.length || this.sending) return;
    const wait = this.quietUntil - Date.now();
    if (wait > 0) {
      clearTimeout(this.timer);
      this.timer = setTimeout(() => { this.timer = undefined; this.drain(retry); }, wait);
      return;
    }
    const item = this.pending.shift();
    if (!item) return;
    const generation = this.generation;
    this.lastCheck = Date.now();
    this.publish({ checking: true, stopped: false });
    let flight: Promise<FleetUpdateCheckAnswer>;
    try {
      flight = this.client.fleetUpdateCheck(item.input).catch(() => unavailable);
    } catch {
      flight = Promise.resolve(unavailable);
    }
    this.inFlight = flight;
    this.inFlightInput = item.input;
    void flight.then((answer) => {
      item.resolve(answer);
      if (generation !== this.generation) return;
      this.inFlight = null;
      this.inFlightInput = null;
      const previous = this.state.latest ?? this.state.settled;
      const hosts = item.input.hosts;
      const merged: FleetUpdateCheckAnswer = answer.ok && hosts && previous ? { ok: true, value: {
        ...answer.value,
        appAndServers: [...previous.appAndServers.filter((entry) => !hosts.includes(entry.hostId)), ...answer.value.appAndServers],
        runtimes: [...previous.runtimes.filter((entry) => !hosts.includes(entry.hostId)), ...answer.value.runtimes],
        timedOutHosts: [...(previous.timedOutHosts ?? []).filter((host) => !hosts.includes(host)), ...(answer.value.timedOutHosts ?? [])],
        errors: [...(previous.errors ?? []).filter((entry) => !hosts.includes(entry.host)), ...(answer.value.errors ?? [])],
        ...(answer.value.autoUpdate ? { autoUpdate: mergeAutoUpdate(previous.autoUpdate, answer.value.autoUpdate, hosts) }
          : previous.autoUpdate ? { autoUpdate: previous.autoUpdate } : {}),
        checkingMore: previous.checkingMore || answer.value.checkingMore,
      } } : answer;
      const settled = merged.ok && !merged.value.checkingMore ? merged.value : this.state.settled;
      const latest = merged.ok ? merged.value : this.state.latest;
      this.publish({ answer: merged, latest, settled, checking: false, stopped: false,
        ...(merged.ok ? { displayedCount: null } : {}),
        capability: answer.ok ? "supported" : answer.unsupported ? "unsupported" : this.state.capability });
      if (this.pending.length) { this.drain(); return; }
      if ((answer.ok || !answer.unsupported) && latest?.checkingMore) {
        const delay = BACKOFF[Math.min(this.retries, BACKOFF.length - 1)] ?? 60_000;
        this.retries++;
        this.schedule(delay, true);
      } else if (answer.ok || !answer.unsupported) {
        this.schedule(Math.max(0, this.lastCheck + PERIOD - Date.now()), false);
      }
    });
  }
}

const probes = new WeakMap<HostClient, FleetUpdateProbe>();
export function fleetUpdateProbe(client: HostClient): FleetUpdateProbe {
  let probe = probes.get(client);
  if (!probe) { probe = new FleetUpdateProbe(client); probes.set(client, probe); }
  return probe;
}
