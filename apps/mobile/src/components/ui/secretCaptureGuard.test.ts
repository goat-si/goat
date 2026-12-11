import { describe, expect, it, vi } from "vite-plus/test";
import { acquireSecretCaptureGuard } from "./secretCaptureGuard";

describe("secret capture guard", () => {
  it("shares the pending acquisition and clears after a pending release", async () => {
    let resolve!: () => void;
    const pending = new Promise<void>((done) => { resolve = done; });
    const setSecureWindow = vi.fn((active: boolean) => active ? pending : Promise.resolve());
    vi.stubGlobal("expo", { modules: { GoatNativeControls: { setSecureWindow } } });
    const a = acquireSecretCaptureGuard();
    const b = acquireSecretCaptureGuard();
    await Promise.resolve();
    expect(setSecureWindow).toHaveBeenCalledTimes(1);
    a(); b();
    expect(setSecureWindow).toHaveBeenCalledTimes(1);
    resolve();
    await a.ready;
    await Promise.resolve();
    await Promise.resolve();
    expect(setSecureWindow.mock.calls.map((call) => call[0])).toEqual([true, false]);
    vi.unstubAllGlobals();
  });
  it("holds the native flag until the last holder releases", async () => {
    const setSecureWindow = vi.fn();
    vi.stubGlobal("expo", { modules: { GoatNativeControls: { setSecureWindow } } });
    const a = acquireSecretCaptureGuard();
    const b = acquireSecretCaptureGuard();
    await a.ready;
    expect(setSecureWindow).toHaveBeenCalledTimes(1);
    expect(setSecureWindow).toHaveBeenLastCalledWith(true);
    a();
    expect(setSecureWindow).toHaveBeenCalledTimes(1);
    b();
    b();
    await Promise.resolve();
    await Promise.resolve();
    expect(setSecureWindow).toHaveBeenLastCalledWith(false);
    expect(setSecureWindow).toHaveBeenCalledTimes(2);
    vi.unstubAllGlobals();
  });
  it("does nothing if the native module is missing", () => {
    vi.stubGlobal("expo", undefined);
    expect(() => acquireSecretCaptureGuard()()).not.toThrow();
    vi.unstubAllGlobals();
  });
});
