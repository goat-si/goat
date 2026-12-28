import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { Env } from "../src/limits.ts";
import { STATE_KEY, type StandbyState } from "../src/standbyGate.ts";

const NODE_ID = "a".repeat(26);
const MINUTE = 60_000;
const START = Date.UTC(2027, 0, 15, 12);
const RELAY_PATHS = [`/v1/node/${NODE_ID}`, `/v1/client/${NODE_ID}`, `/v2/tunnel/${NODE_ID}`];
const PRIMARY = "https://primary.example.invalid/healthz";

/** A fresh Worker isolate with counted bindings, and a primary whose health the test sets. */
async function isolate(vars: Partial<Env> = {}, options: { kv?: boolean } = {}) {
  vi.resetModules();
  const worker = (await import("../src/worker.ts")).default;
  const store = new Map<string, string>();
  const calls = { room: 0, kvReads: 0 };
  let kvDown = false;
  let hold: Promise<void> | null = null;
  const kv = {
    get: async (key: string) => {
      calls.kvReads++;
      if (kvDown) throw new Error("KV unavailable");
      if (hold) await hold;
      return store.get(key) ?? null;
    },
    put: async (key: string, value: string) => void store.set(key, value),
  };
  const env = {
    ROOM: {
      idFromName: (name: string) => {
        calls.room++;
        return name;
      },
      get: () => {
        calls.room++;
        return { fetch: async () => (calls.room++, new Response("room")) };
      },
    },
    ...(options.kv === false ? {} : { STANDBY_STATE: kv }),
    ...vars,
  } as unknown as Env;
  const state = () => {
    const raw = store.get(STATE_KEY);
    return raw === undefined ? null : (JSON.parse(raw) as StandbyState);
  };
  return {
    calls,
    store,
    state,
    failKv: (down: boolean) => (kvDown = down),
    holdKv: (until: Promise<void> | null) => (hold = until),
    request: (path: string) =>
      worker.fetch(
        new Request(`https://relay.example${path}`, { headers: { upgrade: "websocket" } }) as never,
        env,
      ),
    tick: () => worker.scheduled({} as ScheduledController, env),
  };
}
type Isolate = Awaited<ReturnType<typeof isolate>>;

const STANDBY = { STANDBY_GATE_ENABLED: "true", PRIMARY_HEALTHZ_URL: PRIMARY };

const OPEN: StandbyState = {
  checkedAtMs: START,
  primaryHealthy: false,
  consecutiveFailures: 2,
  gateOpen: true,
  gateClosedAtMs: null,
  outageActiveMinutes: 0,
  monthKey: "2027-01",
  estimatedGbSecondsUsed: 0,
  budgetTripped: false,
};

let primary: () => Promise<Response>;
const up = async () => new Response("ok");
const down = async () => new Response("bad gateway", { status: 502 });
let probes: Array<{ url: string; init: RequestInit | undefined }>;

beforeEach(() => {
  vi.useFakeTimers({ now: START });
  primary = up;
  probes = [];
  vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
    probes.push({ url, init });
    return primary();
  });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

async function minutes(relay: Isolate, count: number) {
  for (let i = 0; i < count; i++) {
    vi.setSystemTime(Date.now() + MINUTE);
    await relay.tick();
  }
}

async function expectRefused(relay: Isolate, reason: string) {
  const before = relay.calls.room;
  for (const path of RELAY_PATHS) {
    const response = await relay.request(path);
    expect(response.status, path).toBe(503);
    expect(response.headers.get("content-type")).toBe("application/json");
    expect(response.headers.get("cache-control")).toBe("no-store");
    expect(response.headers.get("retry-after")).toBe("30");
    expect(await response.json()).toEqual({ error: "standby_inactive", reason });
  }
  expect(relay.calls.room).toBe(before);
}

async function expectServed(relay: Isolate) {
  expect(await (await relay.request(RELAY_PATHS[0]!)).text()).toBe("room");
  expect(await (await relay.request(RELAY_PATHS[1]!)).text()).toBe("room");
}

