// @vitest-environment jsdom
import { act, createElement, useSyncExternalStore } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type FakeClient = { uploadHttpBase: string | null; subscribe: (listener: () => void) => () => void; getSnapshot: () => { connection: string }; notify: () => void };

function createFakeClient(): FakeClient {
  const listeners = new Set<() => void>();
  const snapshot = { connection: "open" };
  return {
    uploadHttpBase: null,
    subscribe: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    getSnapshot: () => snapshot,
    notify: () => { for (const listener of listeners) listener(); },
  };
}

const fake = vi.hoisted(() => ({ client: null as unknown }));

vi.mock("./host/HostProvider.tsx", () => ({
  useClient: () => fake.client,
  useHostSelector: <T,>(select: (snapshot: { connection: string }) => T) => {
    const client = fake.client as FakeClient;
    return useSyncExternalStore(client.subscribe, () => select(client.getSnapshot()));
  },
}));
vi.mock("./timeline/hostItems", () => ({ installTimelineHost: () => () => {} }));
vi.mock("./state/attachments", () => ({ attachmentUploadAvailable: () => true, subscribeAttachmentUploadAvailability: () => () => {} }));

const { useComposerAttachmentUploads } = await import("./useComposerAttachmentUploads.ts");

let uploads: ReturnType<typeof useComposerAttachmentUploads>;
function Probe() {
  uploads = useComposerAttachmentUploads({ threadId: "thread-1" });
  return createElement("span", { "data-available": String(uploads.available) });
}

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  setWebLocaleForTest(null);
});

describe("useComposerAttachmentUploads transport", () => {
  it("turns uploads on when the client gains an upload address while the connection stays open", () => {
    const client = createFakeClient();
    fake.client = client;
    act(() => root.render(createElement(Probe)));
    expect(host.querySelector("span")?.getAttribute("data-available")).toBe("false");

    // A transport swap: the client notifies, the connection was and stays open, only the upload address changes.
    act(() => {
      client.uploadHttpBase = "http://127.0.0.1:4100";
      client.notify();
    });
    expect(host.querySelector("span")?.getAttribute("data-available")).toBe("true");

    act(() => {
      client.uploadHttpBase = null;
      client.notify();
    });
    expect(host.querySelector("span")?.getAttribute("data-available")).toBe("false");
  });

  it("says why a file was refused in the interface language", async () => {
    await loadWebLocale("ko");
    fake.client = createFakeClient();
    act(() => root.render(createElement(Probe)));
    const refuse = (locale: "en" | "ko", name: string, content: string, type: string) => {
      act(() => { setWebLocaleForTest(locale); uploads.add([new File(content ? [content] : [], name, { type })]); });
      return uploads.items.find((item) => item.name === name)?.reason;
    };
    expect(refuse("en", "en.txt", "", "text/plain")).toBe("'en.txt' is empty or could not be read.");
    expect(refuse("en", "en.avif", "x", "image/avif")).toBe("'en.avif' is not a supported image type. Attach GIF, HEIC, HEIF, JPEG, PNG, or WebP images.");
    expect(refuse("en", "en.md", "x", "text/markdown")).toBe("Attachments are unavailable.");
    expect(refuse("ko", "ko.txt", "", "text/plain")).toBe("'ko.txt'이(가) 비어 있거나 읽을 수 없어요.");
    expect(refuse("ko", "ko.avif", "x", "image/avif")).toBe("'ko.avif'은(는) 지원하지 않는 이미지 형식이에요. GIF, HEIC, HEIF, JPEG, PNG, WebP 이미지를 첨부해 주세요.");
    expect(refuse("ko", "ko.md", "x", "text/markdown")).toBe("지금은 파일을 첨부할 수 없어요.");
  });
});
