import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  os: "ios" as "ios" | "android",
  read: (): Promise<string> => Promise.resolve(""),
  hasText: (): Promise<boolean> => Promise.resolve(false),
}));

vi.mock("expo-clipboard", () => ({
  getStringAsync: vi.fn(() => harness.read()),
  hasStringAsync: vi.fn(() => harness.hasText()),
}));
vi.mock("react-native", () => ({
  AppState: { addEventListener: vi.fn(() => ({ remove: vi.fn() })) },
  BackHandler: { addEventListener: vi.fn(() => ({ remove: vi.fn() })) },
  Platform: {
    get OS() {
      return harness.os;
    },
  },
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../connection/penPairingPlatform", () => ({
  getMobilePenMachines: vi.fn(),
  subscribePenNetworkPath: vi.fn(),
}));

import { readClipboardTextSafely } from "./usePairingLifecycleGuards";

const LINK = "goat2://pair?pen=AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-";

afterEach(() => {
  vi.useRealTimers();
});

describe("readClipboardTextSafely on iOS (#5652)", () => {
  it("waits for the person to answer the paste prompt, however long that takes", async () => {
    vi.useFakeTimers();
    harness.os = "ios";
    const prompt = Promise.withResolvers<string>();
    harness.read = () => prompt.promise;
    harness.hasText = () => Promise.resolve(true);
    let settled: unknown = "pending";
    void readClipboardTextSafely().then((result) => {
      settled = result;
    });
    await vi.advanceTimersByTimeAsync(60_000);
    expect(settled).toBe("pending");
    prompt.resolve(LINK);
    await vi.advanceTimersByTimeAsync(0);
    expect(settled).toEqual({ ok: true, text: LINK });
  });

  it("reports no text from a clipboard that has some as not pasted, and an empty clipboard as empty text", async () => {
    harness.os = "ios";
    harness.read = () => Promise.resolve("");
    harness.hasText = () => Promise.resolve(true);
    await expect(readClipboardTextSafely()).resolves.toEqual({ ok: false, reason: "not-pasted" });
    harness.hasText = () => Promise.resolve(false);
    await expect(readClipboardTextSafely()).resolves.toEqual({ ok: true, text: "" });
    // When hasStrings cannot be read, an empty read stays the plain empty case.
    harness.hasText = () => Promise.reject(new Error("unavailable"));
    await expect(readClipboardTextSafely()).resolves.toEqual({ ok: true, text: "" });
  });

  it("reports a failed read as unreadable", async () => {
    harness.os = "ios";
    harness.read = () => Promise.reject(new Error("pasteboard"));
    harness.hasText = () => Promise.resolve(true);
    await expect(readClipboardTextSafely()).resolves.toEqual({ ok: false, reason: "unreadable" });
  });
});

describe("readClipboardTextSafely on Android", () => {
  it("keeps the 6 s guard, since no paste prompt holds the read there", async () => {
    vi.useFakeTimers();
    harness.os = "android";
    harness.read = () => new Promise<string>(() => {});
    let settled: unknown = "pending";
    void readClipboardTextSafely().then((result) => {
      settled = result;
    });
    await vi.advanceTimersByTimeAsync(5_999);
    expect(settled).toBe("pending");
    await vi.advanceTimersByTimeAsync(1);
    expect(settled).toEqual({ ok: false, reason: "unreadable" });
  });

  it("returns the text it read, empty included", async () => {
    harness.os = "android";
    harness.read = () => Promise.resolve(LINK);
    await expect(readClipboardTextSafely()).resolves.toEqual({ ok: true, text: LINK });
    harness.read = () => Promise.resolve("");
    await expect(readClipboardTextSafely()).resolves.toEqual({ ok: true, text: "" });
  });
});
