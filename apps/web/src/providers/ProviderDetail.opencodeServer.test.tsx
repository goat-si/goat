// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { click } from "./__tests__/accountsTestHost.tsx";
import { defaultInstanceConfig, DetailView, AT, NOW, setInputValue, driverEntry } from "./__tests__/providerFixtures.tsx";
import { validateOpenCodeServerUrl } from "./ProviderDetail.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let view: DetailView;
beforeEach(() => { view = new DetailView(NOW, true); });
afterEach(() => view.cleanup());

function entryFor(driver: "opencode" | "codex" | "claudeAgent", config: string[] = [], instanceId?: string): ServerProviderEntry {
  const base = driverEntry(AT, driver);
  return { ...base, instanceId: instanceId ?? base.instanceId, config };
}

function rowSetButton(input: HTMLInputElement): HTMLButtonElement {
  // Walk up to the Row container holding the input and action button.
  let node: HTMLElement | null = input.parentElement;
  while (node) {
    const button = Array.from(node.querySelectorAll("button")).find((b) => b.textContent === "Set");
    if (button) return button;
    node = node.parentElement;
  }
  throw new Error("Set button not found for input");
}

describe("ProviderDetail OpenCode external server settings", () => {
  it("says why an unreachable external server is not ready, without offering a CLI reinstall (P2-AUTH-09)", () => {
    const message = "Couldn't reach the configured OpenCode server. Check that the server is running and the URL is correct.";
    const base = entryFor("opencode", ["serverUrl"]);
    const outage = {
      ...base,
      enabled: true,
      setup: { ...base.setup, canAuthenticate: false, canInstall: false },
      probe: { ...base.probe, installed: true, cli: undefined, status: "warning", auth: { status: "unknown", loginState: "error" }, message },
    } as unknown as ServerProviderEntry;
    const { container } = view.mountDetail(outage, vi.fn().mockResolvedValue(undefined));
    expect(container.querySelector("[data-provider-warning-note]")?.textContent).toBe(message);
    expect(container.querySelector('[role="group"][aria-label="Needs repair"]')).toBeNull();
    expect(Array.from(container.querySelectorAll("button")).some((button) => /Reinstall/.test(button.textContent ?? ""))).toBe(false);
  });

  it("validates http:// and https:// URLs and rejects invalid schemes or embedded credentials", () => {
    expect(validateOpenCodeServerUrl("")).toBeNull();
    expect(validateOpenCodeServerUrl("http://127.0.0.1:4096")).toBeNull();
    expect(validateOpenCodeServerUrl("https://opencode.internal:8443/prefix")).toBeNull();
    expect(validateOpenCodeServerUrl("ftp://127.0.0.1:4096")).toContain("http://");
    expect(validateOpenCodeServerUrl("ws://127.0.0.1:4096")).toContain("http://");
    expect(validateOpenCodeServerUrl("not-a-url")).not.toBeNull();
    expect(validateOpenCodeServerUrl("http://127.0.0.1:4096/a b")).not.toBeNull();
    expect(validateOpenCodeServerUrl("http://user:pw@127.0.0.1:4096")).toContain("Server password");
  });

  it("renders Server URL and Server password rows for opencode only", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = view.mountDetail(entryFor("opencode"), call);
    const urlInput = container.querySelector<HTMLInputElement>('input[aria-label="Server URL"]');
    const pwInput = container.querySelector<HTMLInputElement>('input[aria-label="Server password"]');
    expect(urlInput).not.toBeNull();
    expect(urlInput!.type).toBe("text");
    expect(urlInput!.placeholder).toBe("http://127.0.0.1:4096");
    expect(pwInput).not.toBeNull();
    expect(pwInput!.type).toBe("password");

    view.cleanup();

    const codex = view.mountDetail(entryFor("codex"), call);
    expect(codex.container.querySelector('input[aria-label="Server URL"]')).toBeNull();
    expect(codex.container.querySelector('input[aria-label="Server password"]')).toBeNull();
  });

  it("rejects invalid serverUrl locally without calling host and saves valid serverUrl and serverPassword", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = view.mountDetail(entryFor("opencode"), call);
    const urlInput = container.querySelector<HTMLInputElement>('input[aria-label="Server URL"]')!;
    const urlSet = rowSetButton(urlInput);

    act(() => setInputValue(urlInput, "ftp://127.0.0.1:4096"));
    expect(container.textContent).toContain("Server URL must start with http:// or https://.");
    await click(urlSet);
    expect(call).not.toHaveBeenCalled();

    act(() => setInputValue(urlInput, "https://opencode.example:4096"));
    await click(urlSet);
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", defaultInstanceConfig("opencode", { serverUrl: "https://opencode.example:4096" }));

    const pwInput = container.querySelector<HTMLInputElement>('input[aria-label="Server password"]')!;
    const pwSet = rowSetButton(pwInput);
    act(() => setInputValue(pwInput, "top-secret-password"));
    await click(pwSet);
    expect(pwInput.value).toBe("");
    expect(call).toHaveBeenCalledTimes(2);
    expect(call).toHaveBeenLastCalledWith("goat2.setProviderInstance", defaultInstanceConfig("opencode", { serverPassword: "top-secret-password" }));
  });

  it("renders Configured + Clear buttons sending null when serverUrl and serverPassword are set", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = view.mountDetail(
      entryFor("opencode", ["serverUrl", "serverPassword"]),
      call,
    );
    expect(container.textContent).toContain("external server");
    const clearButtons = Array.from(container.querySelectorAll("button")).filter(
      (b) => b.textContent === "Clear",
    );
    expect(clearButtons.length).toBe(2);

    await click(clearButtons[0]);
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", defaultInstanceConfig("opencode", { serverUrl: null }));

    await click(clearButtons[1]);
    expect(call).toHaveBeenLastCalledWith("goat2.setProviderInstance", defaultInstanceConfig("opencode", { serverPassword: null }));
  });

  it("resets typed Server URL, validation error, and Server password on instanceId switch", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container, render, openDetails } = view.mountDetail(
      entryFor("opencode", [], "opencode"),
      call,
    );
    const urlInput = container.querySelector<HTMLInputElement>('input[aria-label="Server URL"]')!;
    const pwInput = container.querySelector<HTMLInputElement>('input[aria-label="Server password"]')!;
    act(() => {
      setInputValue(urlInput, "ftp://bad-url");
      setInputValue(pwInput, "draft-password");
    });
    expect(container.textContent).toContain("Server URL must start with http:// or https://.");

    render(entryFor("opencode", [], "opencode-2"));
    openDetails();
    const nextUrl = container.querySelector<HTMLInputElement>('input[aria-label="Server URL"]')!;
    const nextPw = container.querySelector<HTMLInputElement>('input[aria-label="Server password"]')!;
    expect(nextUrl.value).toBe("");
    expect(nextPw.value).toBe("");
    expect(container.textContent).not.toContain("Server URL must start with http:// or https://.");
  });
});
