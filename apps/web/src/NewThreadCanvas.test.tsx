// @vitest-environment jsdom
import { act, createElement, Fragment } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project as WireProject } from "@goat2/contracts-rs";
import type { ThreadId } from "@goat2/contracts";
import { toastManager } from "./components/ui/toast";
import { useRightPanelStore } from "./rightPanelStore";
import { HostClient } from "./host/client";
import { HostProvider } from "./host/HostProvider";
import { memoryStorage } from "./host/outbox";
import { OfflineTransport } from "./host/transport";
import { NEW_THREAD_COMPOSER, publishMainComposer } from "./threads/mainComposer";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { NewThreadCanvas } from "./NewThreadCanvas";
import { __resetNewThreadDraftForTests, GOAT2_NEW_THREAD_DRAFT_ID, setGoat2HostProjects } from "./newThreadDraft";
import * as newThreadDraft from "./newThreadDraft";
import { scopeProjectRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { NewThreadHero, useNewThreadTarget } from "./NewThreadHero";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

beforeEach(() => {
  localStorage.clear();
  __resetNewThreadDraftForTests();
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: vi.fn(() => ({
        matches: false,
        media: "",
        onchange: null,
        addEventListener: () => {},
        removeEventListener: () => {},
        addListener: () => {},
        removeListener: () => {},
        dispatchEvent: () => true,
      })),
    });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  localStorage.clear();
  __resetNewThreadDraftForTests();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("NewThreadCanvas project scripts run feedback", () => {
  it("targets a remote machine and resets the next draft to local", () => {
    newThreadDraft.targetNewThreadMachine({ nodeId: "remote-1", name: "Studio" });
    expect(newThreadDraft.readNewThreadDraft()).toMatchObject({ machine: { nodeId: "remote-1", name: "Studio" } });
    let target: ReturnType<typeof useNewThreadTarget> | null = null;
    function TargetProbe() {
      target = useNewThreadTarget();
      return null;
    }
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    act(() => root.render(createElement(Fragment, null, createElement(NewThreadHero), createElement(TargetProbe))));
    expect(container.querySelector("h1")?.textContent).toContain("What should we work on?");
    expect(container.querySelector('select[aria-label="Project"]')).toBeNull();
    expect(target).toMatchObject({ machine: { nodeId: "remote-1", name: "Studio" }, cwd: undefined, projectId: undefined, workspaceStrategy: undefined });
    act(() => newThreadDraft.targetNewThread(scopeProjectRef(GOAT2_ENVIRONMENT_ID, newThreadDraft.GOAT2_SCRATCH_PROJECT_ID)));
    expect(newThreadDraft.readNewThreadDraft().machine).toBeNull();
    act(() => newThreadDraft.targetNewThreadMachine({ nodeId: "remote-1", name: "Studio" }));
    act(() => newThreadDraft.resetNewThreadWorkspace());
    expect(newThreadDraft.readNewThreadDraft()).toMatchObject({ machine: null });
    expect(target).toMatchObject({ machine: null });
    act(() => root.unmount());
    container.remove();
  });
  it("shows an informative toast and focuses the composer instead of silently no-oping when Run is clicked on a draft", () => {
    const project: WireProject = {
      id: "proj-1",
      title: "Demo",
      workspaceRoot: "/tmp/demo",
      defaultModelSelection: null,
      scripts: [
        {
          id: "dev",
          name: "Dev Server",
          command: "pnpm dev",
          icon: "play",
          runOnWorktreeCreate: false,
        },
      ],
      createdAt: "2026-11-01T00:00:00.000Z",
      updatedAt: "2026-11-01T00:00:00.000Z",
    } as unknown as WireProject;
    setGoat2HostProjects([project]);

    const focusAtEnd = vi.fn();
    const unregister = publishMainComposer(NEW_THREAD_COMPOSER, {
      blocked: null,
      send: async () => true,
      insert: () => {},
      focusAtEnd,
    });
    const toastSpy = vi.spyOn(toastManager, "add").mockReturnValue("toast-1");

    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    const draftRef = {
      environmentId: GOAT2_ENVIRONMENT_ID,
      threadId: GOAT2_NEW_THREAD_DRAFT_ID as ThreadId,
    };
    useRightPanelStore.getState().setThreadPanelOpen(draftRef, "popover", true);
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0],
          createElement(NewThreadCanvas, null, createElement("div", null, "draft body")),
        ),
      );
    });
    cleanup = () => {
      unregister();
      useRightPanelStore.getState().setThreadPanelOpen(draftRef, "popover", false);
      act(() => root.unmount());
      client.close();
      host.remove();
    };

    const runButton = Array.from(document.body.querySelectorAll<HTMLButtonElement>("button")).find(
      (btn) => btn.textContent?.trim() === "Dev Server",
    );
    expect(runButton).toBeDefined();

    act(() => {
      runButton!.click();
    });

    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "info",
        title: 'Start a thread to run "Dev Server"',
      }),
    );
    expect(focusAtEnd).toHaveBeenCalledTimes(1);
  });
});
