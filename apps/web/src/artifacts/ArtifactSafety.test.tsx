// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ArtifactRecord, ArtifactVersionRecord } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { seedDemoArtifactGallery } from "../host/fakeArtifacts.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import {
  readConfirmDialogState,
  resetConfirmDialogForTests,
  respondToConfirmDialog,
  subscribeConfirmDialogHost,
} from "../confirmDialog.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { ArtifactsMode } from "./ArtifactsMode.tsx";
import { ArtifactViewer } from "./ArtifactViewer.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: (query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    }),
  });
}
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}

const version = (n: number) => ({ version: n, pinned: false }) as unknown as ArtifactVersionRecord;

class FakeArtifactHost implements Transport {
  state: ConnectionState = "open";
  readonly versions = [version(2), version(1)];
  readonly record: ArtifactRecord;
  readonly texts: Record<number, string>;
  constructor(record: ArtifactRecord, texts: Record<number, string>) {
    this.record = record;
    this.texts = texts;
  }
  private readonly frames = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame): void {
    const reply = (value: Record<string, unknown>) =>
      queueMicrotask(() => {
        for (const cb of this.frames) {
          cb({ type: "command_result", reqId: (frame as { reqId: string }).reqId, ok: true, value } as HostFrame);
        }
      });
    if (frame.type === "artifact_get") {
      reply({ artifactDetail: { artifact: this.record, versions: this.versions } });
    } else if (frame.type === "artifact_read_text") {
      const n = frame.version ?? this.record.latestVersion;
      reply({ artifactText: { artifact: this.record, version: version(n), text: this.texts[n] ?? "" } });
    }
  }
  onFrame(cb: (frame: HostFrame) => void) {
    this.frames.add(cb);
    return () => {
      this.frames.delete(cb);
    };
  }
  onState() {
    return () => {};
  }
  close() {
    this.state = "closed";
  }
}

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  resetConfirmDialogForTests();
  document.body.innerHTML = "";
  vi.useRealTimers();
  vi.restoreAllMocks();
});

async function flush() {
  for (let i = 0; i < 6; i += 1) {
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
  }
}

function makeEscape(opts: { isComposing?: boolean; keyCode?: number } = {}) {
  const event = new KeyboardEvent("keydown", {
    key: "Escape",
    bubbles: true,
    cancelable: true,
    isComposing: opts.isComposing ?? false,
  });
  if (opts.keyCode !== undefined) {
    Object.defineProperty(event, "keyCode", { value: opts.keyCode, configurable: true });
  }
  return event;
}

async function renderViewer() {
  const record = {
    artifactId: "art_1",
    title: "Architecture Notes",
    kind: "markdown",
    latestVersion: 2,
    threadId: "thr_1",
    capabilities: { storage: false },
  } as unknown as ArtifactRecord;
  const client = new HostClient(
    new FakeArtifactHost(record, { 1: "# v1", 2: "# v2" }),
    { outbox: memoryStorage(), cache: null, demo: null },
  );
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      createElement(ArtifactViewer, {
        client,
        artifact: { artifactId: "art_1", machine: null },
        record,
        machineLabel: null,
        placement: "well",
        confirmDelete: async () => false,
        renderMarkdown: (text: string) => createElement("div", { "data-rendered": "" }, text),
      }),
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
    client.close();
  };
  await flush();
  return container;
}

describe("ArtifactViewer safety: deferred blob revoke, IME Escape, More menu & workspace-save dismissal (PR-031)", () => {
  it("defers URL.revokeObjectURL after download click so WebKit/Safari finishes reading the blob", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const createObjectURL = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:goat2-artifact-test");
    const revokeObjectURL = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
    const linkClick = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});

    const c = await renderViewer();
    const downloadBtn = c.querySelector<HTMLButtonElement>("[data-artifact-download]")!;
    act(() => {
      downloadBtn.click();
    });
    await flush();

    expect(createObjectURL).toHaveBeenCalledTimes(1);
    expect(linkClick).toHaveBeenCalledTimes(1);
    // Must NOT revoke synchronously on the same tick as click().
    expect(revokeObjectURL).not.toHaveBeenCalled();

    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:goat2-artifact-test");
  });

  it("ignores IME Escape in inline rename and cancels cleanly on real Escape", async () => {
    const c = await renderViewer();
    const title = c.querySelector<HTMLElement>("[data-artifact-title]")!;
    act(() => {
      title.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    });
    const input = c.querySelector<HTMLInputElement>("[data-artifact-rename-input]")!;
    expect(input).not.toBeNull();

    act(() => {
      input.dispatchEvent(makeEscape({ isComposing: true }));
      input.dispatchEvent(makeEscape({ isComposing: false, keyCode: 229 }));
    });
    expect(c.querySelector("[data-artifact-rename-input]")).not.toBeNull();

    const realEsc = makeEscape();
    act(() => {
      input.dispatchEvent(realEsc);
    });
    expect(realEsc.defaultPrevented).toBe(true);
    expect(c.querySelector("[data-artifact-rename-input]")).toBeNull();
  });

  it("dismisses More menu on outside pointerdown and IME-safe Escape with summary focus restoration, and closes save-path form on Escape", async () => {
    const outside = document.createElement("button");
    outside.textContent = "Outside";
    document.body.appendChild(outside);

    const c = await renderViewer();
    const details = c.querySelector<HTMLDetailsElement>("details.artifact-actions-menu")!;
    const summary = details.querySelector<HTMLElement>("summary")!;

    // Open More menu.
    act(() => {
      details.open = true;
      details.dispatchEvent(new Event("toggle"));
    });
    expect(details.open).toBe(true);

    // Outside pointerdown closes More menu.
    act(() => {
      outside.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, cancelable: true }));
    });
    expect(details.open).toBe(false);

    // Re-open More menu; IME Escape keeps it open; real Escape closes it and restores summary focus.
    act(() => {
      details.open = true;
      details.dispatchEvent(new Event("toggle"));
    });
    const saveWorkspaceBtn = details.querySelector<HTMLButtonElement>("[data-artifact-save-workspace]")!;
    saveWorkspaceBtn.focus();

    act(() => {
      saveWorkspaceBtn.dispatchEvent(makeEscape({ isComposing: true }));
      saveWorkspaceBtn.dispatchEvent(makeEscape({ isComposing: false, keyCode: 229 }));
    });
    expect(details.open).toBe(true);

    const realEsc = makeEscape();
    act(() => {
      saveWorkspaceBtn.dispatchEvent(realEsc);
    });
    expect(realEsc.defaultPrevented).toBe(true);
    expect(details.open).toBe(false);
    expect(document.activeElement).toBe(summary);

    // Open Save-to-workspace path form; IME Escape keeps it open; real Escape closes it cleanly.
    act(() => {
      saveWorkspaceBtn.click();
    });
    const pathForm = c.querySelector<HTMLFormElement>("form.artifact-delete-confirm")!;
    const pathInput = pathForm.querySelector<HTMLInputElement>("input")!;
    expect(pathInput).not.toBeNull();

    act(() => {
      pathInput.dispatchEvent(makeEscape({ isComposing: true }));
      pathInput.dispatchEvent(makeEscape({ isComposing: false, keyCode: 229 }));
    });
    expect(c.querySelector("form.artifact-delete-confirm")).not.toBeNull();

    const savePathEsc = makeEscape();
    act(() => {
      pathInput.dispatchEvent(savePathEsc);
    });
    expect(savePathEsc.defaultPrevented).toBe(true);
    expect(c.querySelector("form.artifact-delete-confirm")).toBeNull();
  });
});

