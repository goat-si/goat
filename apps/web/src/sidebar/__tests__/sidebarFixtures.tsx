import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { OfflineTransport } from "../../host/transport.ts";
import { V1I18n } from "../../i18n.tsx";
import { installPalettePort, type PaletteHostPort } from "../../palette/palettePort.ts";
import type { Goat2SidebarCard } from "../cardShell.ts";
import { makeCard } from "../testing/projectViewFixtures.ts";
import type { ThreadSidebarListProps } from "../ThreadSidebarList.tsx";

export function sidebarCard(id: string, title: string, updatedAt: string) {
  const card = makeCard(id, { title, updatedAt, projectId: null });
  return { ...card, botId: null, engine: { ...card.engine, cwd: "/Users/dev/goat2" }, appliedSeq: 1 };
}

export function cardsById<T extends Goat2SidebarCard>(...cards: T[]): Record<string, T> {
  return Object.fromEntries(cards.map((card) => [card.id, card]));
}

export function indexedCards(baseMs: number) {
  return (id: string, title: string, index: number, overrides: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard => {
    const card = {
      ...sidebarCard(id, title, new Date(baseMs - index * 1000).toISOString()),
      engineRef: null,
      children: { running: 0, waiting: 0, total: 0 },
      followUpMode: "followup",
      epoch: "e1",
      cardSeq: 1,
      ...overrides,
    };
    return card;
  };
}

export function installSidebarDom(mode: "missing" | "replace" = "missing") {
  if (mode === "replace" || typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  if (mode === "replace" || typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element === "undefined") return;
  if (mode === "replace" || typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
  if (mode === "replace" || typeof Element.prototype.scrollIntoView !== "function") {
    Element.prototype.scrollIntoView = () => {};
  }
}

export function sidebarRoot(height?: number) {
  const container = document.createElement("div");
  if (height !== undefined) container.style.height = `${height}px`;
  document.body.appendChild(container);
  const root = createRoot(container);
  return {
    container,
    render(node: ReactNode) {
      act(() => root.render(node));
    },
    unmount(close?: () => void) {
      act(() => root.unmount());
      close?.();
      container.remove();
    },
  };
}

export function offlineSidebarClient() {
  return new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
}

export function sidebarTree(client: HostClient, children: ReactNode, now = () => new Date("2026-11-30T12:10:00.000Z")) {
  return (
    <V1I18n>
      <HostProvider value={{ client, now, desktop: false, build: null }}>{children}</HostProvider>
    </V1I18n>
  );
}

export function sidebarListProps(
  props: Pick<ThreadSidebarListProps, "cards"> & Partial<ThreadSidebarListProps>,
): ThreadSidebarListProps {
  const noop = () => {};
  return {
    activeThreadId: null,
    foldOpen: true,
    onFoldOpenChange: noop,
    snoozedOpen: false,
    onSnoozedOpenChange: noop,
    onOpenThread: noop,
    onPin: noop,
    onUnpin: noop,
    onReorderPinned: async () => true,
    onRename: noop,
    onSettle: noop,
    onUnsettle: noop,
    onSnooze: noop,
    onUnsnooze: noop,
    onSetAutoSettle: noop,
    onArchive: noop,
    onRegenerateTitle: noop,
    onDelete: noop,
    onError: noop,
    onMarkThreadsRead: async () => new Set<string>(),
    providers: null,
    ...props,
  };
}

export function installSidebarSearch(cards: PaletteHostPort["cards"], searcher: PaletteHostPort["searcher"]) {
  installPalettePort({
    browse: async () => ({ error: { message: "unused" } }),
    openProjectFolder: async () => ({ error: "unused" }),
    cards,
    openThread: () => {},
    openNewThread: () => {},
    openBot: () => {},
    projectsUnavailable: () => null,
    connected: true,
    bots: [],
    searcher,
  });
}

export function typeSearch(input: HTMLInputElement, query: string) {
  return act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, query);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

export function pressSearchKeys(input: HTMLInputElement, ...keys: string[]) {
  return act(async () => {
    for (const key of keys) {
      input.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    }
  });
}
