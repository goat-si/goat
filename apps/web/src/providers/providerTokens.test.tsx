// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import path from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProviderDetail, UsageSection } from "./ProviderDetail.tsx";
import { ProvidersMode } from "./ProvidersMode.tsx";
import { Button, DotMark, ErrorLine } from "./ui.tsx";
import { DOT_COLOR, type Dot } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const AT = "2026-11-30T11:55:00.000Z";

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

function mount(node: React.ReactNode): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  act(() => {
    root.render(node);
  });
  return container;
}

function makePort(
  entries: ServerProviderEntry[],
  callImpl: (method: string, payload: unknown) => Promise<unknown> = async () => ({}),
): HostProviderPort {
  return {
    subscribe: (listener: (list: ServerProviderEntry[]) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: callImpl as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

describe("W7-3c Slice 5: providers raw hex -> same-hex :root CSS tokens", () => {
  it("defines provider tokens in :root and their dark/high-contrast overrides in app.css", () => {
    const appCss = readFileSync(path.resolve(import.meta.dirname, "../app.css"), "utf8");
    const rootBlock = appCss.match(/:root\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";
    const darkBlock = appCss.match(/html\.dark\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";
    const highContrastBlock = appCss.match(/html\[data-high-contrast="true"\]\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";
    const darkHighContrastBlock =
      appCss.match(/html\.dark\[data-high-contrast="true"\]\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";

    // Status and focus tokens per theme. Since #5344 they derive from the theme's semantic colors (mixed toward ink
    // for text contrast) and every dark and high-contrast block overrides them.
    const statusTokens: ReadonlyArray<readonly [string, Record<"root" | "dark" | "highContrast" | "darkHighContrast", string>]> = [
      ["--goat2-status-ready", {
        root: "color-mix(in srgb, var(--goat2-fleet-ok) 65%, var(--goat2-ink))",
        dark: "color-mix(in srgb, var(--goat2-fleet-online) 70%, var(--goat2-ink))",
        highContrast: "color-mix(in srgb, var(--goat2-fleet-ok) 55%, var(--goat2-ink))",
        darkHighContrast: "color-mix(in srgb, var(--goat2-fleet-online) 55%, var(--goat2-ink))",
      }],
      ["--goat2-status-info", {
        root: "color-mix(in srgb, var(--goat2-accent-blue) 80%, var(--goat2-ink))",
        dark: "var(--goat2-accent-blue)",
        highContrast: "color-mix(in srgb, var(--goat2-accent-blue) 65%, var(--goat2-ink))",
        darkHighContrast: "color-mix(in srgb, var(--goat2-accent-blue) 55%, var(--goat2-ink))",
      }],
      ["--goat2-status-warn", {
        root: "color-mix(in srgb, var(--goat2-fleet-warm) 65%, var(--goat2-ink))",
        dark: "color-mix(in srgb, var(--goat2-fleet-warm) 65%, var(--goat2-ink))",
        highContrast: "color-mix(in srgb, var(--goat2-fleet-warm) 55%, var(--goat2-ink))",
        darkHighContrast: "color-mix(in srgb, var(--goat2-fleet-warm) 55%, var(--goat2-ink))",
      }],
      ["--goat2-status-idle", {
        root: "var(--goat2-muted)",
        dark: "var(--goat2-muted)",
        highContrast: "var(--goat2-muted)",
        darkHighContrast: "var(--goat2-muted)",
      }],
      ["--goat2-focus-ring", {
        root: "#115EA6",
        dark: "var(--goat2-accent-blue)",
        highContrast: "color-mix(in srgb, var(--goat2-accent-blue) 65%, var(--goat2-ink))",
        darkHighContrast: "color-mix(in srgb, var(--goat2-accent-blue) 55%, var(--goat2-ink))",
      }],
    ];

    for (const [token, values] of statusTokens) {
      expect(rootBlock).toContain(`${token}: ${values.root};`);
      expect(darkBlock).toContain(`${token}: ${values.dark};`);
      expect(highContrastBlock).toContain(`${token}: ${values.highContrast};`);
      expect(darkHighContrastBlock).toContain(`${token}: ${values.darkHighContrast};`);
    }

    // Light :root danger tokens and canonical placement (--goat2-danger right above --goat2-danger-border).
    const dangerIdx = rootBlock.indexOf("--goat2-danger: #B51D2B;");
    const dangerBorderIdx = rootBlock.indexOf("--goat2-danger-border: #F2C9C9;");
    expect(dangerIdx).toBeGreaterThan(-1);
    expect(dangerBorderIdx).toBeGreaterThan(dangerIdx);

    // Dark-mode danger tokens lifted for Recessed Precision dark-surface legibility (including disabled destructive buttons).
    const darkDangerIdx = darkBlock.indexOf("--goat2-danger: #FF7B86;");
    const darkDangerBorderIdx = darkBlock.indexOf("--goat2-danger-border: rgb(255 123 134 / 48%);");
    expect(darkDangerIdx).toBeGreaterThan(-1);
    expect(darkDangerBorderIdx).toBeGreaterThan(darkDangerIdx);

    // Dark high-contrast danger tokens.
    expect(darkHighContrastBlock).toContain("--goat2-danger: #FCA5A5;");
    expect(darkHighContrastBlock).toContain("--goat2-danger-border: rgb(252 165 165 / 64%);");
  });

  it("uses higher opacity for disabled danger Button while preserving standard disabled opacity", () => {
    const container = mount(
      <div>
        <Button disabled>Cancel</Button>
        <Button danger disabled>
          Delete bot
        </Button>
        <Button danger>Delete active</Button>
        <Button primary disabled>
          Save
        </Button>
      </div>,
    );

    const buttons = Array.from(container.querySelectorAll<HTMLButtonElement>("button"));
    const [standardDisabled, dangerDisabled, dangerEnabled, primaryDisabled] = buttons;

    expect(standardDisabled?.style.opacity).toBe("0.5");
    expect(dangerDisabled?.style.opacity).toBe("0.65");
    expect(dangerDisabled?.style.color).toBe("var(--goat2-danger, #D83A3A)");
    expect(dangerEnabled?.style.opacity).toBe("1");
    expect(primaryDisabled?.style.opacity).toBe("0.5");
  });

  it("leaves zero raw non-fallback UI hex literals in the 5 providers files", () => {
    const targetFiles = [
      "view.ts",
      "ProviderDetail.tsx",
      "ProvidersMode.tsx",
      "ui.tsx",
      "focus.css",
    ];

    for (const file of targetFiles) {
      const src = readFileSync(path.resolve(import.meta.dirname, file), "utf8");
      const withoutComments = src.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/.*$/gm, "");
      const withoutVarFallbacks = withoutComments.replace(/var\(--goat2-[a-z0-9-]+,\s*[^)]+\)/g, "VAR_TOKEN");
      const rawHexes = withoutVarFallbacks.match(/#[0-9A-Fa-f]{3,8}\b/g);
      expect(rawHexes, `${file} still contains raw non-fallback hexes: ${rawHexes?.join(", ")}`).toBeNull();
    }

    const focusCss = readFileSync(path.resolve(import.meta.dirname, "focus.css"), "utf8");
    expect(focusCss).toContain("outline: 2px solid var(--goat2-focus-ring, #2F6FED) !important;");
  });

  it("maps every DOT_COLOR variant and DotMark/ErrorLine to same-hex CSS variables", () => {
    expect(DOT_COLOR).toEqual({
      green: "var(--goat2-status-ready, #1F9D55)",
      blue: "var(--goat2-status-info, #2F6FED)",
      needs: "var(--signal-needs)",
      red: "var(--goat2-danger, #D83A3A)",
      amber: "var(--goat2-status-warn, #C27A0E)",
      grey: "var(--goat2-status-idle, #B4B4B4)",
    });

    const dots: Dot[] = ["green", "blue", "needs", "red", "amber", "grey"];
    for (const dot of dots) {
      const html = renderToStaticMarkup(<DotMark dot={dot} />);
      expect(html).toContain(`background-color:${DOT_COLOR[dot]}`);
    }

    const errHtml = renderToStaticMarkup(<ErrorLine error="Check failed" />);
    expect(errHtml).toContain("color:var(--goat2-danger, #D83A3A)");
  });

  it("renders UsageSection danger/dimmed bars and direct destructive Delete button with CSS tokens", () => {
    const entries = demoProviderEntries(AT);
    const base = entries.find((entry) => entry.instanceId === "codex-2");
    expect(base).toBeDefined();
    if (!base) return;

    const usageHtml = renderToStaticMarkup(
      <UsageSection
        e={{
          ...base,
          usage: {
            providerInstanceId: base.instanceId,
            checkedAt: AT,
            windows: [
              { id: "low", kind: "session", label: "Session", usedPercent: 90, resetsAt: "2026-11-30T15:00:00.000Z" },
              { id: "passed", kind: "weekly", label: "Weekly", usedPercent: 40, resetsAt: "2026-11-30T11:00:00.000Z" },
            ],
          },
        }}
        now={NOW}
      />,
    );
    expect(usageHtml).toContain("background-color:var(--goat2-danger, #D83A3A)");
    expect(usageHtml).toContain("background-color:var(--goat2-status-idle, #B4B4B4)");

    const container = mount(
      <ProvidersProvider port={makePort(entries)}>
        <ProviderDetail
          entry={base}
          now={NOW}
          onKeptOff={() => {}}
          onRemoved={() => {}}
          onSelect={() => {}}
        />
      </ProvidersProvider>,
    );

    expect(container.querySelector('button[aria-label="More"]')).toBeNull();
    expect(container.querySelector('[role="menu"]')).toBeNull();

    const deleteButton = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
      (btn) => btn.textContent === "Delete account",
    ) ?? null;
    expect(deleteButton).not.toBeNull();
    expect(deleteButton?.style.color).toBe("var(--goat2-danger, #D83A3A)");
  });

  it("renders ProvidersMode refresh error state using --goat2-danger", async () => {
    const entries = demoProviderEntries(AT);
    const failingCall = vi.fn().mockRejectedValue(new Error("Host refresh failed"));
    const hostValue = { client: { setDocumentHidden: () => {} }, now: () => new Date(NOW) } as unknown as HostContextValue;

    const container = mount(
      <HostProvider value={hostValue}>
        <ProvidersProvider port={makePort(entries, failingCall)}>
          <ProvidersMode
            ui={DEFAULT_UI}
            setUi={() => {}}
            top={null}
            rail={null}
            nav={null}
          />
        </ProvidersProvider>
      </HostProvider>,
    );

    const refreshBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Check all providers again"]');
    expect(refreshBtn).not.toBeNull();
    await act(async () => {
      refreshBtn?.click();
      await Promise.resolve();
    });

    // The status is text beside the button (Label in Name), not inside it.
    const statusSpan = container.querySelector<HTMLSpanElement>("[data-providers-check-status]");
    expect(statusSpan?.textContent).toBe("Check failed");
    expect(statusSpan?.style.color).toBe("var(--goat2-danger, #D83A3A)");
  });
});
