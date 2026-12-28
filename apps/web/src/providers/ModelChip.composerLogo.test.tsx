// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelChip, type Selection } from "./ModelChip.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function render(node: ReactElement) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function makePort(entries: ServerProviderEntry[]): HostProviderPort {
  return {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn().mockResolvedValue(undefined) as unknown as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

describe("ModelChip composer provider logo sizing", () => {
  const entries = demoProviderEntries("2026-11-30T11:55:00.000Z");
  const selection: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };

  it("renders the composer-variant provider logo at 13px to optically match the 14px context ring and 13px label", () => {
    const host = render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelChip selection={selection} onChange={vi.fn()} label="Thread" variant="composer" />
      </ProvidersProvider>,
    );

    const frame = host.querySelector<HTMLElement>("[data-model-chip-frame]");
    expect(frame).not.toBeNull();
    expect(frame?.style.alignItems).toBe("center");
    expect(frame?.style.gap).toBe("5px");

    const logoWrap = frame?.querySelector<HTMLElement>("[data-model-chip-logo]");
    expect(logoWrap).not.toBeNull();
    expect(logoWrap?.style.width).toBe("13px");
    expect(logoWrap?.style.height).toBe("13px");

    const svg = logoWrap?.querySelector("svg");
    expect(svg).not.toBeNull();
    expect(Number(svg?.getAttribute("width"))).toBe(13);
    expect(Number(svg?.getAttribute("height"))).toBe(13);
  });

  it("preserves the 16px provider logo in the settings field variant", () => {
    const host = render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelChip selection={selection} onChange={vi.fn()} label="Default model" variant="field" />
      </ProvidersProvider>,
    );

    const logoWrap = host.querySelector<HTMLElement>("[data-model-chip-frame] [data-model-chip-logo]");
    expect(logoWrap?.style.width).toBe("16px");
    expect(logoWrap?.style.height).toBe("16px");
    const svg = logoWrap?.querySelector("svg");
    expect(Number(svg?.getAttribute("width"))).toBe(16);
    expect(Number(svg?.getAttribute("height"))).toBe(16);
  });

  it("derives the acpRegistry and aside fallback driver glyphs from underscored/hyphenated instanceIds before entries load", () => {
    render(
      <ProvidersProvider port={makePort([])}>
        <ModelChip
          selection={{ instanceId: "acpRegistry_kimi_code", model: "default" }}
          onChange={vi.fn()}
          label="ACP Thread"
        />
      </ProvidersProvider>,
    );
    const acpLogo = document.querySelector("[data-model-chip-logo] svg");
    expect(acpLogo).not.toBeNull();
    expect(acpLogo?.getAttribute("viewBox")).toBe("0 0 24 24");
    expect(acpLogo?.querySelector("rect")).not.toBeNull();

    cleanup?.();
    cleanup = null;

    render(
      <ProvidersProvider port={makePort([])}>
        <ModelChip
          selection={{ instanceId: "aside-work", model: "aside-default" }}
          onChange={vi.fn()}
          label="Aside Thread"
        />
      </ProvidersProvider>,
    );
    const asideLogo = document.querySelector("[data-model-chip-logo] svg");
    expect(asideLogo).not.toBeNull();
    expect(asideLogo?.querySelector("path")).not.toBeNull();
  });
});