describe("standby gate: refuses with 503 and no Durable Object call", () => {
  it.each<[string, string | null, string]>([
    ["no state", null, "state_missing"],
    ["text that is not JSON", "{", "state_malformed"],
    ["JSON null", "null", "state_malformed"],
    ["a state without its fields", JSON.stringify({ gateOpen: true }), "state_malformed"],
    [
      "a field of the wrong type",
      JSON.stringify({ ...OPEN, estimatedGbSecondsUsed: "0" }),
      "state_malformed",
    ],
    [
      "a state older than three minutes",
      JSON.stringify({ ...OPEN, checkedAtMs: START - 3 * MINUTE - 1 }),
      "state_stale",
    ],
    [
      "a state from the future",
      JSON.stringify({ ...OPEN, checkedAtMs: START + 2 * MINUTE }),
      "state_stale",
    ],
    [
      "a healthy primary, even with the gate marked open",
      JSON.stringify({ ...OPEN, primaryHealthy: true }),
      "primary_healthy",
    ],
    [
      "one failed probe",
      JSON.stringify({ ...OPEN, consecutiveFailures: 1, gateOpen: false, gateClosedAtMs: START }),
      "primary_failure_unconfirmed",
    ],
    [
      "a tripped budget, even with the gate marked open",
      JSON.stringify({ ...OPEN, budgetTripped: true }),
      "outage_budget_reached",
    ],
    [
      "usage at the cap that is not marked tripped yet",
      JSON.stringify({ ...OPEN, estimatedGbSecondsUsed: 300_000 }),
      "outage_budget_reached",
    ],
  ])("%s", async (_name, stored, reason) => {
    const relay = await isolate(STANDBY);
    if (stored !== null) relay.store.set(STATE_KEY, stored);
    await expectRefused(relay, reason);
  });

  it("KV that cannot be read, or is not bound", async () => {
    const failing = await isolate(STANDBY);
    failing.store.set(STATE_KEY, JSON.stringify(OPEN));
    failing.failKv(true);
    await expectRefused(failing, "state_unavailable");
    await expectRefused(await isolate(STANDBY, { kv: false }), "state_unavailable");
  });

  it("leaves /healthz and paths outside the relay routes alone, without reading KV", async () => {
    const relay = await isolate(STANDBY);
    const health = await relay.request("/healthz");
    expect(await health.json()).toEqual({ ok: true, version: "pen-relay/1.0" });
    expect((await relay.request("/install.sh")).status).toBe(404);
    expect(relay.calls).toEqual({ room: 0, kvReads: 0 });
  });
});

describe("standby gate: when it applies", () => {
  it.each<[string, Partial<Env>]>([
    ["nothing is configured", {}],
    ["STANDBY_GATE_ENABLED is false", { STANDBY_GATE_ENABLED: "false", PRIMARY_HEALTHZ_URL: PRIMARY }],
    ["STANDBY_GATE_ENABLED is the JSON value false", { STANDBY_GATE_ENABLED: false, PRIMARY_HEALTHZ_URL: PRIMARY }],
  ])("not when %s: requests go to the Room and cron does nothing", async (_name, vars) => {
    const relay = await isolate(vars, { kv: "STANDBY_GATE_ENABLED" in vars });
    await expectServed(relay);
    await relay.tick();
    expect(relay.calls.kvReads).toBe(0);
    expect(probes).toEqual([]);
  });

  it.each<[string, Partial<Env>]>([
    ["is the JSON value true", { STANDBY_GATE_ENABLED: true }],
    ["is unset while a primary and KV are configured", { PRIMARY_HEALTHZ_URL: PRIMARY }],
    ["is unset while only KV is configured", {}],
    ["holds a value that is neither true nor false", { STANDBY_GATE_ENABLED: "yes" }],
  ])("when STANDBY_GATE_ENABLED %s", async (_name, vars) => {
    await expectRefused(await isolate(vars), "state_missing");
  });

  it("when only the primary is configured and the KV binding was forgotten", async () => {
    await expectRefused(
      await isolate({ PRIMARY_HEALTHZ_URL: PRIMARY }, { kv: false }),
      "state_unavailable",
    );
  });
});

