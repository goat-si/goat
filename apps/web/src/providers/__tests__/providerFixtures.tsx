import { act, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { expect, vi } from "vitest";
import type { HostSettings } from "@goat2/contracts-rs";
import { demoProviderEntries } from "../../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../../host/HostProvider.tsx";
import { DEFAULT_HOST_SETTINGS } from "../../settings/scopedHostSettings.ts";
import { DEFAULT_UI, type UiState } from "../../ui-state/uiState.ts";
import { ProvidersProvider } from "../context.tsx";
import type { HostProviderPort } from "../hostProviderPort.ts";
import { ProviderDetail } from "../ProviderDetail.tsx";
import { ProvidersMode } from "../ProvidersMode.tsx";
import type { ServerProviderEntry } from "../wire.ts";

export const AT = "2026-11-30T11:55:00.000Z";
export const NOW = Date.parse("2026-11-30T12:00:00.000Z");

export function driverEntry(at: string, driver: string): ServerProviderEntry {
  const entry = demoProviderEntries(at).find((e) => e.driver === driver);
  if (!entry) throw new Error("expected " + driver + " entry in demoProviderEntries");
  return entry;
}

/** Default instances use the driver name for both fields. */
export function defaultInstanceConfig(driver: string, config: Record<string, string | null>) {
  return expect.objectContaining({ instanceId: driver, driver, config });
}

export function providerPort(
  call: HostProviderPort["call"],
  subscribe: HostProviderPort["subscribe"] = () => () => {},
): HostProviderPort {
  return {
    call,
    subscribe,
    onRefused: () => () => {},
    watchState: () => () => {},
    watch: () => () => {},
    dispose: vi.fn(),
  };
}

/** One per test. Keep unmount separate for checks made before the container is removed. */
export class ProviderView {
  private root: Root | null = null;
  private host: HTMLDivElement | null = null;

  mount(node: ReactNode, style?: string) {
    const container = document.createElement("div");
    if (style) container.style.cssText = style;
    document.body.appendChild(container);
    this.host = container;
    const root = createRoot(container);
    this.root = root;
    const render = (next: ReactNode) => { act(() => root.render(next)); };
    render(node);
    return { container, render };
  }

  unmount() {
    const root = this.root;
    if (root) act(() => root.unmount());
    this.root = null;
  }

  cleanup() {
    this.unmount();
    this.host?.remove();
    this.host = null;
  }
}

export class DetailView extends ProviderView {
  private readonly now: number;
  private readonly expand: boolean;

  constructor(now: number, expand = false) {
    super();
    this.now = now;
    this.expand = expand;
  }

  mountDetail(
    entry: ServerProviderEntry,
    call: HostProviderPort["call"] = async () => ({}),
    { openDetails = this.expand, onDeleted }: { openDetails?: boolean; onDeleted?: (id: string) => void } = {},
  ) {
    const port = providerPort(call);
    const detail = (next: ServerProviderEntry) => (
      <ProvidersProvider port={port}>
        <ProviderDetail
          entry={next}
          now={this.now}
          onKeptOff={() => {}}
          onRemoved={() => {}}
          {...(onDeleted ? { onDeleted } : {})}
          onSelect={() => {}}
        />
      </ProvidersProvider>
    );
    const { container, render } = this.mount(detail(entry));
    const expand = () => {
      const button = [...container.querySelectorAll("button")].find((btn) => btn.textContent?.includes("Details"))!;
      act(() => button.click());
    };
    if (openDetails) expand();
    return { container, render: (next: ServerProviderEntry) => render(detail(next)), openDetails: expand };
  }
}

export function setInputValue(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

export function useProviderSettings(initial: Partial<UiState> = {}) {
  const [ui, setState] = useState<UiState>(() => ({ ...DEFAULT_UI, mode: "settings", ...initial }));
  const setUi = (patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) =>
    setState((prev) => ({ ...prev, ...(typeof patch === "function" ? patch(prev) : patch) }));
  return { ui, setUi };
}

export function ProviderSettingsPage({ host, port }: { host: () => HostContextValue; port: HostProviderPort }) {
  const state = useProviderSettings();
  return (
    <HostProvider value={host()}>
      <ProvidersProvider port={port}>
        <ProvidersMode {...state} top={null} rail={null} nav={null} />
      </ProvidersProvider>
    </HostProvider>
  );
}

export function listPort(entries: ServerProviderEntry[], call: HostProviderPort["call"]) {
  return providerPort(call, (listener) => {
    listener(entries);
    return () => {};
  });
}

export function mountProviderList(view: ProviderView, entries = demoProviderEntries(AT)) {
  const port = listPort(entries, vi.fn(async () => ({})));
  const settings: HostSettings = { ...DEFAULT_HOST_SETTINGS, providerOrder: [] };
  const updateSettings = vi.fn(async () => ({ ok: true }));
  const client = {
    setDocumentHidden: () => {},
    watchSettings: (cb: (s: HostSettings | null) => void) => {
      cb(settings);
      return () => {};
    },
    updateSettings,
  };
  const host = () => ({ client, now: () => new Date(AT) } as unknown as HostContextValue);
  view.mount(<ProviderSettingsPage host={host} port={port} />, "display:flex;height:760px;width:960px");
  return { updateSettings };
}

export const rowIds = (scope: ParentNode = document) =>
  [...scope.querySelectorAll<HTMLElement>("[data-providers-list] [data-provider-row]")].map((row) => row.dataset.providerRow);

// Chromium can fire resize after viewport() resolves. dnd-kit cancels a press on resize.
export async function setProviderViewport(page: { viewport(width: number, height: number): Promise<void> }) {
  if (window.innerWidth === 1000 && window.innerHeight === 800) return;
  const resized = new Promise<void>((resolve) => window.addEventListener("resize", () => resolve(), { once: true }));
  await page.viewport(1000, 800);
  await resized;
}

const center = (el: Element) => {
  const r = el.getBoundingClientRect();
  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
};

export async function dragProvider(grip: HTMLElement, destination: Element) {
  const start = center(grip);
  const target = center(destination);
  const pointer = (element: EventTarget, type: string, y: number) =>
    element.dispatchEvent(new PointerEvent(type, {
      bubbles: true, cancelable: true, clientX: start.x, clientY: y, pointerId: 1, isPrimary: true,
      button: 0, buttons: type === "pointerup" ? 0 : 1, pointerType: "mouse",
    }));
  await act(async () => { pointer(grip, "pointerdown", start.y); });
  // Past the 6px activation distance, then onto the destination row in steps, then drop.
  for (let i = 1; i <= 10; i++) {
    await act(async () => {
      pointer(document, "pointermove", start.y + ((target.y - start.y) * i) / 10);
      await new Promise((resolve) => requestAnimationFrame(resolve));
    });
  }
  await act(async () => { pointer(document, "pointerup", target.y); });
}
