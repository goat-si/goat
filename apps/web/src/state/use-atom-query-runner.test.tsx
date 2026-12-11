// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { EnvironmentId, ThreadId, type ProjectReadFileResult } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { appAtomRegistry, AppAtomRegistryProvider } from "../rpc/atomRegistry.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { setGoat2FilesClient } from "../files/hostFiles.ts";
import { clearPalettePortStateForTests, installPalettePort } from "../palette/palettePort.ts";
import { installTimelineHost } from "../timeline/hostItems.ts";
import { assetEnvironment } from "./assets.ts";
import { filesystemEnvironment } from "./filesystem.ts";
import { projectEnvironment } from "./projects.ts";
import { useAtomQueryRunner } from "./use-atom-query-runner.ts";
import { threadKey } from "../host/threadIdentity.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

describe("useAtomQueryRunner seam", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    setGoat2FilesClient(null);
    clearPalettePortStateForTests();
    vi.restoreAllMocks();
  });

  it("executes projectEnvironment.readFile against appAtomRegistry and honors refresh: true", async () => {
    let version = 1;
    const workspaceReadFile = vi.fn(async (input: { cwd: string; relativePath: string }) => ({
      ok: true,
      value: {
        workspaceFile: {
          relativePath: input.relativePath,
          contents: `contents-v${version}`,
          byteLength: 11,
          truncated: false,
          version: `v${version}`,
        } satisfies Partial<ProjectReadFileResult>,
      },
    }));
    setGoat2FilesClient({ workspaceReadFile } as unknown as HostClient);

    let runRead:
      | ((target: { readonly environmentId: EnvironmentId; readonly input: { readonly cwd: string; readonly relativePath: string } }) => Promise<unknown>)
      | null = null as | ((target: { readonly environmentId: EnvironmentId; readonly input: { readonly cwd: string; readonly relativePath: string } }) => Promise<unknown>)
      | null;
    function Harness() {
      const read = useAtomQueryRunner(projectEnvironment.readFile, {
        reportFailure: false,
        refresh: true,
      });
      runRead = read;
      return null;
    }

    await act(async () => {
      root.render(createElement(AppAtomRegistryProvider, null, createElement(Harness)));
    });

    const target = {
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { cwd: "/repo/runner-refresh-test", relativePath: "README.md" },
    };
    const atom = projectEnvironment.readFile(target);
    // Keep the atom mounted in appAtomRegistry so the second call hits an already-settled atom.
    const unmount = appAtomRegistry.mount(atom);
    try {
      const first = (await runRead?.(target)) as AsyncResult.AsyncResult<ProjectReadFileResult, Error>;
      expect(first._tag).toBe("Success");
      if (first._tag === "Success") {
        expect(first.value.contents).toBe("contents-v1");
      }

      version = 2;
      const second = (await runRead?.(target)) as AsyncResult.AsyncResult<ProjectReadFileResult, Error>;
      expect(second._tag).toBe("Success");
      if (second._tag === "Success") {
        expect(second.value.contents).toBe("contents-v2");
      }
      expect(workspaceReadFile).toHaveBeenCalledTimes(2);
    } finally {
      unmount();
    }
  });

  it("executes assetEnvironment.createUrl through the live timeline host client", async () => {
    const command = vi.fn(async () => ({
      ok: true,
      value: {
        assetUrl: {
          relativeUrl: "/api/assets/test-token",
          expiresAt: 1_900_000_000_000,
        },
      },
    }));
    const fakeClient = {
      command,
      workspaceAssetUrl: (cwd: string, relativePath: string, scope?: unknown) => (command as (...args: unknown[]) => ReturnType<typeof command>)({ type: "workspace_asset_url", cwd, relativePath, ...(scope ? { scope } : {}) }),
      getSnapshot: () => ({
        state: {
          cards: {
            "t-asset": { id: "t-asset", engine: { cwd: "/repo/assets" } },
            [threadKey("t-asset", { nodeId: "peer" })]: { id: "t-asset", machine: { nodeId: "peer", name: "Peer" }, engine: { cwd: "/remote/assets" } },
          },
        },
      }),
    } as unknown as HostClient;
    const uninstallHost = installTimelineHost(fakeClient);

    let createUrl:
      | ReturnType<typeof useAtomQueryRunner<Parameters<typeof assetEnvironment.createUrl>[0], { readonly relativeUrl: string; readonly expiresAt: number }, Error>>
      | null = null as | ReturnType<typeof useAtomQueryRunner<Parameters<typeof assetEnvironment.createUrl>[0], { readonly relativeUrl: string; readonly expiresAt: number }, Error>>
      | null;
    function Harness() {
      createUrl = useAtomQueryRunner(assetEnvironment.createUrl, {
        reportFailure: false,
        refresh: true,
      });
      return null;
    }

    try {
      await act(async () => {
        root.render(createElement(AppAtomRegistryProvider, null, createElement(Harness)));
      });

      const result = await createUrl?.({
        environmentId: GOAT2_ENVIRONMENT_ID,
        input: {
          resource: {
            _tag: "media-file",
            threadId: ThreadId.make("t-asset"),
            path: "images/diagram.png",
          },
        },
      });
      expect(result?._tag).toBe("Success");
      if (result?._tag === "Success") {
        expect(result.value.relativeUrl).toContain("/api/assets/test-token");
        expect(result.value.expiresAt).toBe(1_900_000_000_000);
      }
      expect(command).toHaveBeenCalledWith({
        type: "workspace_asset_url",
        cwd: "/repo/assets",
        relativePath: "images/diagram.png",
        scope: { threadId: "t-asset" },
      });
      await createUrl?.({ environmentId: EnvironmentId.make("peer"), input: { resource: { _tag: "media-file", threadId: ThreadId.make("t-asset"), path: "images/diagram.png" } } });
      expect(command).toHaveBeenCalledWith({ type: "workspace_asset_url", cwd: "/remote/assets", relativePath: "images/diagram.png", scope: { threadId: "t-asset", machine: { nodeId: "peer", name: "Peer" } } });
      command.mockClear();
      const missing = await createUrl?.({ environmentId: EnvironmentId.make("missing-peer"), input: { cwd: "/remote/assets", resource: { _tag: "media-file", threadId: ThreadId.make("t-asset"), path: "images/diagram.png" } } });
      expect(missing?._tag).toBe("Failure");
      expect(command).not.toHaveBeenCalled();
    } finally {
      uninstallHost();
    }
  });

  it("executes filesystemEnvironment.browse through the installed palette port", async () => {
    const browse = vi.fn(async (partialPath: string) => ({
      parentPath: partialPath,
      entries: [{ name: "web", fullPath: `${partialPath}/web` }],
    }));
    installPalettePort({
      browse,
      openProjectFolder: async () => ({ error: "unused" }),
      cards: () => ({}),
      openThread: () => {},
      openNewThread: () => {},
      openBot: () => {},
      projectsUnavailable: () => null,
      connected: true,
      bots: [],
      searcher: null,
    });

    let loadBrowse:
      | ReturnType<typeof useAtomQueryRunner<Parameters<typeof filesystemEnvironment.browse>[0], { readonly parentPath: string; readonly entries: ReadonlyArray<{ readonly name: string; readonly fullPath: string }> }, Error>>
      | null = null as | ReturnType<typeof useAtomQueryRunner<Parameters<typeof filesystemEnvironment.browse>[0], { readonly parentPath: string; readonly entries: ReadonlyArray<{ readonly name: string; readonly fullPath: string }> }, Error>>
      | null;
    function Harness() {
      loadBrowse = useAtomQueryRunner(filesystemEnvironment.browse, {
        reportFailure: false,
        reportDefect: false,
      });
      return null;
    }

    await act(async () => {
      root.render(createElement(Harness));
    });

    const result = await loadBrowse?.({
      environmentId: GOAT2_ENVIRONMENT_ID,
      input: { partialPath: "/Users/dev/apps" },
    });
    expect(browse).toHaveBeenCalledWith("/Users/dev/apps", undefined);
    expect(result?._tag).toBe("Success");
    if (result?._tag === "Success") {
      expect(result.value).toEqual({
        parentPath: "/Users/dev/apps",
        entries: [{ name: "web", fullPath: "/Users/dev/apps/web" }],
      });
    }
  });

  it("cancels cleanly on AbortSignal and runs atom finalizers without logging a failure", async () => {
    const customRegistry = AtomRegistry.make();
    const controller = new AbortController();
    let resolveStarted: (() => void) | null = null;
    const started = new Promise<void>((resolve) => {
      resolveStarted = resolve;
    });
    let resolveFinalized: (() => void) | null = null;
    const finalizedPromise = new Promise<void>((resolve) => {
      resolveFinalized = resolve;
    });
    let finalized = false;
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});

    const pendingFamily = Atom.family((_id: string) =>
      Atom.make((get): AsyncResult.AsyncResult<string, Error> => {
        get.addFinalizer(() => {
          finalized = true;
          resolveFinalized?.();
        });
        resolveStarted?.();
        return AsyncResult.initial(true);
      }),
    );

    let runPending: ((id: string) => Promise<AsyncResult.AsyncResult<string, Error>>) | null = null as ((id: string) => Promise<AsyncResult.AsyncResult<string, Error>>) | null;
    function Harness() {
      runPending = useAtomQueryRunner(pendingFamily, {
        signal: controller.signal,
        reportFailure: false,
        reportDefect: false,
      });
      return null;
    }

    try {
      await act(async () => {
        root.render(
          createElement(RegistryContext.Provider, { value: customRegistry }, createElement(Harness)),
        );
      });

      const promise = runPending?.("slow-1");
      await started;
      controller.abort();
      const result = await promise;
      expect(result?._tag).toBe("Failure");
      if (result?._tag === "Failure") {
        expect(Cause.hasInterruptsOnly(result.cause)).toBe(true);
      }
      await finalizedPromise;
      expect(finalized).toBe(true);
      expect(warnSpy).not.toHaveBeenCalled();
      expect(errorSpy).not.toHaveBeenCalled();
    } finally {
      customRegistry.dispose();
    }
  });

  it("propagates expected failures and respects reportFailure option", async () => {
    const customRegistry = AtomRegistry.make();
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});

    const failingFamily = Atom.family((msg: string) =>
      Atom.make(Effect.fail(new Error(msg))).pipe(Atom.withLabel("test:failing-query")),
    );

    let runSilent: ((msg: string) => Promise<AsyncResult.AsyncResult<never, Error>>) | null = null as ((msg: string) => Promise<AsyncResult.AsyncResult<never, Error>>) | null;
    let runReported: ((msg: string) => Promise<AsyncResult.AsyncResult<never, Error>>) | null = null as ((msg: string) => Promise<AsyncResult.AsyncResult<never, Error>>) | null;
    function Harness() {
      runSilent = useAtomQueryRunner(failingFamily, { reportFailure: false });
      runReported = useAtomQueryRunner(failingFamily, "custom-label");
      return null;
    }

    try {
      await act(async () => {
        root.render(
          createElement(RegistryContext.Provider, { value: customRegistry }, createElement(Harness)),
        );
      });

      const silentResult = await runSilent?.("silent boom");
      expect(silentResult?._tag).toBe("Failure");
      if (silentResult?._tag === "Failure") {
        expect(Cause.squash(silentResult.cause)).toEqual(new Error("silent boom"));
      }
      expect(warnSpy).not.toHaveBeenCalled();

      const reportedResult = await runReported?.("loud boom");
      expect(reportedResult?._tag).toBe("Failure");
      expect(warnSpy).toHaveBeenCalledTimes(1);
      expect(warnSpy.mock.calls[0]?.[0]).toContain("custom-label");
    } finally {
      customRegistry.dispose();
    }
  });
});