describe("standby gate: cron probe", () => {
  it("opens after two failed probes in a row and closes on the first healthy one", async () => {
    const relay = await isolate(STANDBY);
    await minutes(relay, 1);
    await expectRefused(relay, "primary_healthy");
    primary = down;
    await minutes(relay, 1);
    await expectRefused(relay, "primary_failure_unconfirmed");
    await minutes(relay, 1);
    expect(relay.state()).toMatchObject({ primaryHealthy: false, consecutiveFailures: 2, gateOpen: true });
    await expectServed(relay);
    primary = up;
    await minutes(relay, 1);
    expect(relay.state()).toMatchObject({ primaryHealthy: true, consecutiveFailures: 0, gateOpen: false });
    await expectRefused(relay, "primary_healthy");
  });

  // The Room speaks /v1 only but answers ping, which nodes read as tunnel support.
  it("an open gate answers /v2 with 404 and never hands it to the Room", async () => {
    const relay = await isolate(STANDBY);
    relay.store.set(STATE_KEY, JSON.stringify(OPEN));
    expect((await relay.request(RELAY_PATHS[2]!)).status).toBe(404);
    expect(relay.calls.room).toBe(0);
  });

  it("a healthy probe between two failures starts the count again", async () => {
    const relay = await isolate(STANDBY);
    for (const health of [down, up, down]) {
      primary = health;
      await minutes(relay, 1);
    }
    expect(relay.state()).toMatchObject({ consecutiveFailures: 1, gateOpen: false });
  });

  it("two failures with a gap in the cron between them are not in a row", async () => {
    const relay = await isolate(STANDBY);
    primary = down;
    await minutes(relay, 1);
    vi.setSystemTime(Date.now() + 60 * MINUTE);
    await relay.tick();
    expect(relay.state()).toMatchObject({ consecutiveFailures: 1, gateOpen: false });
  });

  it.each<[string, () => Promise<Response>]>([
    ["a redirect", async () => new Response(null, { status: 302, headers: { location: "/" } })],
    ["204", async () => new Response(null, { status: 204 })],
    ["a network error or timeout", async () => Promise.reject(new Error("timed out"))],
  ])("%s counts as a failed probe", async (_name, answer) => {
    const relay = await isolate(STANDBY);
    primary = answer;
    await minutes(relay, 2);
    expect(relay.state()).toMatchObject({ gateOpen: true });
    expect(probes[0]).toMatchObject({ url: PRIMARY, init: { redirect: "manual" } });
    expect(probes[0]?.init?.signal).toBeInstanceOf(AbortSignal);
  });

  it("fails and writes nothing without a usable primary URL, or when KV cannot be read", async () => {
    for (const url of [undefined, "", "not a url", "ftp://primary.example.invalid"]) {
      const relay = await isolate({ STANDBY_GATE_ENABLED: "true", ...(url === undefined ? {} : { PRIMARY_HEALTHZ_URL: url }) });
      await expect(relay.tick()).rejects.toThrow("PRIMARY_HEALTHZ_URL");
      expect(relay.state()).toBeNull();
    }
    const relay = await isolate(STANDBY);
    relay.store.set(STATE_KEY, JSON.stringify({ ...OPEN, estimatedGbSecondsUsed: 1000 }));
    relay.failKv(true);
    await expect(relay.tick()).rejects.toThrow("STANDBY_STATE");
    expect(relay.state()).toMatchObject({ estimatedGbSecondsUsed: 1000, checkedAtMs: START });
  });
});

