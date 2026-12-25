// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import * as DateTime from "effect/DateTime";
import { expect, it, vi } from "vitest";
import { EnvironmentId, RunId, ThreadId, TurnItemId } from "@goat2/contracts";
import type { HostClient } from "../../host/client";
import { HostProvider } from "../../host/HostProvider";
import { emptyState } from "../../host/store";
import { TimelineRowCtx, type TimelineRowSharedState } from "./timelineRowContext";

const state = vi.hoisted(() => ({ copy: vi.fn(), fetched: null as unknown }));
vi.mock("../../state/queries", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  useTurnItemDetail: () => ({ data: { item: state.fetched }, isPending: false, error: null }),
}));
vi.mock("~/hooks/useCopyToClipboard", () => ({ useCopyToClipboard: () => ({ copyToClipboard: state.copy, isCopied: false }) }));
import { FetchedToolOutput, V2ItemInspector } from "../../timeline/deferredTimelineParts";
import { SimpleWorkEntryRow } from "./TimelineWorkEntryRow";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const ENV_ID = EnvironmentId.make("env");
const THREAD_ID = ThreadId.make("thread");
const AT = "2026-12-12T00:00:00.000Z";
const AT_UTC = DateTime.makeUnsafe(AT);
const snapshot = { state: emptyState(), connection: "open", everConnected: true, disconnectCount: 0, fromCache: false, outbox: [], demo: null };
const client = { command: vi.fn(), getSnapshot: () => snapshot, subscribe: () => () => {}, setDocumentHidden: () => {} } as unknown as HostClient;
const Host = HostProvider as React.ComponentType<Omit<React.ComponentProps<typeof HostProvider>, "children"> & { children?: React.ReactNode }>;

it("caps an expanded read tool's fetched output and still copies all of it", async () => {
  await Promise.all([V2ItemInspector.preload(), FetchedToolOutput.preload()]);
  const output = "ERROR at the very start\n" + "x".repeat(2 * 1024 * 1024) + "END";
  const base = {
    id: TurnItemId.make("item-read"), threadId: THREAD_ID, runId: RunId.make("run"), nodeId: null, providerThreadId: null,
    providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 1, status: "completed", title: "Read big.log",
    startedAt: AT_UTC, completedAt: AT_UTC, updatedAt: AT_UTC, type: "dynamic_tool", toolName: "Read", input: { file_path: "logs/big.log" },
  };
  state.fetched = { ...base, output };
  const item = { ...base, output: null, outputOmitted: true };
  const workEntry = {
    id: "work-read", createdAt: AT, label: "Read big.log", tone: "tool", itemType: "dynamic_tool", requestKind: "file-read",
    toolLifecycleStatus: "completed", structuredPayload: item,
    projectedItem: { sourceThreadId: THREAD_ID, sourceItemId: base.id, inherited: false, item },
  };
  const ctx = {
    activeThreadEnvironmentId: ENV_ID, threadRef: { environmentId: ENV_ID, threadId: THREAD_ID }, markdownCwd: "/repo",
    resolvedTheme: "light", timestampFormat: "12-hour", skills: [], onImageExpand: vi.fn(), onOpenThread: vi.fn(),
    retryableWorkspacePreparationRunIds: new Set(), onRetryWorkspacePreparation: vi.fn(),
  } as unknown as TimelineRowSharedState;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () =>
    root.render(
      createElement(
        Host,
        { value: { client, now: () => new Date(AT), desktop: false, build: null } },
        createElement(TimelineRowCtx.Provider, { value: ctx }, createElement(SimpleWorkEntryRow, { workEntry: workEntry as never, workspaceRoot: "/repo" })),
      ),
    ),
  );
  const toggle = container.querySelector<HTMLElement>("[aria-expanded]")!;
  await act(async () => toggle.click());
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
  expect(container.textContent).toContain("END");
  expect(container.textContent).not.toContain("ERROR at the very start");
  expect(container.textContent!.length).toBeLessThan(70_000);
  const copy = container.querySelector<HTMLElement>('[aria-label="Copy output"]');
  expect(copy).not.toBeNull();
  await act(async () => copy!.click());
  expect(state.copy).toHaveBeenCalledWith(output, undefined);
  expect(container.textContent).toContain("The beginning is hidden");
  await act(async () => root.unmount());
  container.remove();
});
