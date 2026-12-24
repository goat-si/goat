// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ChromiumSandboxCard } from "./ChromiumSandboxCard.tsx";
import { parseChromiumSandboxStatus } from "./chromiumSandboxStatus.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const COMMAND = "sudo chown root:root '/opt/goat2/chrome-sandbox' && sudo chmod 4755 '/opt/goat2/chrome-sandbox'";
const NOT_SET_UP = { sandboxed: false, helper: "not_set_up", lostInUpdate: false, fixCommand: COMMAND };

let root: Root | null = null;
let host: HTMLDivElement | null = null;

async function mount(answer: unknown) {
  const getChromiumSandboxStatus = vi.fn(async () => (typeof answer === "function" ? (answer as () => unknown)() : answer));
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { getChromiumSandboxStatus } });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root!.render(<ChromiumSandboxCard />));
  return { getChromiumSandboxStatus, card: () => host!.querySelector<HTMLElement>("[data-chromium-sandbox]") };
}

afterEach(async () => {
  await act(async () => root?.unmount());
  host?.remove();
  delete window.goat2Desktop;
  vi.unstubAllGlobals();
});

describe("Chromium sandbox card", () => {
  it("says the sandbox is off and copies the one command that turns it on", async () => {
    const writeText = vi.fn(async (_text: string) => undefined);
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    const { card } = await mount(NOT_SET_UP);
    expect(card()?.textContent).toContain("The browser sandbox is off");
    expect(card()?.textContent).toContain("run this command in a terminal");
    expect(card()?.querySelector("code")?.textContent).toBe(COMMAND);
    const copy = card()!.querySelector("button")!;
    await act(async () => copy.click());
    expect(writeText).toHaveBeenCalledWith(COMMAND);
    expect(copy.textContent).toBe("Copied");
  });

  it("says so when the command could not be copied", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: async () => { throw new Error("denied"); } } });
    const { card } = await mount(NOT_SET_UP);
    const copy = card()!.querySelector("button")!;
    await act(async () => copy.click());
    expect(copy.textContent).toBe("Copy failed");
  });

  it("names the update that replaced the helper", async () => {
    const { card } = await mount({ ...NOT_SET_UP, lostInUpdate: true });
    expect(card()?.textContent).toContain("The last update replaced the sandbox helper");
    expect(card()?.querySelector("code")?.textContent).toBe(COMMAND);
  });

  it("shows no command where one would not help", async () => {
    for (const [helper, words] of [["ready", "Quit GOAT and open it again"], ["blocked", "Move the GOAT folder"], ["missing", "Download GOAT again"]] as const) {
      const { card } = await mount({ sandboxed: false, helper, lostInUpdate: false, fixCommand: null });
      expect(card()?.textContent).toContain(words);
      expect(card()?.querySelector("code")).toBeNull();
      await act(async () => root!.unmount());
      host!.remove();
    }
  });

  it("changes to the restart step after the command ran, when the window is used again", async () => {
    let status: unknown = NOT_SET_UP;
    const { card } = await mount(() => status);
    status = { sandboxed: false, helper: "ready", lostInUpdate: false, fixCommand: null };
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(card()?.textContent).toContain("The sandbox helper is set up");
  });

  it("stays away when the app has a sandbox, the bridge has no answer, or the answer is malformed", async () => {
    for (const answer of [{ ...NOT_SET_UP, sandboxed: true, fixCommand: null }, null, { sandboxed: false, helper: "else", lostInUpdate: false, fixCommand: null }]) {
      const { card, getChromiumSandboxStatus } = await mount(answer);
      expect(getChromiumSandboxStatus).toHaveBeenCalled();
      expect(card()).toBeNull();
      await act(async () => root!.unmount());
      host!.remove();
    }
  });
});

describe("parseChromiumSandboxStatus", () => {
  it("accepts only the desktop's shape", () => {
    expect(parseChromiumSandboxStatus(NOT_SET_UP)).toEqual(NOT_SET_UP);
    expect(parseChromiumSandboxStatus({ ...NOT_SET_UP, fixCommand: 1 })).toBeNull();
    expect(parseChromiumSandboxStatus({ ...NOT_SET_UP, lostInUpdate: "no" })).toBeNull();
    expect(parseChromiumSandboxStatus("off")).toBeNull();
  });
});
