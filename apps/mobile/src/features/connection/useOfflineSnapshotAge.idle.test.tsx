// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({ active: true }));
vi.mock("../../lib/appState", () => ({ useAppActive: () => state.active }));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => "2026-01-01T00:00:00Z" }));
vi.mock("../../state/shell", () => ({ environmentShell: { offlineSnapshotAge: () => null } }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
import type { EnvironmentId } from "@goat2/contracts";
import { useOfflineSnapshotAge } from "./useOfflineSnapshotAge";

afterEach(() => { vi.useRealTimers(); state.active = true; });

it("clears its minute clock while the app is inactive", async () => {
  vi.useFakeTimers();
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  function View() { useOfflineSnapshotAge("env" as EnvironmentId, false); return null; }
  const root = createRoot(document.createElement("div"));
  const render = () => root.render(<View />);
  await act(async () => render());
  expect(vi.getTimerCount()).toBe(2);
  state.active = false;
  await act(async () => render());
  expect(vi.getTimerCount()).toBe(0);
  state.active = true;
  await act(async () => render());
  expect(vi.getTimerCount()).toBe(2);
  await act(async () => root.unmount());
});
