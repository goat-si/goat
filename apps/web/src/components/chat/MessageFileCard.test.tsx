// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { emptyState } from "../../host/store.ts";
import { TimelineThreadContext } from "../../timeline/threadContext.ts";
import type { ChatFileAttachment } from "../../types.ts";
import { MessageFileCard } from "./MessageFileCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NAME = "3. 팀 서약서_작성본.hwp";
const FILE = { type: "file", id: "att-1", name: NAME, mimeType: "application/octet-stream", sizeBytes: 112_640 } as ChatFileAttachment;
const minted = { ok: true, value: { assetUrl: { relativeUrl: "/api/assets/token/file", expiresAt: Date.now() + 60_000 } } };

let unmount = () => {};
const command = vi.fn();
const onOpen = vi.fn();
const downloads: string[] = [];

function mount(file: ChatFileAttachment = FILE) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const state = emptyState();
  const client = { command, getSnapshot: () => state, getStatus: () => "ready", subscribe: () => () => {}, start: () => {}, stop: () => {}, setDocumentHidden: () => {} } as unknown as HostClient;
  act(() => {
    root.render(
      createElement(HostProvider, {
        value: { client } as never,
        children: createElement(
          TimelineThreadContext.Provider,
          { value: "thr_1" },
          createElement(MessageFileCard, { file, theme: "light", onOpen }),
        ),
      }),
    );
  });
  unmount = () => {
    act(() => root.unmount());
    container.remove();
  };
  const card = container.querySelector<HTMLElement>("[data-message-file-card]")!;
  const button = (label: RegExp) => [...card.querySelectorAll("button")].find((b) => label.test(b.getAttribute("aria-label") ?? ""));
  const press = async (label: RegExp) => {
    await act(async () => {
      button(label)!.click();
      await vi.waitFor(() => expect(card.dataset.fileState).not.toBe("saving"));
    });
  };
  return { card, button, press };
}

beforeEach(() => {
  command.mockReset().mockResolvedValue(minted);
  onOpen.mockReset();
  downloads.length = 0;
  URL.createObjectURL = vi.fn(() => "blob:saved");
  URL.revokeObjectURL = vi.fn();
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
    downloads.push(this.download);
  });
});

afterEach(() => {
  unmount();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("a file of a reply", () => {
  it("shows its name, type and size, opens, and saves under its own name", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response("hwp bytes")));
    const { card, button, press } = mount();
    expect(card.textContent).toContain(NAME);
    expect(card.textContent).toMatch(/HWP · 11\d.*KB/);
    act(() => button(/^(?!Download).*서약서/)!.click());
    expect(onOpen).toHaveBeenCalledOnce();
    await press(/Download/);
    expect(command).toHaveBeenCalledWith({ type: "create_asset_url", threadId: "thr_1", attachmentId: "att-1" });
    expect(downloads).toEqual([NAME]);
  });

  it("offers a retry when the computer cannot be reached, and saves on the next try", async () => {
    vi.stubGlobal("fetch", vi.fn().mockRejectedValueOnce(new TypeError("offline")).mockResolvedValue(new Response("x")));
    const { card, press } = mount();
    await press(/Download/);
    expect(card.dataset.fileState).toBe("failed");
    expect(card.querySelector("[role=status]")?.textContent).toBe("Could not save. Try again.");
    await press(/again/);
    expect(card.dataset.fileState).toBe("idle");
    expect(downloads).toEqual([NAME]);
  });

  it("says when the file is gone and stops offering it", async () => {
    command.mockResolvedValue({ ok: false, error: { reason: "attachment_not_found", message: "gone" } });
    const { card, button, press } = mount();
    await press(/Download/);
    expect(card.dataset.fileState).toBe("gone");
    expect(card.textContent).toContain("This file is no longer on the computer.");
    expect(button(/Download|again/)).toBeUndefined();
    expect(downloads).toEqual([]);
  });

  it("shows a card for a type nobody knows and for a name without one", () => {
    expect(mount({ ...FILE, name: "data.zzz" }).card.textContent).toContain("ZZZ · ");
    unmount();
    expect(mount({ ...FILE, name: "LICENSE" }).card.textContent).toMatch(/^LICENSE\s*11\d/);
  });
});
