import { act, type ReactNode } from "react";
import { afterEach, expect, it, vi } from "vite-plus/test";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { createNativeMemoryHarness, nativeEnv, renderNative } from "../../testing/memoryNativeHarness";
import { GOAT2_MEMORY_METHODS } from "@goat/client-runtime/goat2/memory";

const h = createNativeMemoryHarness();
let view: ReturnType<typeof renderNative> | undefined;
afterEach(async () => { await view?.unmount(); h.dispose(); });

it("retains disabled undo offline and discards it on a different device", async () => {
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
    [GOAT2_MEMORY_METHODS.readFile]: () => Effect.succeed({ content: "test", revision: "r1", history: [], conflicts: [] }),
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
  expect(view.container.textContent).toContain("Removed USER.md");
  await act(async () => { h.registry.set(h.prepared(nativeEnv), Option.none()); });
  expect(view.container.textContent).toContain("Removed USER.md");
  const undo = [...view.container.querySelectorAll("button")].find((button) => button.textContent === "Undo");
  expect(undo?.disabled).toBe(true);
  await act(async () => { undo?.click(); });
  expect(write).not.toHaveBeenCalled();
  await act(async () => { connect("device-b"); });
  expect(view.container.textContent).not.toContain("Removed USER.md");
  expect(view.container.textContent).toContain("Memory · Test hub");
  expect(write).not.toHaveBeenCalled();
});