describe("ArtifactsMode search IME Escape and bulk-delete confirm snapshot safety (PR-031)", () => {
  it("ignores IME Escape in search input, guards duplicate bulk-delete confirms, and deletes only the confirmed snapshot", async () => {
    let confirmOpens = 0;
    const unsubConfirm = subscribeConfirmDialogHost(() => {
      if (readConfirmDialogState().status === "confirming") confirmOpens += 1;
    });

    const host = new FakeHost(demoWorld(), { now: () => "2026-12-12T00:00:00.000Z" });
    seedDemoArtifactGallery(host.enableArtifacts(), Date.parse("2026-12-12T00:00:00.000Z"));
    const deletedIds: string[] = [];
    const origSend = host.send.bind(host);
    host.send = (frame: ClientFrame) => {
      if (frame.type === "artifact_delete") {
        deletedIds.push(frame.artifactId);
      }
      origSend(frame);
    };
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "artifacts-gallery" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date("2026-12-12T00:00:00.000Z"), desktop: false, build: null }}>
          <ArtifactsMode
            top={null}
            rail={null}
            projectTitle={() => null}
            now={() => new Date("2026-12-12T00:00:00.000Z")}
          />
        </HostProvider>,
      );
    });
    cleanup = () => {
      unsubConfirm();
      act(() => root.unmount());
      container.remove();
      client.close();
    };
    await flush();

    // 1. Search input ignores IME Escape (isComposing / keyCode 229) and clears on real Escape.
    const search = container.querySelector<HTMLInputElement>("[data-artifacts-search]")!;
    expect(search).not.toBeNull();
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(search, "plan");
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(search.value).toBe("plan");

    act(() => {
      search.dispatchEvent(makeEscape({ isComposing: true }));
      search.dispatchEvent(makeEscape({ isComposing: false, keyCode: 229 }));
    });
    expect(search.value).toBe("plan");

    const clearEsc = makeEscape();
    act(() => {
      search.dispatchEvent(clearEsc);
    });
    expect(clearEsc.defaultPrevented).toBe(true);
    expect(search.value).toBe("");

    // 2. Bulk delete: select first artifact, click Delete twice -> single confirm; toggle second while confirming -> only first deleted!
    const selectToggle = container.querySelector<HTMLButtonElement>("[data-artifacts-select-mode]")!;
    act(() => selectToggle.click());
    await flush();
    const checkboxes = Array.from(container.querySelectorAll<HTMLInputElement>("[data-artifact-select]"));
    expect(checkboxes.length).toBeGreaterThanOrEqual(2);
    const firstRowId = checkboxes[0]!.closest(".artifact-list-select-row")!.querySelector<HTMLElement>("[data-artifact-row]")!.getAttribute("data-artifact-row")!;

    act(() => checkboxes[0]!.click());
    const bulkDeleteBtn = container.querySelector<HTMLButtonElement>("[data-artifacts-bulk-delete]")!;
    act(() => bulkDeleteBtn.click());
    expect(readConfirmDialogState().status).toBe("confirming");
    expect(confirmOpens).toBe(1);
    expect(bulkDeleteBtn.disabled).toBe(true);
    // Second click while confirm dialog is open must not queue a duplicate confirm.
    act(() => bulkDeleteBtn.click());
    expect(confirmOpens).toBe(1);

    // Toggle a second artifact checkbox while the confirm dialog is open.
    act(() => checkboxes[1]!.click());

    // Confirm the original deletion of 1 artifact -> ONLY the confirmed snapshot (firstRowId) is deleted.
    act(() => respondToConfirmDialog(true));
    await flush();
    expect(deletedIds).toEqual([firstRowId]);
    // Second newly selected artifact must stay checked (not wiped by deleting the first).
    expect(checkboxes[1]!.checked).toBe(true);
  });
});
