import { act, type ReactNode } from "react";
import { afterEach, expect, it, vi } from "vite-plus/test";

// The Memory settings menu row draws a native chevron; SF Symbols / Tabler glyphs draw nothing here.
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./components/SettingsMotion", () => ({
  SettingsSectionEntrance: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  SettingsDisclosure: (props: {
    readonly label?: string;
    readonly collapsedLabel?: string;
    readonly expandedLabel?: string;
    readonly expanded: boolean;
    readonly onToggle: () => void;
    readonly children?: ReactNode;
  }) => (
    <div>
      <button type="button" onClick={props.onToggle}>
        {props.expanded ? (props.expandedLabel ?? props.label) : (props.collapsedLabel ?? props.label)}
      </button>
      {props.expanded ? props.children : null}
    </div>
  ),
}));
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { createNativeMemoryHarness, nativeEnv, renderNative } from "../../testing/memoryNativeHarness";
import { GOAT2_MEMORY_METHODS } from "@goat2/client/memory";

let view: ReturnType<typeof renderNative> | undefined;
let harness: ReturnType<typeof createNativeMemoryHarness> | undefined;
let appRoot: ReturnType<typeof renderNative> | undefined;
afterEach(async () => {
  await view?.unmount(); view = undefined;
  await appRoot?.unmount(); appRoot = undefined;
  vi.restoreAllMocks();
  const { clearQueuedMemoryUndo } = await import("./memoryUndoQueue");
  await clearQueuedMemoryUndo();
  harness?.dispose(); vi.useRealTimers();
});

// The background restore loads the memory client with import() before it runs; flush until it has acted. The bound is
// real time: vi.dynamicImportSettled() does not wait for a vi.doMock factory, so on a loaded CI worker a fixed number of
// flushes ran out before the module loaded (ci:full 48986820367).
async function settleBackgroundRestore(done: () => boolean) {
  const deadline = vi.getRealSystemTime() + 10_000;
  while (!done() && vi.getRealSystemTime() < deadline) {
    await act(async () => { await vi.dynamicImportSettled(); });
  }
}

async function setup() {
  vi.useFakeTimers();
  const h = harness = createNativeMemoryHarness();
  vi.doUnmock("./MemoryV2Screen");
  vi.doMock("../../components/ui/SegmentedControl", () => ({ SegmentedControl: () => null }));
  vi.doMock("../../components/ui/AppText", async () => ({
    AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
    AppTextInput: () => <input />,
  }));
  const { buildDefaultMemoryV2Snapshot } = await import("./MemoryV2Screen");
  const snapshot = {
    ...buildDefaultMemoryV2Snapshot("Test hub", true), deviceId: "device-a",
    files: [{ id: "USER.md", path: "USER.md", title: "USER.md", group: "core" as const,
      bytes: 4, updatedAt: "2026-12-01T00:00:00Z", synced: true,
      currentFacts: [], historyEntries: [], historyVersionCount: 0 }],
  };
  vi.doMock("./Goat2Memory", async (importOriginal) => ({
    ...(await importOriginal<typeof import("./Goat2Memory")>()),
    watchGoat2MemorySnapshots: (client: { deviceId: string }) =>
      Stream.concat(Stream.succeed({ ...snapshot, deviceId: client.deviceId }), Stream.never),
  }));
  const { SettingsMemoryRouteScreen } = await import("./SettingsMemoryRouteScreen");
  const write = vi.fn(() => Effect.succeed({}));
  const client = (deviceId: string) => ({
    deviceId,
    [GOAT2_MEMORY_METHODS.readFile]: () => Effect.succeed({ content: "private content", revision: "r1", history: [], conflicts: [] }),
    [GOAT2_MEMORY_METHODS.removeFile]: () => Effect.succeed({}),
    [GOAT2_MEMORY_METHODS.writeFile]: write,
  });
  const connect = (deviceId: string) => {
    h.registry.set(h.transport(nativeEnv), Option.some({ client: client(deviceId) } as never));
    h.registry.set(h.prepared(nativeEnv), Option.some({ target: { _tag: "Goat2PenConnectionTarget" } } as never));
  };
  connect("device-a");
  view = renderNative(h, <SettingsMemoryRouteScreen route={{ params: { environmentId: nativeEnv } }} />);
  await view.render();
  await view.click("Remove");
  await view.click("Confirm remove");
  await act(async () => { h.registry.set(h.prepared(nativeEnv), Option.none()); });
  await view.click("Undo");
  expect(view.container.textContent).toContain("Will restore USER.md when reconnected");
  const { MEMORY_UNDO_KEY } = await import("./memoryUndoQueue");
  expect(JSON.parse(h.secureValues.get(MEMORY_UNDO_KEY)!)).toEqual({ name: "USER.md", machine: "Test hub", deviceId: "device-a" });
  expect([...h.secureValues.values()].join()).not.toContain("private content");
  return { h, connect, write, view };
}

