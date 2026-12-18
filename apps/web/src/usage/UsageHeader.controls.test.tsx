// @vitest-environment jsdom
// The Usage header's controls share one grammar: the view switch and the provider filter sit in the same recessed
// segmented tray at the same height, and the filter keeps its place (disabled) when there is only one provider.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import type { UsageProviderKind } from "@goat2/contracts";
import { UsageHeader } from "./UsageHeader.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
});

function renderHeader(presentProviders: ReadonlyArray<UsageProviderKind>, hidden: ReadonlyArray<UsageProviderKind> = []) {
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  act(() =>
    root.render(
      <UsageHeader
        loading={false}
        reportingCount={presentProviders.length}
        eligibleCount={presentProviders.length}
        totalTokens={12_000}
        threadCount={3}
        tab="remaining"
        onTabChange={() => {}}
        presentProviders={presentProviders}
        hiddenProviders={new Set(hidden)}
        onToggleProvider={() => {}}
        onClearProviderFilters={() => {}}
        refreshing={false}
        onRefresh={() => {}}
      />,
    ),
  );
  cleanup = () => {
    act(() => root.unmount());
    el.remove();
  };
  return el;
}

const classes = (el: Element | null | undefined) => new Set((el?.getAttribute("class") ?? "").split(/\s+/).filter(Boolean));

function controls(el: HTMLElement) {
  const strip = el.querySelector<HTMLElement>("[data-usage-header-controls]")!;
  const view = strip.querySelector<HTMLElement>('[data-slot="toggle-group"]')!;
  const filterTray = strip.querySelector<HTMLElement>("[data-usage-provider-filter-tray]")!;
  const filter = strip.querySelector<HTMLButtonElement>("[data-usage-provider-filter]")!;
  const refresh = strip.querySelector<HTMLButtonElement>('button[aria-label="Refresh provider limits"]')!;
  return { strip, view, filterTray, filter, refresh };
}

it("puts the view switch and the provider filter in the same segmented tray grammar", () => {
  const el = renderHeader(["codex", "claude", "grok"]);
  const { strip, view, filterTray, filter, refresh } = controls(el);
  expect([...strip.children]).toEqual([view, filterTray, refresh]);

  // Same recessed tray.
  for (const token of ["rounded-lg", "bg-input/40", "p-0.5"]) {
    expect(classes(view).has(token), `view ${token}`).toBe(true);
    expect(classes(filterTray).has(token), `filter tray ${token}`).toBe(true);
  }
  // Same segment inside it: height, radius, type size and muted resting ink, no outline border.
  const segment = view.querySelector('[data-slot="toggle"]');
  for (const token of ["h-6", "rounded-md", "text-xs", "border-transparent", "text-muted-foreground"]) {
    expect(classes(segment).has(token), `segment ${token}`).toBe(true);
    expect(classes(filter).has(token), `filter ${token}`).toBe(true);
  }
  expect(classes(filter).has("border-input")).toBe(false);
  expect(filter.disabled).toBe(false);
  expect(filter.textContent).toContain("All providers");
});

it("keeps the provider filter in its place, disabled, with a single provider", () => {
  const el = renderHeader(["codex"]);
  const { strip, view, filterTray, filter, refresh } = controls(el);
  expect([...strip.children]).toEqual([view, filterTray, refresh]);
  expect(filter.disabled).toBe(true);
});

it("leaves the provider filter enabled while a filter hides a provider", () => {
  const el = renderHeader(["codex"], ["codex"]);
  expect(controls(el).filter.disabled).toBe(false);
});
