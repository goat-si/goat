// @vitest-environment jsdom
import { act, createElement, useSyncExternalStore } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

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

vi.mock("../../../host/HostProvider.tsx", () => ({
  useClient: () => fake.client,
  useHostSelector: <T,>(select: (snapshot: { connection: string }) => T) => {
    const client = fake.client as FakeClient;
    return useSyncExternalStore(client.subscribe, () => select(client.getSnapshot()));
  },
}));
vi.mock("./timeline/hostItems", () => ({ installTimelineHost: () => () => {} }));
vi.mock("../state/attachments", () => ({ attachmentUploadAvailable: () => true, subscribeAttachmentUploadAvailability: () => () => {} }));

const { useComposerAttachmentUploads } = await import("./useComposerAttachmentUploads.ts");

function Probe() {
  const uploads = useComposerAttachmentUploads({ threadId: "thread-1" });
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
});