it("queues offline and writes once on reconnect to the same device", async () => {
  const { connect, write, view } = await setup();
  await act(async () => { vi.advanceTimersByTime(20_000); });
  expect(view.container.textContent).toContain("Will restore USER.md when reconnected");
  await act(async () => { connect("device-a"); });
  expect(write).toHaveBeenCalledTimes(1);
  expect(write).toHaveBeenCalledWith({ path: "USER.md", content: "private content", baseRevision: "" });
  expect(view.container.textContent).not.toContain("Will restore USER.md");
});

it("restores on reconnect even after leaving Memory settings", async () => {
  const { connect, write, h } = await setup();
  const { Alert } = await import("react-native");
  const alert = vi.spyOn(Alert, "alert").mockImplementation(() => {});
  const { InterruptedMemoryUndoNotice } = await import("./InterruptedMemoryUndoNotice");
  appRoot = renderNative(h, <InterruptedMemoryUndoNotice />);
  await appRoot.render();
  await view?.unmount(); view = undefined;
  await act(async () => { connect("device-a"); });
  await settleBackgroundRestore(() => alert.mock.calls.length > 0);
  expect(write).toHaveBeenCalledTimes(1);
  expect(alert).toHaveBeenCalledWith("Memory", "Restored USER.md");
  alert.mockRestore();
});

it("drops a queued restore when a different device reconnects in the background", async () => {
  const { connect, write, h } = await setup();
  const { InterruptedMemoryUndoNotice } = await import("./InterruptedMemoryUndoNotice");
  appRoot = renderNative(h, <InterruptedMemoryUndoNotice />);
  await appRoot.render();
  await view?.unmount(); view = undefined;
  const { MEMORY_UNDO_KEY } = await import("./memoryUndoQueue");
  await act(async () => { connect("device-b"); });
  await settleBackgroundRestore(() => !h.secureValues.has(MEMORY_UNDO_KEY));
  expect(write).not.toHaveBeenCalled();
  expect(h.secureValues.has(MEMORY_UNDO_KEY)).toBe(false);
});

it("keeps a background failure for manual retry when Memory reopens", async () => {
  const { connect, write, h } = await setup();
  write.mockReturnValueOnce(Effect.fail({ _tag: "Goat2CommandError", reason: "permission_denied", message: "Denied" }) as never);
  const { Alert } = await import("react-native");
  const alert = vi.spyOn(Alert, "alert").mockImplementation(() => {});
  const { InterruptedMemoryUndoNotice } = await import("./InterruptedMemoryUndoNotice");
  appRoot = renderNative(h, <InterruptedMemoryUndoNotice />);
  await appRoot.render();
  await view?.unmount(); view = undefined;
  await act(async () => { connect("device-a"); });
  await settleBackgroundRestore(() => alert.mock.calls.length > 0);
  expect(write).toHaveBeenCalledTimes(1);
  const { SettingsMemoryRouteScreen } = await import("./SettingsMemoryRouteScreen");
  view = renderNative(h, <SettingsMemoryRouteScreen route={{ params: { environmentId: nativeEnv } }} />);
  await view.render();
  expect(write).toHaveBeenCalledTimes(1);
  expect(view.container.textContent).toContain("Could not restore this file.");
  await view.click("Try again");
  expect(write).toHaveBeenCalledTimes(2);
  expect(view.container.textContent).toContain("Restored USER.md");
  alert.mockRestore();
});

it("does not write twice if Memory reopens during a background restore", async () => {
  const { connect, write, h } = await setup();
  let resolveWrite!: () => void;
  write.mockReturnValueOnce(Effect.promise(() => new Promise((resolve) => { resolveWrite = () => resolve({}); })));
  const { Alert } = await import("react-native");
  const alert = vi.spyOn(Alert, "alert").mockImplementation(() => {});
  const { InterruptedMemoryUndoNotice } = await import("./InterruptedMemoryUndoNotice");
  appRoot = renderNative(h, <InterruptedMemoryUndoNotice />);
  await appRoot.render();
  await view?.unmount(); view = undefined;
  await act(async () => { connect("device-a"); });
  await settleBackgroundRestore(() => write.mock.calls.length > 0);
  expect(write).toHaveBeenCalledTimes(1);
  const { SettingsMemoryRouteScreen } = await import("./SettingsMemoryRouteScreen");
  view = renderNative(h, <SettingsMemoryRouteScreen route={{ params: { environmentId: nativeEnv } }} />);
  await view.render();
  await act(async () => { resolveWrite(); });
  expect(write).toHaveBeenCalledTimes(1);
  expect(alert).toHaveBeenCalledWith("Memory", "Restored USER.md");
  alert.mockRestore();
});

