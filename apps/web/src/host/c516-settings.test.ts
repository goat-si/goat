import { expect, it, vi } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import type { HostFrame } from "./wire.ts";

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
