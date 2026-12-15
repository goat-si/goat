// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProviderDetail, validateOpenCodeServerUrl } from "./ProviderDetail.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const AT = "2026-11-30T11:55:00.000Z";

function makePort(callImpl: (method: string, payload: unknown) => Promise<unknown>): HostProviderPort {
  return {
    subscribe: () => () => {},
    onRefused: () => () => {},
    watchState: () => () => {},
    call: callImpl as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

function entryFor(
  driver: "opencode" | "codex" | "claudeAgent",
  config: string[] = [],
  instanceId?: string,
): ServerProviderEntry {
  const base = demoProviderEntries(AT).find((entry) => entry.driver === driver)!;
  return {
    ...base,
    instanceId: instanceId ?? base.instanceId,
    config,
  };
}

let activeRoot: Root | null = null;
let activeHost: HTMLDivElement | null = null;

afterEach(() => {
  if (activeRoot) {
    act(() => activeRoot!.unmount());
    activeRoot = null;
  }
  if (activeHost) {
    activeHost.remove();
    activeHost = null;
  }
});

function mountDetail(entry: ServerProviderEntry, port: HostProviderPort) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  const render = (nextEntry: ServerProviderEntry) => {
    act(() => {
      root.render(
        <ProvidersProvider port={port}>
          <ProviderDetail
            entry={nextEntry}
            now={NOW}
            onKeptOff={() => {}}
            onRemoved={() => {}}
            onSelect={() => {}}
          />
        </ProvidersProvider>,
      );
    });
  };
  render(entry);
  const openDetails = () => {
    const detailsButton = Array.from(container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Details"),
    )!;
    act(() => {
      detailsButton.click();
    });
  };
  openDetails();
  return { container, render, openDetails };
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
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
    const { container } = mountDetail(outage, makePort(vi.fn().mockResolvedValue(undefined)));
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
    const { container } = mountDetail(entryFor("opencode"), makePort(call));
    const urlInput = container.querySelector<HTMLInputElement>('input[aria-label="Server URL"]');
    const pwInput = container.querySelector<HTMLInputElement>('input[aria-label="Server password"]');
    expect(urlInput).not.toBeNull();
    expect(urlInput!.type).toBe("text");
    expect(urlInput!.placeholder).toBe("http://127.0.0.1:4096");
    expect(pwInput).not.toBeNull();
    expect(pwInput!.type).toBe("password");

    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;

    const codex = mountDetail(entryFor("codex"), makePort(call));
    expect(codex.container.querySelector('input[aria-label="Server URL"]')).toBeNull();
    expect(codex.container.querySelector('input[aria-label="Server password"]')).toBeNull();
  });

  it("rejects invalid serverUrl locally without calling host and saves valid serverUrl and serverPassword", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = mountDetail(entryFor("opencode"), makePort(call));
    const urlInput = container.querySelector<HTMLInputElement>('input[aria-label="Server URL"]')!;
    const urlSet = rowSetButton(urlInput);

    act(() => {
      setInputValue(urlInput, "ftp://127.0.0.1:4096");
    });
    expect(container.textContent).toContain("Server URL must start with http:// or https://.");
    await act(async () => {
      urlSet.click();
    });
    expect(call).not.toHaveBeenCalled();

    act(() => {
      setInputValue(urlInput, "https://opencode.example:4096");
    });
    await act(async () => {
      urlSet.click();
    });
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "opencode",
        driver: "opencode",
        config: { serverUrl: "https://opencode.example:4096" },
      }),
    );

    const pwInput = container.querySelector<HTMLInputElement>('input[aria-label="Server password"]')!;
    const pwSet = rowSetButton(pwInput);
    act(() => {
      setInputValue(pwInput, "top-secret-password");
    });
    await act(async () => {
      pwSet.click();
    });
    expect(pwInput.value).toBe("");
    expect(call).toHaveBeenCalledTimes(2);
    expect(call).toHaveBeenLastCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "opencode",
        driver: "opencode",
        config: { serverPassword: "top-secret-password" },
      }),
    );
  });

  it("renders Configured + Clear buttons sending null when serverUrl and serverPassword are set", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = mountDetail(
      entryFor("opencode", ["serverUrl", "serverPassword"]),
      makePort(call),
    );
    expect(container.textContent).toContain("external server");
    const clearButtons = Array.from(container.querySelectorAll("button")).filter(
      (b) => b.textContent === "Clear",
    );
    expect(clearButtons.length).toBe(2);

    await act(async () => {
      clearButtons[0]!.click();
    });
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "opencode",
        driver: "opencode",
        config: { serverUrl: null },
      }),
    );

    await act(async () => {
      clearButtons[1]!.click();
    });
    expect(call).toHaveBeenLastCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "opencode",
        driver: "opencode",
        config: { serverPassword: null },
      }),
    );
  });

  it("resets typed Server URL, validation error, and Server password on instanceId switch", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container, render, openDetails } = mountDetail(
      entryFor("opencode", [], "opencode"),
      makePort(call),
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
