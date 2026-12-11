// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { ProjectCloneSnapshot } from "@goat2/contracts-rs";
import { ProjectCloneToastCoordinator } from "./components/ProjectCloneToastCoordinator";
import { toastManager } from "./components/ui/toast";
import { clearProjectCloneStateForTests, setHostProjectClones } from "./state/projectClones";
import { installPalettePort, clearPalettePortStateForTests, type PaletteHostPort } from "./palette/palettePort";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
vi.mock("./state/environments", async () => {
  const { GOAT2_ENVIRONMENT_ID } = await import("./environment");
  return { useEnvironments: () => ({ environments: [{ environmentId: GOAT2_ENVIRONMENT_ID }] }) };
});
afterEach(() => { clearProjectCloneStateForTests(); clearPalettePortStateForTests(); vi.restoreAllMocks(); });

it("reports clone progress and offers cancel, retry and open actions", async () => {
  const add = vi.spyOn(toastManager, "add").mockReturnValue("clone-toast");
  const update = vi.spyOn(toastManager, "update").mockImplementation(() => {}) as unknown as { mock: { calls: [string, Exclude<Parameters<typeof toastManager.update>[1], (...args: never[]) => unknown>][] } };
  vi.spyOn(toastManager, "close").mockImplementation(() => {});
  const cancel = vi.fn().mockResolvedValue({ ok: true, applied: true });
  const retry = vi.fn().mockResolvedValue({ ok: true, cloneId: "clone-2", snapshot: {} });
  const openNewThread = vi.fn();
  installPalettePort({ cancelProjectClone: cancel, cloneProject: retry, openNewThread } as unknown as PaletteHostPort);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const clone: ProjectCloneSnapshot = { cloneId: "clone-1", projectId: null, remoteUrl: "https://example.com/repo.git", destinationPath: "/work/repo", phase: "running", stage: "receiving", percent: 42, detail: "42 objects", stalled: false, error: null, errorReason: null, startedAt: "2026-12-01T00:00:00Z", endedAt: null, sequence: 1 };
  try {
    await act(async () => { setHostProjectClones([clone]); root.render(<ProjectCloneToastCoordinator />); });
    const running = add.mock.calls[0]?.[0];
    expect(running?.title).toBe("Cloning repo");
    expect(running?.description).toContain("42%");
    expect(running?.actionProps?.children).toBe("Cancel");
    await act(async () => { running?.actionProps?.onClick?.(new MouseEvent("click") as unknown as import("react").MouseEvent<HTMLButtonElement>); });
    expect(cancel).toHaveBeenCalledWith("clone-1");
    await act(async () => setHostProjectClones([{ ...clone, phase: "failed", errorReason: "authentication_failed", error: "redacted detail", sequence: 2 }]));
    const failed = (update.mock.calls.at(-1)?.[1] as Exclude<Parameters<typeof toastManager.update>[1], (...args: never[]) => unknown> | undefined);
    expect(failed?.title).toBe("Failed to clone repo");
    expect(failed?.description).toContain("Authentication failed: redacted detail");
    expect(failed?.actionProps?.children).toBe("Retry");
    expect(failed?.data?.secondaryActionProps).toBeUndefined();
    await act(async () => { failed?.actionProps?.onClick?.(new MouseEvent("click") as unknown as import("react").MouseEvent<HTMLButtonElement>); });
    expect(retry).toHaveBeenCalledWith({ remoteUrl: clone.remoteUrl, destinationPath: clone.destinationPath });
    await act(async () => setHostProjectClones([{ ...clone, phase: "cancelled", sequence: 3 }]));
    expect(update.mock.calls.at(-1)?.[1].title).toBe("Cancelled cloning repo");
    expect(update.mock.calls.at(-1)?.[1].actionProps?.children).toBe("Retry");
    await act(async () => setHostProjectClones([{ ...clone, phase: "done", projectId: "project-1", sequence: 4 }]));
    const done = (update.mock.calls.at(-1)?.[1] as Exclude<Parameters<typeof toastManager.update>[1], (...args: never[]) => unknown> | undefined);
    expect(done?.title).toBe("Cloned repo");
    expect(done?.actionProps?.children).toBe("Open project");
    await act(async () => { done?.actionProps?.onClick?.(new MouseEvent("click") as unknown as import("react").MouseEvent<HTMLButtonElement>); });
    expect(openNewThread).toHaveBeenCalled();
  } finally { await act(async () => root.unmount()); host.remove(); }
});
