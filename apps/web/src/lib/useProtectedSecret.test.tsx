// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { useProtectedSecret } from "./useProtectedSecret.ts";
import { ProtectedSecretValue } from "../components/ProtectedSecretValue.tsx";

vi.mock("../i18n/index.ts", () => ({ useWebT: () => (key: string) => key }));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); delete window.goat2Desktop; });

function Surface() {
  const secret = useProtectedSecret();
  return <button onClick={secret.toggleReveal}>{secret.revealed ? "shown" : "hidden"}</button>;
}

it("arms even when the timer fires before the wall-clock deadline", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(1_000);
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<ProtectedSecretValue value="example-secret" />));
  vi.setSystemTime(900);
  await act(async () => vi.advanceTimersByTime(500));
  expect(container.querySelector<HTMLButtonElement>('button[aria-label="secret.action.showSecretAria"]')!.disabled).toBe(true);
  await act(async () => vi.advanceTimersByTime(100));
  expect(container.querySelector<HTMLButtonElement>('button[aria-label="secret.action.showSecretAria"]')!.disabled).toBe(false);
  await act(async () => root.unmount());
});

it("acquires on reveal and releases on hide and unmount", async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const setSecretCapture = vi.fn(async (_active: boolean, _token: string) => ({ applied: true }));
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { setSecretCapture } });
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<Surface />));
  await act(async () => vi.advanceTimersByTime(500));
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("shown");
  expect(setSecretCapture).toHaveBeenLastCalledWith(true, expect.any(String));
  await act(async () => container.querySelector("button")!.click());
  await act(async () => vi.advanceTimersByTime(50));
  expect(setSecretCapture).toHaveBeenLastCalledWith(false, expect.any(String));
  await act(async () => container.querySelector("button")!.click());
  await act(async () => root.unmount());
  await act(async () => vi.advanceTimersByTime(50));
  expect(setSecretCapture.mock.calls.map((call) => call[0])).toEqual([true, false, true, false]);
});

it("waits for protection and never reveals after a pending request is hidden", async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  let resolve!: (result: { applied: boolean }) => void;
  const pending = new Promise<{ applied: boolean }>((done) => { resolve = done; });
  const setSecretCapture = vi.fn((active: boolean) => active ? pending : Promise.resolve({ applied: true }));
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { setSecretCapture } });
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<Surface />));
  await act(async () => vi.advanceTimersByTime(500));
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("hidden");
  await act(async () => container.querySelector("button")!.click());
  await act(async () => resolve({ applied: true }));
  await act(async () => vi.advanceTimersByTime(50));
  expect(container.textContent).toBe("hidden");
  expect(setSecretCapture.mock.calls.map((call) => call[0])).toEqual([true, false]);
  await act(async () => root.unmount());
});

it("reveals after protection acknowledges the request", async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  let resolve!: (value: { applied: boolean }) => void;
  const pending = new Promise<{ applied: boolean }>((done) => { resolve = done; });
  const setSecretCapture = vi.fn((active: boolean) => active ? pending : Promise.resolve({ applied: false }));
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { setSecretCapture } });
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<Surface />));
  await act(async () => vi.advanceTimersByTime(500));
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("hidden");
  await act(async () => resolve({ applied: false }));
  expect(container.textContent).toBe("shown");
  await act(async () => root.unmount());
});

it("does not render the actual secret value until the desktop acknowledgement", async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  let resolve!: (value: { applied: boolean }) => void;
  const pending = new Promise<{ applied: boolean }>((done) => { resolve = done; });
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { setSecretCapture: (active: boolean) => active ? pending : Promise.resolve({ applied: true }) } });
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<ProtectedSecretValue value="example-secret" />));
  await act(async () => vi.advanceTimersByTime(500));
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).not.toContain("example-secret");
  await act(async () => resolve({ applied: true }));
  expect(container.textContent).toContain("example-secret");
  await act(async () => root.unmount());
});

it("reacquires after blur before showing again", async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  let resolve!: (value: { applied: boolean }) => void;
  const second = new Promise<{ applied: boolean }>((done) => { resolve = done; });
  let acquires = 0;
  const setSecretCapture = vi.fn((active: boolean) => active && ++acquires === 2 ? second : Promise.resolve({ applied: true }));
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { setSecretCapture } });
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<Surface />));
  await act(async () => vi.advanceTimersByTime(500));
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("shown");
  await act(async () => window.dispatchEvent(new Event("blur")));
  expect(container.textContent).toBe("hidden");
  await act(async () => window.dispatchEvent(new Event("focus")));
  await act(async () => vi.advanceTimersByTime(500));
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("hidden");
  await act(async () => resolve({ applied: true }));
  expect(container.textContent).toBe("shown");
  expect(acquires).toBe(2);
  await act(async () => root.unmount());
});

it("keeps the value masked when protection fails", async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { setSecretCapture: () => Promise.reject(new Error("failed")) } });
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<Surface />));
  await act(async () => vi.advanceTimersByTime(500));
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("hidden");
  await act(async () => root.unmount());
});

it("reveals safely in a browser without a desktop bridge", async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<Surface />));
  await act(async () => vi.advanceTimersByTime(500));
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("shown");
  await act(async () => root.unmount());
});

it("keeps protection until a frame without the value has been presented", async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const frames: Array<() => void> = [];
  vi.stubGlobal("requestAnimationFrame", (callback: () => void) => { frames.push(callback); return frames.length; });
  const setSecretCapture = vi.fn(async (_active: boolean, _token: string) => ({ applied: true }));
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { setSecretCapture } });
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<Surface />));
  await act(async () => vi.advanceTimersByTime(500));
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("shown");
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("hidden");
  expect(setSecretCapture.mock.calls.map((call) => call[0])).toEqual([true]);
  frames.shift()!();
  expect(setSecretCapture.mock.calls.map((call) => call[0])).toEqual([true]);
  frames.shift()!();
  expect(setSecretCapture.mock.calls.map((call) => call[0])).toEqual([true, false]);
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});