describe("standby gate: outage budget", () => {
  async function outage(vars: Partial<Env> = {}) {
    const relay = await isolate({ ...STANDBY, ...vars });
    relay.store.set(STATE_KEY, JSON.stringify(OPEN));
    primary = down;
    return relay;
  }

  it("500 rooms use 3840 GB-s a minute: 78 minutes stay under 300000 and the 79th trips, without a Durable Object call after it", async () => {
    const relay = await outage();
    await minutes(relay, 60);
    expect(relay.state()).toMatchObject({ estimatedGbSecondsUsed: 230_400, outageActiveMinutes: 60 });
    await minutes(relay, 18);
    expect(relay.state()).toMatchObject({ estimatedGbSecondsUsed: 299_520, gateOpen: true, budgetTripped: false });
    await expectServed(relay);
    await minutes(relay, 1);
    expect(relay.state()).toMatchObject({ estimatedGbSecondsUsed: 303_360, gateOpen: false, budgetTripped: true });
    await expectRefused(relay, "outage_budget_reached");
    // Longer outages, and a primary that comes back and fails again, neither reopen it nor use more.
    await minutes(relay, 10);
    primary = up;
    await minutes(relay, 1);
    primary = down;
    await minutes(relay, 3);
    expect(relay.state()).toMatchObject({ estimatedGbSecondsUsed: 303_360, gateOpen: false, budgetTripped: true });
    await expectRefused(relay, "outage_budget_reached");
  });

  it("adds up over separate outages of one month", async () => {
    const relay = await outage();
    await minutes(relay, 10);
    primary = up;
    await minutes(relay, 5);
    primary = down;
    await minutes(relay, 12);
    // 10, the minute the recovery was found in, and 10 after the second outage was confirmed.
    expect(relay.state()).toMatchObject({ outageActiveMinutes: 21, estimatedGbSecondsUsed: 21 * 3840 });
  });

  it("starts again in the next UTC month", async () => {
    vi.setSystemTime(Date.UTC(2027, 0, 31, 23, 58, 30));
    const relay = await outage({ STANDBY_MONTHLY_GB_S_CAP: "3840" });
    relay.store.set(STATE_KEY, JSON.stringify({ ...OPEN, checkedAtMs: Date.now() }));
    await minutes(relay, 1);
    expect(relay.state()).toMatchObject({ monthKey: "2027-01", budgetTripped: true, gateOpen: false });
    await minutes(relay, 1);
    expect(relay.state()).toMatchObject({
      monthKey: "2027-02",
      budgetTripped: false,
      gateOpen: true,
      estimatedGbSecondsUsed: 0,
      outageActiveMinutes: 0,
    });
    await expectServed(relay);
  });

  it("an outage across the month change charges the new month only its own minutes", async () => {
    vi.setSystemTime(Date.UTC(2027, 1, 1, 0, 0, 20));
    const relay = await outage();
    relay.store.set(STATE_KEY, JSON.stringify({ ...OPEN, checkedAtMs: Date.now() - 10 * MINUTE, estimatedGbSecondsUsed: 200_000 }));
    await relay.tick();
    expect(relay.state()).toMatchObject({ monthKey: "2027-02", outageActiveMinutes: 1, estimatedGbSecondsUsed: 3840 });
  });

  it("charges the minutes of ticks that did not run, because open rooms kept running", async () => {
    const relay = await outage();
    vi.setSystemTime(START + 5 * MINUTE);
    await relay.tick();
    expect(relay.state()).toMatchObject({ outageActiveMinutes: 5, estimatedGbSecondsUsed: 5 * 3840 });
  });

  it("charges the minutes a stale read hides: the state before the gate opened, read after it did", async () => {
    const relay = await outage();
    const beforeOpen = { ...OPEN, consecutiveFailures: 1, gateOpen: false, gateClosedAtMs: START };
    vi.setSystemTime(START + 2 * MINUTE);
    relay.store.set(STATE_KEY, JSON.stringify(beforeOpen));
    await relay.tick();
    expect(relay.state()).toMatchObject({ gateOpen: true, estimatedGbSecondsUsed: 3840 });
    // A long pause of the cron itself is not an outage: it adds three minutes at most.
    vi.setSystemTime(START + 600 * MINUTE);
    relay.store.set(STATE_KEY, JSON.stringify({ ...beforeOpen, primaryHealthy: true, consecutiveFailures: 0 }));
    await relay.tick();
    expect(relay.state()).toMatchObject({ gateOpen: false, estimatedGbSecondsUsed: 3 * 3840 });
  });

  it("a malformed state counts as a used-up month until someone deletes the key", async () => {
    const relay = await outage();
    relay.store.set(STATE_KEY, "{");
    await minutes(relay, 3);
    await expectRefused(relay, "outage_budget_reached");
    relay.store.delete(STATE_KEY);
    await minutes(relay, 2);
    await expectServed(relay);
  });

  it("cron runs that are missed while the primary is healthy use no budget", async () => {
    const relay = await isolate(STANDBY);
    await minutes(relay, 1);
    for (let i = 0; i < 30; i++) {
      vi.setSystemTime(Date.now() + 5 * MINUTE);
      await relay.tick();
    }
    expect(relay.state()).toMatchObject({ estimatedGbSecondsUsed: 0, budgetTripped: false });
  });

  it("takes the room estimate and the cap from the environment, and the defaults for values that are not usable", async () => {
    const small = await outage({ STANDBY_ESTIMATED_ROOMS: "100", STANDBY_MONTHLY_GB_S_CAP: 1536 });
    await minutes(small, 1);
    expect(small.state()).toMatchObject({ estimatedGbSecondsUsed: 768, gateOpen: true });
    await minutes(small, 1);
    expect(small.state()).toMatchObject({ estimatedGbSecondsUsed: 1536, budgetTripped: true });
    for (const bad of ["", "-5", "many", "Infinity"]) {
      vi.setSystemTime(START);
      const relay = await outage({ STANDBY_ESTIMATED_ROOMS: bad, STANDBY_MONTHLY_GB_S_CAP: bad });
      await minutes(relay, 78);
      expect(relay.state(), bad).toMatchObject({ estimatedGbSecondsUsed: 299_520, gateOpen: true });
    }
    vi.setSystemTime(START);
    const never = await outage({ STANDBY_MONTHLY_GB_S_CAP: "0" });
    await expectRefused(never, "outage_budget_reached");
  });
});

