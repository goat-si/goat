// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PermissionsSettingsMain, grantLabel, notificationLabel } from "./PermissionsPage.tsx";
import { readComputerUsePermissions, PermissionsCapabilityFeed } from "../host/computerUsePermissions.ts";

const { command, watch, client } = vi.hoisted(() => { const command = vi.fn(); const watch = vi.fn(); return { command, watch, client: { command, watchPermissionsCapability: watch } }; });
vi.mock("../host/HostProvider.tsx", () => ({ useClient: () => client }));
afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });

describe("permissions", () => {
  it("does not treat unknown grants as granted", () => {
    expect(grantLabel("unknown")).toBe("Not checked yet");
    expect(grantLabel(undefined)).toBe("Not checked yet");
    expect(grantLabel("missing")).toBe("Not granted");
    expect(grantLabel("granted")).toBe("Granted");
    expect(notificationLabel("default")).toBe("Not asked");
    expect(notificationLabel("denied")).toBe("Denied");
  });
  it("does not send a command without an advertised capability", async () => {
    const send = vi.fn();
    expect(await readComputerUsePermissions(false, send)).toBeNull();
    expect(send).not.toHaveBeenCalled();
  });
  it("subscribes only while watched and forgets the capability on disconnect", () => {
    const send = vi.fn(); const seen: boolean[] = [];
    const feed = new PermissionsCapabilityFeed(send, () => "s");
    feed.onOpen(); const stop = feed.watch((v) => seen.push(v));
    expect(send).toHaveBeenCalledWith({ type: "subscribe_host_status", subId: "s" });
    feed.onFrame({ type: "host_status", subId: "s", computerUsePermissions: true } as never);
    feed.onClosed();
    expect(seen).toEqual([false, true, false]);
    stop();
  });
  it("renders unknown states and re-reads on focus only while mounted", async () => {
    vi.useFakeTimers(); command.mockReset(); watch.mockImplementation((cb) => { cb(false); return () => {}; });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin", openSystemSettings: vi.fn() } });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
    await act(async () => root.render(<PermissionsSettingsMain />));
    expect(el.textContent?.match(/Not checked yet/g)).toHaveLength(2);
    expect(command).not.toHaveBeenCalled();
    const notification = { permission: "default" };
    vi.stubGlobal("Notification", notification);
    notification.permission = "denied";
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(el.textContent).toContain("Denied");
    await act(async () => root.unmount());
    notification.permission = "granted";
    window.dispatchEvent(new Event("focus"));
    expect(el.textContent).toBe("");
    el.remove(); vi.unstubAllGlobals();
  });
  it("rechecks advertised computer-use grants on focus and stops after unmount", async () => {
    command.mockReset();
    watch.mockImplementation((cb) => { cb(true); return () => {}; });
    command.mockResolvedValue({ ok: true, value: { computerUsePermissions: { accessibility: "unknown", screenRecording: "granted" } } });
    Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "darwin", openSystemSettings: vi.fn() } });
    Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
    const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
    await act(async () => root.render(<PermissionsSettingsMain />));
    expect(command).toHaveBeenCalledTimes(1);
    expect(command).toHaveBeenCalledWith({ type: "computer_use_permissions" });
    expect(el.textContent).toContain("Not checked yet");
    expect(el.textContent).toContain("Granted");
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(command).toHaveBeenCalledTimes(2);
    await act(async () => root.unmount());
    window.dispatchEvent(new Event("focus"));
    expect(command).toHaveBeenCalledTimes(2);
    el.remove();
  });

});
