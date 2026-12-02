import { expect, it, vi } from "vitest";
import type { ClientAppearanceSettings } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

it("refuses title instructions over 4096 UTF-16 units and applies nothing from that frame", async () => {
  vi.useFakeTimers();
  const host = new FakeHost(demoWorld());
  try {
    const frames: HostFrame[] = [];
    host.onFrame((f) => frames.push(f));
    await vi.advanceTimersByTimeAsync(0);
    host.send({ type: "update_settings", reqId: "long", clientRequestId: "long", goatBotAlerts: "off", threadTitleInstructions: "x".repeat(4097) });
    host.send({ type: "update_settings", reqId: "ok", clientRequestId: "ok", threadTitleInstructions: "  " + "x".repeat(4096) + "  " });
    host.send({ type: "subscribe_settings", subId: "s" });
    await vi.advanceTimersByTimeAsync(50);
    const result = (reqId: string) => frames.find((f) => f.type === "command_result" && f.reqId === reqId);
    expect(result("long")).toMatchObject({ ok: false });
    expect(result("ok")).toMatchObject({ ok: true });
    const settings = [...frames].reverse().find((f) => f.type === "settings");
    expect(settings).toMatchObject({ settings: { goatBotAlerts: "needs_you" } });
    expect(settings?.type === "settings" ? settings.settings.threadTitleInstructions.length : -1).toBe(4096);
  } finally {
    host.close();
    vi.useRealTimers();
  }
});

it("dispatches live appearance_updated frames to watchAppearance subscribers", () => {
  const frameListeners = new Set<(frame: HostFrame) => void>();
  const stateListeners = new Set<(state: ConnectionState) => void>();
  const transport: Transport = {
    state: "open",
    send(_frame: ClientFrame) {},
    onFrame(cb) { frameListeners.add(cb); return () => { frameListeners.delete(cb); }; },
    onState(cb) { stateListeners.add(cb); return () => { stateListeners.delete(cb); }; },
    close() {},
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  try {
    const seen: ClientAppearanceSettings[] = [];
    const off = client.watchAppearance((a) => seen.push(a));
    for (const cb of stateListeners) cb("open");
    const updated: ClientAppearanceSettings = {
      themeMode: "dark",
      customThemes: [],
      machineColor: { color: "#0169cc", label: "cobalt", updatedAt: "2026-12-02T00:00:00Z" },
    };
    for (const cb of frameListeners) cb({ type: "appearance_updated", appearance: updated });
    expect(seen).toEqual([updated]);
    // Late subscriber immediately receives the latest appearance snapshot.
    const late: ClientAppearanceSettings[] = [];
    const offLate = client.watchAppearance((a) => late.push(a));
    expect(late).toEqual([updated]);
    off();
    offLate();
  } finally {
    client.close();
  }
});
