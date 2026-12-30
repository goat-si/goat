// Shared by the account recovery tests: the host's account routes as a table, and a real HostClient on the in-page host.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { vi } from "vitest";
import { buildFakeAccountSnapshot, __resetCloudAccountStoreForTests } from "../auth/cloudAccountClient.ts";
import type { CloudAccountMeshJoinInfo, CloudAccountStatusPayload } from "../auth/cloudAccountCodec.ts";
import { cancelFleetReset } from "../auth/fleetResetStore.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostStatus } from "../host/hostStatus.ts";
import { memoryStorage } from "../host/outbox.ts";

export const NOW_MS = Date.parse("2026-12-24T03:00:00Z");
export const INVITE = "goat2pen1_abcdEFGH1234";
export const FINGERPRINT = "8D65 E213 933E 02A1 9FE0 DB66 27B6 B56F D00D 487D";

export type Answer = readonly [status: number, body: unknown];
export type Route = (body: Record<string, unknown>) => Answer | Promise<Answer>;

/** Answers 404 for a route that is not in the table, as an older host does. */
export function accountHost(routes: Record<string, Route>) {
  const calls: Array<{ readonly path: string; readonly body: Record<string, unknown> }> = [];
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const path = new URL(String(input)).pathname.replace("/api/account/", "");
    const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
    calls.push({ path, body });
    const answered = Promise.resolve(routes[path] ? routes[path](body) : ([404, { error: "not_found" }] as const));
    const aborted = new Promise<never>((_, reject) => {
      init?.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
    });
    const [status, answer] = await Promise.race([answered, aborted]);
    return new Response(JSON.stringify(answer), { status });
  });
  return { calls, fetchImpl, routes, to: (path: string) => calls.filter((call) => call.path === path).map((call) => call.body) };
}

export type AccountHost = ReturnType<typeof accountHost>;

let hosts = 0;

export async function resetRecoveryStores(): Promise<void> {
  __resetCloudAccountStoreForTests({ config: null });
  // Without a host the first call ends a running attempt as unanswered, the second closes the dialog.
  await cancelFleetReset();
  await cancelFleetReset();
}

export function meshJoin(extra: Partial<CloudAccountMeshJoinInfo> = {}): CloudAccountMeshJoinInfo {
  const base = buildFakeAccountSnapshot("auth-gate-mesh-waiting", NOW_MS).data?.meshJoin;
  if (!base) throw new Error("fixture without a join");
  // As an older host sends it; a test adds what a newer one says.
  const { listedHostCount: _count, fleetResetSupported: _reset, ...older } = base;
  return { ...older, ...extra };
}

export function waitingAccount(join: CloudAccountMeshJoinInfo = meshJoin()): CloudAccountStatusPayload {
  const base = buildFakeAccountSnapshot("auth-gate-mesh-waiting", NOW_MS).data;
  if (!base) throw new Error("fixture without data");
  return { ...base, meshJoin: join };
}

export function signedInAccount(extra: Partial<CloudAccountStatusPayload> = {}): CloudAccountStatusPayload {
  const base = buildFakeAccountSnapshot("fleet-unified", NOW_MS).data;
  if (!base) throw new Error("fixture without data");
  return { ...base, ...extra };
}

/** Puts the account store on a live host that already answered with data. Every call is another host to the stores. */
export function liveAccount(host: AccountHost, data: CloudAccountStatusPayload): void {
  host.routes.status ??= () => [200, data];
  __resetCloudAccountStoreForTests({
    snapshot: { ...buildFakeAccountSnapshot("auth-gate", NOW_MS), fakeMode: null, data },
    config: { baseUrl: "http://127.0.0.1:4193", token: "tok-" + ++hosts },
    fetchImpl: host.fetchImpl,
  });
}