it("discards a queued restore on a different device", async () => {
  const { connect, write, view } = await setup();
  await act(async () => { connect("device-b"); });
  expect(view.container.textContent).not.toContain("Will restore USER.md");
  expect(write).not.toHaveBeenCalled();
});

it("shows a conflict without overwriting", async () => {
  const { connect, write, view } = await setup();
  write.mockReturnValueOnce(Effect.fail({ _tag: "Goat2CommandError", reason: "memory_conflict" }) as never);
  await act(async () => { connect("device-a"); });
  expect(write).toHaveBeenCalledTimes(1);
  expect(view.container.textContent).toContain("A file with that name exists again; nothing was overwritten.");
});

it("offers manual retry after a queued write fails", async () => {
  const { connect, write, view } = await setup();
  write.mockReturnValueOnce(Effect.fail({ _tag: "Goat2CommandError", reason: "permission_denied", message: "Denied" }) as never);
  await act(async () => { connect("device-a"); });
  expect(write).toHaveBeenCalledTimes(1);
  expect(view.container.textContent).toContain("Try again");
  await view.click("Try again");
  expect(write).toHaveBeenCalledTimes(2);
  expect(view.container.textContent).toContain("Restored USER.md");
});

it("cancels a failed queued restore and frees the queue", async () => {
  const { connect, write, h, view } = await setup();
  write.mockReturnValueOnce(Effect.fail({ _tag: "Goat2CommandError", reason: "permission_denied", message: "Denied" }) as never);
  await act(async () => { connect("device-a"); });
  expect(view.container.textContent).toContain("Try again");
  await view.click("Cancel");
  const { MEMORY_UNDO_KEY, readQueuedMemoryUndo, queueMemoryUndo } = await import("./memoryUndoQueue");
  expect(readQueuedMemoryUndo()).toBeNull();
  expect(h.secureValues.has(MEMORY_UNDO_KEY)).toBe(false);
  const { nativeDevice } = await import("../../testing/memoryNativeHarness");
  await act(async () => { await queueMemoryUndo({ environmentId: nativeDevice, deviceId: "device-b", path: "other.md", content: "other", machine: "Other" }); });
  expect(readQueuedMemoryUndo()?.path).toBe("other.md");
  expect(write).toHaveBeenCalledTimes(1);
});

it("shows and cancels a queued restore after reopening Memory offline", async () => {
  const { connect, write, h } = await setup();
  const { InterruptedMemoryUndoNotice } = await import("./InterruptedMemoryUndoNotice");
  appRoot = renderNative(h, <InterruptedMemoryUndoNotice />);
  await appRoot.render();
  await view?.unmount(); view = undefined;
  const { SettingsMemoryRouteScreen } = await import("./SettingsMemoryRouteScreen");
  view = renderNative(h, <SettingsMemoryRouteScreen route={{ params: { environmentId: nativeEnv } }} />);
  await view.render();
  expect(view.container.textContent).toContain("Will restore USER.md when reconnected");
  expect(view.container.textContent).toContain("Reconnect this environment to manage its memory.");
  await view.click("Cancel");
  const { MEMORY_UNDO_KEY, readQueuedMemoryUndo } = await import("./memoryUndoQueue");
  expect(readQueuedMemoryUndo()).toBeNull();
  expect(h.secureValues.has(MEMORY_UNDO_KEY)).toBe(false);
  await act(async () => { connect("device-a"); });
  expect(write).not.toHaveBeenCalled();
});