describe("standby gate: KV reads", () => {
  it("a storm of upgrades reads KV once per isolate in 30 seconds, whether the gate is open, closed or unreadable", async () => {
    for (const setUp of [
      (relay: Isolate) => void relay.store.set(STATE_KEY, JSON.stringify(OPEN)),
      () => {},
      (relay: Isolate) => void relay.failKv(true),
    ]) {
      vi.setSystemTime(START);
      const relay = await isolate(STANDBY);
      setUp(relay);
      for (let i = 0; i < 500; i++) await relay.request(RELAY_PATHS[0]!);
      expect(relay.calls.kvReads).toBe(1);
      vi.setSystemTime(START + 29_999);
      await relay.request(RELAY_PATHS[0]!);
      expect(relay.calls.kvReads).toBe(1);
      vi.setSystemTime(START + 30_000);
      await relay.request(RELAY_PATHS[0]!);
      expect(relay.calls.kvReads).toBe(2);
    }
  });

  it("requests that arrive while an expired state is read again use the old one and start no read of their own", async () => {
    const relay = await isolate(STANDBY);
    relay.store.set(STATE_KEY, JSON.stringify(OPEN));
    await expectServed(relay);
    vi.setSystemTime(START + 30_000);
    let release!: () => void;
    relay.holdKv(new Promise<void>((resolve) => (release = resolve)));
    const first = relay.request(RELAY_PATHS[0]!);
    const second = relay.request(RELAY_PATHS[0]!);
    expect(relay.calls.kvReads).toBe(2);
    release();
    expect([(await first).status, (await second).status]).toEqual([200, 200]);
  });

  it("a cached open state still expires three minutes after its probe", async () => {
    const relay = await isolate(STANDBY);
    relay.store.set(STATE_KEY, JSON.stringify({ ...OPEN, checkedAtMs: START - 3 * MINUTE + 10_000 }));
    await expectServed(relay);
    vi.setSystemTime(START + 10_001);
    await expectRefused(relay, "state_stale");
    expect(relay.calls.kvReads).toBe(1);
  });
});
