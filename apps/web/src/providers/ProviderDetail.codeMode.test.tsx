// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProviderDetail } from "./ProviderDetail.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-01T12:00:00.000Z");
const AT = "2026-12-01T11:55:00.000Z";

function makePort(callImpl: (method: string, payload: unknown) => Promise<unknown>): HostProviderPort {
  return {
    subscribe: () => () => {},
    onRefused: () => () => {},
    watchState: () => () => {},
    call: callImpl as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

function entryFor(
  driver: "claudeAgent" | "codex",
  patch: Partial<Pick<ServerProviderEntry, "codeMode" | "codeModeNote">> = {},
): ServerProviderEntry {
  const base = demoProviderEntries(AT).find((entry) => entry.driver === driver)!;
  return {
    ...base,
    ...patch,
  };
}

let activeRoot: Root | null = null;
let activeHost: HTMLDivElement | null = null;

afterEach(() => {
  if (activeRoot) {
    const root = activeRoot;
    act(() => root.unmount());
    activeRoot = null;
  }
  if (activeHost) {
    activeHost.remove();
    activeHost = null;
  }
});

function mountDetail(entry: ServerProviderEntry, port: HostProviderPort): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  act(() => {
    root.render(
      <ProvidersProvider port={port}>
        <ProviderDetail
          entry={entry}
          now={NOW}
          onKeptOff={() => {}}
          onRemoved={() => {}}
          onSelect={() => {}}
        />
      </ProvidersProvider>,
    );
  });
  return container;
}

describe("ProviderDetail Code Mode", () => {
  it("defaults to auto when codeMode is absent and shows helper description", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const dom = mountDetail(entryFor("claudeAgent"), makePort(call));

    const autoBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="auto"]');
    const offBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="off"]');
    expect(autoBtn).not.toBeNull();
    expect(offBtn).not.toBeNull();
    expect(autoBtn!.getAttribute("aria-pressed")).toBe("true");
    expect(offBtn!.getAttribute("aria-pressed")).toBe("false");
    expect(dom.textContent).toContain("Auto enables GOAT Code Mode when this provider has no native Code Mode.");
    expect(dom.querySelector("[data-code-mode-note]")).toBeNull();
    // The shared segmented control, still a named group of pressed buttons.
    const group = autoBtn!.parentElement!;
    expect([group.className, group.getAttribute("role"), group.getAttribute("aria-label")]).toEqual(["goat2-segmented", "group", "Code Mode"]);
    expect([autoBtn!.className, offBtn!.className]).toEqual(["goat2-segment", "goat2-segment"]);

    // Clicking the already-selected Auto button does not emit a redundant host command.
    act(() => {
      autoBtn!.click();
    });
    expect(call).not.toHaveBeenCalled();
  });

  it("sends goat2.setProviderInstance with config.codeMode = 'off' when switched to Off", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const dom = mountDetail(entryFor("claudeAgent"), makePort(call));

    const offBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="off"]')!;
    await act(async () => {
      offBtn.click();
    });

    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "claudeAgent",
        driver: "claudeAgent",
        enabled: true,
        config: { codeMode: "off" },
      }),
    );
  });

  it("sends goat2.setProviderInstance with config.codeMode = 'auto' when switched back to Auto", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const dom = mountDetail(entryFor("claudeAgent", { codeMode: "off" }), makePort(call));

    const autoBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="auto"]')!;
    const offBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="off"]')!;
    expect(autoBtn.getAttribute("aria-pressed")).toBe("false");
    expect(offBtn.getAttribute("aria-pressed")).toBe("true");

    await act(async () => {
      autoBtn.click();
    });

    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "claudeAgent",
        driver: "claudeAgent",
        config: { codeMode: "auto" },
      }),
    );
  });

  it("renders codeModeNote when provided (probe_failed and native Code Mode)", () => {
    const call = vi.fn().mockResolvedValue(undefined);

    const degradedDom = mountDetail(
      entryFor("claudeAgent", { codeMode: "auto", codeModeNote: "Auto (currently Off: probe_failed)" }),
      makePort(call),
    );
    const degradedNote = degradedDom.querySelector("[data-code-mode-note]");
    expect(degradedNote).not.toBeNull();
    expect(degradedNote!.textContent).toBe("Auto (currently Off: probe_failed)");

    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;

    const nativeDom = mountDetail(
      entryFor("codex", { codeMode: "auto", codeModeNote: "Native Code Mode active" }),
      makePort(call),
    );
    const nativeNote = nativeDom.querySelector("[data-code-mode-note]");
    expect(nativeNote).not.toBeNull();
    expect(nativeNote!.textContent).toBe("Native Code Mode active");
  });

  it("surfaces host errors when setProviderInstance rejects", async () => {
    const call = vi.fn().mockRejectedValue(new Error("codeMode update refused"));
    const dom = mountDetail(entryFor("claudeAgent"), makePort(call));

    const offBtn = dom.querySelector<HTMLButtonElement>('button[data-code-mode-option="off"]')!;
    await act(async () => {
      offBtn.click();
    });

    expect(dom.textContent).toContain("codeMode update refused");
  });
});
