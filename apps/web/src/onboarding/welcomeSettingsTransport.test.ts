import { describe, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport, ConnectionState } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { readWelcomeSettings, writeWelcomeSettings } from "./welcomeSettings.ts";
import { setup, tick } from "../host/client.test-utils.ts";

class TransportStub implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(frame: HostFrame) => void>();
  private states = new Set<(state: ConnectionState) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (frame: HostFrame) => void) { this.frames.add(cb); return () => { this.frames.delete(cb); }; }
  onState(cb: (state: ConnectionState) => void) { this.states.add(cb); return () => { this.states.delete(cb); }; }
  open() { this.state = "open"; for (const cb of this.states) cb("open"); }
  close() { this.state = "closed"; for (const cb of this.states) cb("closed"); }
  emit(frame: HostFrame) { for (const cb of this.frames) cb(frame); }
}

describe("client settings on older hosts", () => {
  it("round trips the nested patch through the client and fake host", async () => {
    const { client } = setup();
    await tick(5);
    const patch = { onboardingStartedAt: "2026-01-01T00:00:00Z", defaultModelSelection: { instanceId: "p", model: "m" } };
    expect(await writeWelcomeSettings(client, patch)).toEqual({ ok: true, value: patch });
    expect(await readWelcomeSettings(client)).toEqual({ ok: true, value: patch });
    client.close();
  });
  it.each(["bad_frame", "unknown_frame"] as const)("isolates anonymous %s to the matching command", async (code) => {
    const transport = new TransportStub();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const settings = readWelcomeSettings(client);
    const appearance = client.readAppearance();
    const appearanceFrame = transport.sent.find((f) => (f as { type: string }).type === "read_appearance") as unknown as { reqId: string };
    transport.emit({ type: "error", code, message: code === "bad_frame" ? "not a valid client_settings_get frame" : "unknown variant `client_settings_get`" });
    expect(await settings).toMatchObject({ ok: false, unsupported: true });
    transport.emit({ type: "command_result", reqId: appearanceFrame.reqId, ok: true, value: { appearance: { themeMode: "system", customThemes: [] } } } as unknown as HostFrame);
    expect(await appearance).toMatchObject({ ok: true });
    client.close();
  });
  it("recognizes an unsupported update without misclassifying a concurrent get", async () => {
    const transport = new TransportStub();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const update = writeWelcomeSettings(client, { onboardingCompletedAt: "2026-01-01T00:00:00Z" });
    const read = readWelcomeSettings(client);
    expect(transport.sent.find((f) => (f as { type: string }).type === "client_settings_update")).toMatchObject({ type: "client_settings_update", patch: { onboardingCompletedAt: "2026-01-01T00:00:00Z" } });
    const getFrame = transport.sent.find((f) => (f as { type: string }).type === "client_settings_get") as unknown as { reqId: string };
    transport.emit({ type: "error", code: "unknown_frame", message: "unknown variant `client_settings_update`" });
    expect(await update).toMatchObject({ ok: false, unsupported: true });
    transport.emit({ type: "command_result", reqId: getFrame.reqId, ok: true, value: {} } as HostFrame);
    expect(await read).toEqual({ ok: true, value: {} });
    client.close();
  });
});
