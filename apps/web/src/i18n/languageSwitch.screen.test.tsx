// @vitest-environment jsdom
// PRD part6 complete condition 4: switching the language shows the rail, inbox, settings and decision dock in that
// language for GOAT 1's 9 languages (v1 apps/web/gt.config.json:2-3 @916b5ccc). GOAT 1 switched by setting
// document.documentElement.lang once the chosen catalog loaded (src/i18n/runtime.ts activateLocale); this test
// switches the same way and waits for GOAT 2's own catalog to load.
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DOCK_PANELS } from "../dock/deferredDockPanels.tsx";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { SettingsNav } from "../settings/SettingsNav.tsx";
import { UiStore } from "../ui-state/uiState.ts";
import { setGoat2InboxSource, useV1RequestDock, V1InboxScreen, type V1DockRequest } from "../surfaces.ts";
import en from "./translations/en.ts";

// Loaded ahead, as the idle page does (markdownPrewarm.ts).
beforeAll(async () => { await Promise.all(DOCK_PANELS.map((part) => part.preload())); });

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

// Representative non-English locales; 9-locale key/placeholder parity is enforced by catalogs.test.ts & catalogLayout.test.ts.
const SWITCHED_LOCALES = ["ko", "ja"] as const;
type Catalog = Readonly<Record<string, string>>;

const WEB_CATALOGS = import.meta.glob<{ readonly default: Catalog }>("./translations/*.ts", { eager: true });

function catalog(locale: string): Catalog {
  return WEB_CATALOGS["./translations/" + locale + ".ts"]?.default ?? {};
}

function fill(template: string, vars: Record<string, string>): string {
  return template.replace(/\{([A-Za-z0-9_]+)\}/g, (match, name: string) => vars[name] ?? match);
}

function translated(locale: string, key: keyof typeof en, vars: Record<string, string> = {}): string {
  const value = catalog(locale)[key];
  expect(value, locale + " has no " + key).toBeTypeOf("string");
  return fill(value as string, vars);
}

/** Some words are the same in English (de "Threads"); each surface must still change somewhere. */
function expectSomeDiffer(locale: string, keys: ReadonlyArray<keyof typeof en>) {
  const changed = keys.filter((key) => translated(locale, key) !== en[key]);
  expect(changed, locale + ": none of " + keys.join(", ") + " differ from English").not.toEqual([]);
}

async function flush(ms: number) {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

async function waitFor(probe: () => boolean, describeState: () => string, timeoutMs = 3_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!probe()) {
    if (Date.now() > deadline) throw new Error("timed out: " + describeState());
    await flush(10);
  }
}

function inboxLabel(view: HTMLElement): string {
  return view.querySelector("[data-rail-inbox] [aria-label]")?.getAttribute("aria-label") ?? "";
}

/** The rail's inbox entry reads "Inbox", or its waiting form once demo threads ask for the person. */
function inboxLabelMatches(view: HTMLElement, idle: string, waiting: string): boolean {
  const label = inboxLabel(view);
  if (label === idle) return true;
  const [before = "", after = ""] = waiting.split("{count}");
  return (
    label.startsWith(before) &&
    label.endsWith(after) &&
    /^\d+$/.test(label.slice(before.length, label.length - after.length))
  );
}

async function switchLanguage(locale: string) {
  await act(async () => {
    document.documentElement.lang = locale;
    await Promise.resolve();
  });
}

let root: Root | null = null;
let container: HTMLDivElement | null = null;
let client: HostClient | null = null;
let host: FakeHost | null = null;

function mount(node: React.ReactElement): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => root?.render(node));
  return container;
}

beforeEach(() => {
  document.documentElement.lang = "en";
  // jsdom has no FontFaceSet or ResizeObserver; v1's BranchToolbar in the thread canvas listens to both.
  if (!("fonts" in document)) {
    Object.defineProperty(document, "fonts", {
      configurable: true,
      value: { addEventListener() {}, removeEventListener() {}, ready: Promise.resolve() },
    });
  }
  if (typeof window.ResizeObserver === "undefined") {
    Object.defineProperty(window, "ResizeObserver", {
      configurable: true,
      value: class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    });
  }
  window.localStorage.clear();
  Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 1440 });
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: vi.fn().mockImplementation((query: string) => ({
      matches: false, media: query, onchange: null,
      addEventListener: () => {}, removeEventListener: () => {}, addListener: () => {}, removeListener: () => {},
      dispatchEvent: () => true,
    })),
  });
});