export function machine(nodeId: string, name: string, remote = true): FleetMachine {
  return {
    status: {
      machine: { nodeId, name },
      state: "online",
      path: remote ? "relay" : null,
      directRoute: null,
      lastSeenAt: null,
      version: "2.1.0",
    },
    sample: null,
  };
}

/** host_status of a host whose Hub is up on nodeId, or on its way (null), or not answering. */
export function hubStatus(nodeId: string | null, phase: "ready" | "preparing" | "unavailable" = nodeId === null ? "preparing" : "ready"): HostStatus {
  const owner = { v: 1, clusterId: "c1", generation: "3", rosterRevision: "1", nodeId: nodeId ?? "moving", phase, roster: { "old/goat": "goat" } };
  return { poolOwner: owner } as unknown as HostStatus;
}

export function hostClient(fleet: FleetSnapshot | null = null, status: HostStatus | null = null) {
  const fake = new FakeHost(demoWorld(), { now: () => "2026-12-24T03:00:00Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  vi.spyOn(client, "watchMachineInviteCapability").mockImplementation((cb) => {
    cb(true);
    return () => {};
  });
  const fleetWatchers = new Set<(feed: { snapshot: FleetSnapshot | null; unavailable: null }) => void>();
  const watchFleetStub = (cb: (feed: { snapshot: FleetSnapshot | null; unavailable: null }) => void) => {
    fleetWatchers.add(cb);
    cb({ snapshot: fleet, unavailable: null });
    return () => {
      fleetWatchers.delete(cb);
    };
  };
  vi.spyOn(client, "watchFleet").mockImplementation(watchFleetStub);
  vi.spyOn(client, "watchFleetSummary").mockImplementation(watchFleetStub);
  // What a test says about the Hub lies over the in-page host's own status.
  const statusWatchers = new Set<() => void>();
  const watchHostStatus = client.watchHostStatus.bind(client);
  vi.spyOn(client, "watchHostStatus").mockImplementation((cb) => {
    let own: HostStatus | null = null;
    const push = () => cb(status === null ? own : ({ ...own, ...status } as HostStatus), "status");
    const stop = watchHostStatus((next, event) => {
      own = next;
      if (status === null) cb(next, event);
      else push();
    });
    statusWatchers.add(push);
    if (status !== null) push();
    return () => {
      statusWatchers.delete(push);
      stop();
    };
  });
  /** The host reports a new state of the fleet and of itself. */
  const report = async (nextFleet: FleetSnapshot | null, nextStatus: HostStatus | null = status) => {
    fleet = nextFleet;
    status = nextStatus;
    await act(async () => {
      for (const cb of [...fleetWatchers]) cb({ snapshot: nextFleet, unavailable: null });
      for (const push of [...statusWatchers]) push();
    });
  };
  return { fake, client, report };
}

export function mount(ui: ReactNode, client: HostClient | null = null, fake: FakeHost | null = null) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const wrap = (node: ReactNode) =>
    client && fake ? (
      <HostProvider value={{ client, rawTransport: fake, now: () => new Date(NOW_MS), desktop: true, build: null }}>{node}</HostProvider>
    ) : (
      node
    );
  act(() => root.render(wrap(ui)));
  const find = <T extends HTMLElement = HTMLElement>(selector: string) => container.querySelector<T>(selector);
  return {
    container,
    find,
    text: () => container.textContent ?? "",
    rerender: (node: ReactNode) => act(() => root.render(wrap(node))),
    unmount: () => {
      act(() => root.unmount());
      container.remove();
    },
    click: async (selector: string) => {
      const target = find(selector);
      if (!target) throw new Error("nothing matches " + selector);
      await act(async () => target.click());
      await tick();
    },
    type: async (selector: string, value: string) => {
      const input = find<HTMLInputElement>(selector);
      if (!input) throw new Error("nothing matches " + selector);
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      await act(async () => {
        setter?.call(input, value);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    },
  };
}

/** Lets fake time pass, with everything that was waiting for it. */
export async function tick(ms = 0): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}