it("keeps the queued restore visible when cancellation storage fails", async () => {
  const { h } = await setup();
  await view?.unmount(); view = undefined;
  const { SettingsMemoryRouteScreen } = await import("./SettingsMemoryRouteScreen");
  view = renderNative(h, <SettingsMemoryRouteScreen route={{ params: { environmentId: nativeEnv } }} />);
  await view.render();
  const { secureStore } = await import("../../persistence/namespaced-secure-store");
  vi.spyOn(secureStore, "removeItem").mockRejectedValueOnce(new Error("storage unavailable"));
  await view.click("Cancel");
  expect(view.container.textContent).toContain("Could not cancel the restore. Please try again.");
  expect(view.container.textContent).toContain("Will restore USER.md when reconnected");
  const { MEMORY_UNDO_KEY, readQueuedMemoryUndo } = await import("./memoryUndoQueue");
  expect(readQueuedMemoryUndo()?.path).toBe("USER.md");
  expect(h.secureValues.has(MEMORY_UNDO_KEY)).toBe(true);
  await view.click("Cancel");
  expect(readQueuedMemoryUndo()).toBeNull();
  expect(h.secureValues.has(MEMORY_UNDO_KEY)).toBe(false);
});

it("does not show a different environment's queued restore", async () => {
  const { h } = await setup();
  await view?.unmount(); view = undefined;
  const { nativeDevice } = await import("../../testing/memoryNativeHarness");
  await act(async () => { h.registry.set(h.prepared(nativeDevice), Option.none()); });
  const { SettingsMemoryRouteScreen } = await import("./SettingsMemoryRouteScreen");
  view = renderNative(h, <SettingsMemoryRouteScreen route={{ params: { environmentId: nativeDevice } }} />);
  await view.render();
  expect(view.container.textContent).toContain("Reconnect this environment to manage its memory.");
  expect(view.container.textContent).not.toContain("Will restore USER.md");
  expect([...view.container.querySelectorAll("button")].some((button) => button.textContent === "Cancel")).toBe(false);
});

it("cancels a queued restore", async () => {
  const { connect, write, view } = await setup();
  await view.click("Cancel");
  await act(async () => { connect("device-a"); });
  expect(write).not.toHaveBeenCalled();
  expect(view.container.textContent).not.toContain("Will restore USER.md");
});

it("shows the saved notice once after an app restart and clears it", async () => {
  const { h } = await setup();
  await view?.unmount(); view = undefined;
  vi.resetModules(); // A fresh module registry represents a new app process; secure storage survives.
  const { MEMORY_UNDO_KEY } = await import("./memoryUndoQueue");
  const { Alert } = await import("react-native");
  const alert = vi.spyOn(Alert, "alert").mockImplementation(() => {});
  const { InterruptedMemoryUndoNotice } = await import("./InterruptedMemoryUndoNotice");
  view = renderNative(h, <InterruptedMemoryUndoNotice />);
  await view.render();
  expect(alert).toHaveBeenCalledTimes(1);
  expect(alert.mock.calls[0]?.[1]).toContain("GOAT closed before the restore of USER.md was confirmed");
  expect(alert.mock.calls[0]?.[1]).toContain("Test hub");
  expect(h.secureValues.has(MEMORY_UNDO_KEY)).toBe(false);
  await view.unmount();
  view = renderNative(h, <InterruptedMemoryUndoNotice />);
  await view.render();
  expect(alert).toHaveBeenCalledTimes(1);
  alert.mockRestore();
});

async function renderGoat2MemoryEntry(capabilities: string[]) {
  const h = harness = createNativeMemoryHarness();
  // A GOAT 2 host never sets capabilities.memory; only phone_hello says it serves memory.
  h.registry.set(h.configs(nativeEnv), { environment: { capabilities: {} }, settings: {} } as never);
  h.registry.set(h.prepared(nativeEnv), Option.some({ target: { _tag: "Goat2PenConnectionTarget" } } as never));
  h.registry.mount(h.transport(nativeEnv));
  h.registry.set(h.transport(nativeEnv), Option.some({
    client: { "goat2.phoneCapabilities": () => Effect.succeed(capabilities) },
  } as never));
  const { MemoryEnvironmentEntry } = await import("./SettingsMemoryEntryPoints");
  view = renderNative(h, <MemoryEnvironmentEntry environmentId={nativeEnv} />);
  await view.render();
  // The capability list is read from the live session asynchronously, as on a real host.
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)); });
  return { h, view };
}

it("shows the Settings Memory row for a GOAT 2 host that advertises host_memory", async () => {
  const { h, view } = await renderGoat2MemoryEntry(["usage_ledger", "host_memory"]);
  expect(view.container.textContent).toContain("Memory · Test hub");
  await view.click("Memory · Test hub");
  expect(h.navigations).toMatchObject([["SettingsMemory", { environmentId: nativeEnv }]]);
});

it("hides the Settings Memory row for a GOAT 2 host without host_memory", async () => {
  const { view } = await renderGoat2MemoryEntry(["usage_ledger"]);
  expect(view.container.textContent).not.toContain("Memory · Test hub");
});
