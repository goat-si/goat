// @vitest-environment jsdom
// The html.render surfaces (inline card, its full-screen dialog and the document's link toast) speak the reader's
// language like the live-html ones (LiveVisualFrame) do, instead of hard-coded English.
import type { EnvironmentId } from "@goat2/contracts";
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index.ts";
import ko from "../../../../i18n/translations/ko.ts";
import { getSharedWidgetViewportLru } from "../../goat2/timeline/widgetViewportLru.ts";
import { TimelineThreadContext } from "../../goat2/timeline/threadContext.ts";
import { HtmlRenderFrame } from "../../../components/chat/HtmlRenderFrame.tsx";
import { HtmlRenderDialog } from "../../../components/chat/HtmlRenderDialog.tsx";
import { V1I18n } from "../../goat2/i18n.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const docBehavior = vi.hoisted(() => ({ runtimeError: null as string | null }));

vi.mock("../../../components/files/BrowserDocumentFrame", async () => {
  const { createElement: h, useEffect, useRef } = await import("react");
  return {
    HtmlRenderDocument: (props: {
      readonly src: string;
      readonly title: string;
      readonly onRuntimeError?: (err: { kind: "runtime"; message: string }) => void;
    }) => {
      // Reports one runtime error once, like a page that throws on load.
      const reported = useRef(false);
      const { onRuntimeError } = props;
      useEffect(() => {
        if (reported.current || docBehavior.runtimeError === null) return;
        reported.current = true;
        onRuntimeError?.({ kind: "runtime", message: docBehavior.runtimeError });
      }, [onRuntimeError]);
      return h("iframe", { src: props.src, title: props.title, "data-testid": "html-render-doc" });
    },
  };
});

class NoopResizeObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
}

const catalog = (key: string): string => {
  const value = (ko as Record<string, string>)[key];
  if (value === undefined) throw new Error("missing ko key " + key);
  return value;
};

function fakeHost(mint: boolean): HostClient {
  return {
    subscribe: () => () => {},
    getSnapshot: () => ({ connection: "open", disconnectCount: 0 }),
    setDocumentHidden() {},
    watchArtifacts: () => () => {},
    command: vi.fn(async () =>
      mint
        ? { ok: true, value: { assetUrl: { relativeUrl: "/api/assets/tok-1", expiresAt: Date.now() + 3_600_000 } } }
        : { ok: false, error: "unavailable" },
    ),
  } as unknown as HostClient;
}

let root: Root;
let container: HTMLDivElement;
let seq = 0;

const flush = async () => {
  for (let i = 0; i < 5; i++) await act(async () => {});
};

async function mount(client: HostClient, element: ReactElement) {
  await act(async () => {
    root.render(
      createElement(HostProvider, {
        value: { client, now: () => new Date(), desktop: false, build: null },
        children: createElement(V1I18n, null, createElement(TimelineThreadContext.Provider, { value: "thread-1" }, element)),
      }),
    );
  });
  await flush();
}

function frame() {
  seq += 1;
  return createElement(HtmlRenderFrame, {
    environmentId: "env-1" as EnvironmentId,
    htmlRender: { attachmentId: `att-i18n-${seq}`, title: "Sales" },
    threadRef: undefined,
  });
}

beforeEach(async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  vi.stubGlobal("ResizeObserver", NoopResizeObserver);
  docBehavior.runtimeError = null;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  setWebLocaleForTest(null);
  vi.unstubAllGlobals();
});

it("localizes the html.render toolbar and runtime error banner in Korean", async () => {
  docBehavior.runtimeError = "boom";
  await mount(fakeHost(true), frame());
  expect(container.querySelector("[data-testid=html-render-doc]")).not.toBeNull();
  expect(container.querySelector("[data-visual-toolbar] button")?.getAttribute("aria-label")).toBe(catalog("chat.visualFullScreen"));
  const banner = container.querySelector("[data-visual-error-banner]");
  expect(banner?.textContent).toContain(catalog("chat.visualError").replace("{error}", "boom"));
  expect(banner?.textContent).toContain(catalog("chat.visualFix"));
  expect(banner?.querySelector("button[aria-label]")?.getAttribute("aria-label")).toBe(catalog("chat.visualDismiss"));
});

it("localizes the html.render load failure in Korean", async () => {
  await mount(fakeHost(false), frame());
  expect(container.textContent).toBe(catalog("chat.visualLoadFailed").replace("{title}", "Sales"));
});

it("localizes the html.render dehydrated placeholder in Korean", async () => {
  const lru = getSharedWidgetViewportLru();
  const releases = Array.from({ length: lru.maxActive }, (_, index) =>
    lru.register({ id: `pinned-i18n-${index}`, element: null, pinned: true, onActiveChange: () => {} }),
  );
  try {
    await mount(fakeHost(true), frame());
    expect(container.querySelector("[data-visual-dehydrated=true]")?.textContent).toBe("Sales" + catalog("chat.visualRestore"));
  } finally {
    await act(async () => {
      for (const release of releases) release();
    });
  }
});

it("localizes the html.render full-screen dialog controls in Korean", async () => {
  await mount(
    fakeHost(true),
    createElement(HtmlRenderDialog, {
      src: "/api/assets/tok-1",
      htmlRender: { attachmentId: "att-dialog", title: "Sales" },
      onClose: () => {},
    }),
  );
  const labels = [...document.querySelectorAll("button[aria-label]")].map((el) => el.getAttribute("aria-label"));
  for (const key of ["previewSessions.close", "browser.preview.zoomOut", "browser.preview.resetZoom", "browser.preview.zoomIn"]) {
    expect(labels).toContain(catalog(key));
  }
  expect(document.body.textContent).toContain(catalog("chat.visualExpandedTitle").replace("{title}", "Sales"));
});
