// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  CHECK_STAMP_ONLY_INTERVAL_MS,
  ProvidersProvider,
  useProviderCall,
  useProviderEntries,
  useProviderPort,
} from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const entry = (instanceId: string, checkedAt: string, version = "1.0.0"): ServerProviderEntry =>
  ({
    instanceId,
    driver: instanceId,
    enabled: true,
    capabilities: {},
    probe: { installed: true, version, status: "ready", auth: { status: "authenticated" }, models: [], checkedAt },
  }) as unknown as ServerProviderEntry;

function fakePort() {
  const listeners = new Set<(list: ServerProviderEntry[]) => void>();
  const stateListeners = new Set<(state: unknown) => void>();
  // As the host client: every providers frame publishes a new feed state object, then the list.
  const push = (list: ServerProviderEntry[]) => {
    const providers = structuredClone(list);
    const feed = { generation: 1, status: "live", providers, refusal: null, providerHandoff: false };
    for (const listener of [...stateListeners]) listener(feed);
    for (const listener of [...listeners]) listener(structuredClone(list));
  };
  let refreshed: ServerProviderEntry[] | null = null;
  let beforeRefresh: ServerProviderEntry[] | null = null;
  const port = {
    subscribe: (listener: (list: ServerProviderEntry[]) => void) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    onRefused: () => () => undefined,
    watchState: (listener: (state: unknown) => void) => {
      stateListeners.add(listener);
      return () => void stateListeners.delete(listener);
    },
    call: async (method: string) => {
      // The host sends the refreshed list before the command result (hostProviderPort.ts).
      if (method === "server.refreshProviders" && beforeRefresh !== null) push(beforeRefresh);
      if (method === "server.refreshProviders" && refreshed !== null) push(refreshed);
      return { providers: refreshed };
    },
  } as unknown as HostProviderPort;
  return {
    port,
    push,
    refreshWith: (list: ServerProviderEntry[], first: ServerProviderEntry[] | null = null) => {
      refreshed = list;
      beforeRefresh = first;
    },
  };
}

let root: Root | null = null;
let host: HTMLDivElement | null = null;

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-12-18T00:00:00Z"));
});

afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
  vi.useRealTimers();
});

function mount(port: HostProviderPort) {
  const renders = { entries: [] as Array<ServerProviderEntry[] | null>, portOnly: 0 };
  let call: ReturnType<typeof useProviderCall> | null = null;
  function EntriesReader() {
    renders.entries.push(useProviderEntries());
    call = useProviderCall();
    return null;
  }
  function PortReader() {
    useProviderPort();
    renders.portOnly += 1;
    return null;
  }
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() =>
    root!.render(
      <ProvidersProvider port={port}>
        <EntriesReader />
        <PortReader />
      </ProvidersProvider>,
    ),
  );
  return { renders, call: () => call! };
}

it("keeps the list and every provider reader still when the host resends the same list", () => {
  const { port, push } = fakePort();
  const { renders } = mount(port);
  act(() => push([entry("codex", "2026-12-18T00:00:00Z"), entry("claude", "2026-12-18T00:00:00Z")]));
  const shown = renders.entries.at(-1);
  const counts = [renders.entries.length, renders.portOnly];
  act(() => push([entry("codex", "2026-12-18T00:00:00Z"), entry("claude", "2026-12-18T00:00:00Z")]));
  expect(renders.entries.at(-1)).toBe(shown);
  expect([renders.entries.length, renders.portOnly]).toEqual(counts);
});

it("shows a list that only moved check stamps at most once per interval, and a real change at once", () => {
  const { port, push } = fakePort();
  const { renders } = mount(port);
  act(() => push([entry("codex", "2026-12-18T00:00:00Z"), entry("claude", "2026-12-18T00:00:00Z")]));
  const first = renders.entries.at(-1)!;
  const count = renders.entries.length;
  for (let second = 10; second <= 50; second += 10) {
    act(() => vi.advanceTimersByTime(10_000));
    const at = "2026-12-18T00:00:" + second + "Z";
    act(() => push([entry("codex", at), entry("claude", at)]));
  }
  // Before: every re-check rendered the whole tree under the provider again (five renders here).
  expect(renders.entries.length).toBe(count);
  act(() => vi.advanceTimersByTime(CHECK_STAMP_ONLY_INTERVAL_MS - 50_000));
  expect(renders.entries.length).toBe(count + 1);
  expect(renders.entries.at(-1)!.map((row) => row.probe.checkedAt)).toEqual(["2026-12-18T00:00:50Z", "2026-12-18T00:00:50Z"]);
  const stamped = renders.entries.at(-1)!;
  act(() => push([entry("codex", "2026-12-18T00:01:05Z"), entry("claude", "2026-12-18T00:01:05Z", "1.1.0")]));
  const changed = renders.entries.at(-1)!;
  expect(changed).not.toBe(stamped);
  expect(changed[1]!.probe.version).toBe("1.1.0");
  expect(first).not.toBe(changed);
});

it("shows the refreshed list with its new check stamps at once when this window asked for the refresh", async () => {
  const { port, push, refreshWith } = fakePort();
  const { renders, call } = mount(port);
  act(() => push([entry("codex", "2026-12-18T00:00:00Z")]));
  act(() => vi.advanceTimersByTime(5_000));
  refreshWith([entry("codex", "2026-12-18T00:00:05Z")]);
  await act(async () => {
    await call()("server.refreshProviders", {});
  });
  expect(renders.entries.at(-1)![0]!.probe.checkedAt).toBe("2026-12-18T00:00:05Z");
});

it("shows the refresh's own list when an unchanged list arrives first", async () => {
  const { port, push, refreshWith } = fakePort();
  const { renders, call } = mount(port);
  act(() => push([entry("codex", "2026-12-18T00:00:00Z")]));
  act(() => vi.advanceTimersByTime(5_000));
  // Another change's flush with the same list, then the refresh's result that only moved the stamp.
  refreshWith([entry("codex", "2026-12-18T00:00:05Z")], [entry("codex", "2026-12-18T00:00:00Z")]);
  await act(async () => {
    await call()("server.refreshProviders", {});
  });
  expect(renders.entries.at(-1)![0]!.probe.checkedAt).toBe("2026-12-18T00:00:05Z");
});
