import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const device = vi.hoisted(() => ({ os: "android" as "android" | "ios" }));
vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return device.os;
    },
  },
}));

import { clearConsumedPairingLink } from "./consumedPairingClipboard";

const PASTED = '  “goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-”  ';

function stubNative(clearClipboardIfText: (text: string) => Promise<boolean>) {
  vi.stubGlobal("expo", { modules: { GoatNativeControls: { clearClipboardIfText } } });
}

afterEach(() => {
  device.os = "android";
  vi.unstubAllGlobals();
});

describe("clearConsumedPairingLink (#5667)", () => {
  it("asks Android to clear the clipboard only if it still holds exactly the pasted text", async () => {
    const clear = vi.fn(async () => true);
    stubNative(clear);
    await expect(clearConsumedPairingLink(PASTED)).resolves.toBe(true);
    expect(clear).toHaveBeenCalledExactlyOnceWith(PASTED);

    // The native side found something else on the clipboard (copied during approval) and kept it.
    clear.mockResolvedValueOnce(false);
    await expect(clearConsumedPairingLink(PASTED)).resolves.toBe(false);
  });

  it("never reads the clipboard on iOS, where a read asks to allow a paste again", async () => {
    device.os = "ios";
    const clear = vi.fn(async () => true);
    stubNative(clear);
    await expect(clearConsumedPairingLink(PASTED)).resolves.toBe(false);
    expect(clear).not.toHaveBeenCalled();
  });

  it("does nothing for empty text or without the native module, and reports a native failure as not cleared", async () => {
    const clear = vi.fn(async () => true);
    stubNative(clear);
    await expect(clearConsumedPairingLink("")).resolves.toBe(false);
    expect(clear).not.toHaveBeenCalled();

    vi.stubGlobal("expo", { modules: {} });
    await expect(clearConsumedPairingLink(PASTED)).resolves.toBe(false);

    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    stubNative(vi.fn(async () => Promise.reject(new Error("clipboard"))));
    await expect(clearConsumedPairingLink(PASTED)).resolves.toBe(false);
    expect(warn).toHaveBeenCalledOnce();
    warn.mockRestore();
  });
});