afterEach(() => {
  if (root) act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
  client?.close();
  client = null;
  host?.close();
  host = null;
  setGoat2InboxSource(null);
  document.documentElement.lang = "en";
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function DecisionDock({ requests }: { readonly requests: ReadonlyArray<V1DockRequest> }) {
  const [draft, setDraft] = useState("");
  const dock = useV1RequestDock({
    threadId: "t-1",
    openRequests: requests,
    requestItems: {},
    draft,
    setDraft,
    resolve: async () => null,
  });
  return <div data-testid="drawer">{dock.drawer}</div>;
}

const decision: V1DockRequest = {
  requestId: "dec-1",
  runId: null,
  itemId: null,
  kind: "decision",
  summary: "Merge now?",
  options: [
    { id: "merge", label: "Merge", consequence: "Lands immediately" },
    { id: "hold", label: "Hold", consequence: "Waits" },
  ],
};

// The surfaces these tests render are deferred chunks (P4-C); production preloads them after the first frame.
beforeAll(loadDeferredSurfaces);

describe("switching the language translates the rail, inbox, settings and decision dock", () => {
  it.each(SWITCHED_LOCALES)("rail destinations follow the language (%s)", async (locale) => {
    host = new FakeHost(demoWorld());
    client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
    const view = mount(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-05T12:00:00Z") }}>
        <App ui={new UiStore({ mode: "threads", sidebarOpen: true }, null)} scene={null} />
      </HostProvider>,
    );
    const labels = () =>
      Array.from(view.querySelectorAll("button[aria-label], [role=button][aria-label]")).map((b) => b.getAttribute("aria-label") ?? "");
    await waitFor(() => labels().includes(en["nav.threads"]), () => "English rail: " + labels().join(" | "));
    expect(inboxLabelMatches(view, en["nav.inbox"], en["nav.inboxWaitingAria"])).toBe(true);
    expect(labels()).toContain(en["rail.account.triggerAria"]);

    expectSomeDiffer(locale, ["nav.threads", "nav.inbox", "rail.account.triggerAria"]);
    await switchLanguage(locale);
    const threads = translated(locale, "nav.threads");
    const account = translated(locale, "rail.account.triggerAria");
    await waitFor(
      () =>
        labels().includes(threads) &&
        labels().includes(account) &&
        inboxLabelMatches(view, translated(locale, "nav.inbox"), translated(locale, "nav.inboxWaitingAria")),
      () => locale + " rail: " + labels().join(" | "),
    );
  });

  it.each(SWITCHED_LOCALES)("the inbox follows the language (%s)", async (locale) => {
    setGoat2InboxSource({ connected: true, waiting: [], unwatched: [], cards: {}, threads: {} });
    const view = mount(<V1InboxScreen onOpenThread={() => {}} />);
    const search = view.querySelector<HTMLInputElement>("[data-inbox-search]");
    expect(search?.getAttribute("placeholder")).toBe(en["inbox.searchPlaceholder"]);
    expect(view.textContent).toContain(en["inbox.emptyTitle"]);
    expect(view.textContent).toContain(en["inbox.emptyDescription"]);

    expectSomeDiffer(locale, ["inbox.emptyTitle", "inbox.emptyDescription", "inbox.searchPlaceholder"]);
    await switchLanguage(locale);
    const searchPlaceholder = translated(locale, "inbox.searchPlaceholder");
    const empty = translated(locale, "inbox.emptyTitle");
    const emptyDescription = translated(locale, "inbox.emptyDescription");
    await waitFor(
      () =>
        search?.getAttribute("placeholder") === searchPlaceholder &&
        (view.textContent?.includes(empty) ?? false) &&
        (view.textContent?.includes(emptyDescription) ?? false),
      () => locale + " inbox: " + search?.getAttribute("placeholder") + " / " + view.textContent,
    );
    expect(view.textContent).toContain(translated(locale, "inbox.waitingHeader", { count: "0" }));
    expect(view.textContent).toContain(translated(locale, "inbox.filter.decisions"));
  });

  it.each(SWITCHED_LOCALES)("settings follow the language (%s)", async (locale) => {
    const view = mount(<SettingsNav path="/settings/general" onOpen={() => {}} />);
    const input = view.querySelector("input");
    expect(input?.getAttribute("placeholder")).toBe(en["settings.nav.searchPlaceholder"]);
    expect(view.textContent).toContain(en["settings.section.appearance"]);

    expectSomeDiffer(locale, ["settings.nav.searchPlaceholder", "settings.section.appearance"]);
    await switchLanguage(locale);
    const placeholder = translated(locale, "settings.nav.searchPlaceholder");
    const appearance = translated(locale, "settings.section.appearance");
    await waitFor(
      () => input?.getAttribute("placeholder") === placeholder && (view.textContent?.includes(appearance) ?? false),
      () => locale + " settings: " + input?.getAttribute("placeholder") + " / " + view.textContent,
    );
    expect(view.textContent).toContain(translated(locale, "settings.section.memoryStorage"));
  });

  it.each(SWITCHED_LOCALES)("the decision dock follows the language (%s)", async (locale) => {
    const view = mount(<DecisionDock requests={[decision]} />);
    expect(view.textContent).toContain(en["dock.decision.header"]);

    expectSomeDiffer(locale, ["dock.decision.header"]);
    await switchLanguage(locale);
    const header = translated(locale, "dock.decision.header");
    await waitFor(() => view.textContent?.includes(header) ?? false, () => locale + " dock: " + view.textContent);
  });
});
