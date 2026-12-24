// @vitest-environment jsdom
// The read-only account view of the first frame: one feed per machine, no render for unrelated settings, and the last
// answer stands while a link is down.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { HostSettings, MachineRef } from "@goat2/contracts-rs";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";
import { useDefaultAccounts } from "./accountView.ts";
import type { AccountView } from "./accounts.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const STUDIO: MachineRef = { nodeId: "studio", name: "Studio" };
let root: Root | null = null;
afterEach(() => { act(() => root?.unmount()); root = null; });

function setup(flag: { current: boolean | null }) {
  type Feed = (state: { status: string; settings: HostSettings | null }) => void;
  const feeds: Feed[] = [];
  const status: Array<() => void> = [];
  const stop = vi.fn();
  const watch = vi.fn((_machine: MachineRef, listener: Feed) => { feeds.push(listener); return stop; });
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => ({ connection: "open" }),
    subscribe: (l: () => void) => { status.push(l); return () => {}; },
    multiAccountSettings: () => flag.current, watchMachineSettings: watch,
  };
  const seen: AccountView[] = [];
  function Reader() { seen.push(useDefaultAccounts({ elsewhere: true, machine: STUDIO })); return null; }
  root = createRoot(document.createElement("div"));
  act(() => root?.render(<HostProvider value={{ client } as unknown as HostContextValue}><Reader /><Reader /></HostProvider>));
  const send = (patch: Partial<HostSettings> | null, state = "live") => act(() => { for (const f of feeds) f({ status: state, settings: patch && { ...DEFAULT_HOST_SETTINGS, ...patch } }); });
  return { seen, watch, stop, send, status: () => act(() => { for (const l of status) l(); }), last: () => seen.at(-1) };
}

it("shares one feed, skips unrelated settings and keeps the default while the link is down", () => {
  const flag: { current: boolean | null } = { current: true };
  const t = setup(flag);
  expect(t.watch).toHaveBeenCalledTimes(1);
  t.send({ driverDefaultAccounts: { codex: "codex-2" } });
  expect(t.last()?.accounts?.defaults).toEqual({ codex: "codex-2" });
  const renders = t.seen.length;
  t.send({ driverDefaultAccounts: { codex: "codex-2" }, goatBotAlerts: "off" });
  expect(t.seen).toHaveLength(renders);
  flag.current = null;
  t.send(null, "disconnected");
  t.status();
  expect(t.last()?.accounts?.defaults).toEqual({ codex: "codex-2" });
  act(() => root?.unmount());
  expect(t.stop).toHaveBeenCalledTimes(1);
});

it("reads the provider order alone from a host that keeps no account settings", () => {
  const t = setup({ current: false });
  t.send({ providerOrder: ["codex-2", "codex"], driverDefaultAccounts: { codex: "codex" } });
  expect(t.last()).toEqual({ order: ["codex-2", "codex"], accounts: null });
});
