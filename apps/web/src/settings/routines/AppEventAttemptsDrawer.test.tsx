// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AppEventAttemptView } from "@goat2/contracts-rs";
import "../../i18n/groups/settings.ts";
import type { HostClient } from "../../host/client.ts";
import { AppEventAttemptsDrawer } from "./AppEventAttemptsDrawer.tsx";
import { getRoutinesCopy } from "./copy.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const existing: AppEventAttemptView = {
  id: "attempt-1",
  taskId: "task-1",
  provider: "slack",
  eventType: "message",
  receivedAt: "2026-12-18T09:30:00.000Z",
  outcome: "filtered",
  reason: "No keyword matched",
  summary: "Build finished",
};

const tested: AppEventAttemptView = {
  id: "attempt-2",
  taskId: "task-1",
  provider: "slack",
  eventType: "message.direct",
  receivedAt: "2026-12-18T09:31:00.000Z",
  outcome: "started",
  summary: "Test message",
};

let mount: HTMLDivElement;
let root: Root;
beforeEach(() => {
  mount = document.createElement("div");
  document.body.append(mount);
  root = createRoot(mount);
});
afterEach(() => {
  act(() => root.unmount());
  mount.remove();
});

describe("AppEventAttemptsDrawer", () => {
  it("renders recent attempts and sends an optional test event", async () => {
    const command = vi.fn(async (body: { type: string }) => {
      if (body.type === "list_app_event_attempts") return { ok: true, value: { appEventAttempts: [existing] } };
      return { ok: true, value: { appEventAttempt: tested } };
    });
    const hostClient = {
      getSnapshot: () => ({ connection: "open" }),
      command,
    } as unknown as HostClient;
    await act(async () => root.render(
      <AppEventAttemptsDrawer
        scheduledTaskId="task-1"
        title="Build alerts"
        locale="en"
        copy={getRoutinesCopy("en")}
        hostClient={hostClient}
        initialAttempts={[existing]}
        initialLoadState="ready"
        onClose={() => {}}
      />,
    ));

    expect(mount.querySelector('[role="dialog"]')).not.toBeNull();
    expect(mount.textContent).toContain("Filtered");
    expect(mount.textContent).toContain("message");
    expect(mount.textContent).toContain("No keyword matched");
    expect(mount.textContent).toContain("Build finished");

    await act(async () => {
      Array.from(mount.querySelectorAll<HTMLButtonElement>("button")).find((button) => button.textContent === "Refresh")!.click();
    });
    expect(command).toHaveBeenCalledWith({ type: "list_app_event_attempts", scheduledTaskId: "task-1" });

    const input = mount.querySelector<HTMLTextAreaElement>("textarea")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(input, "Test build");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      mount.querySelector<HTMLButtonElement>('button[type="submit"]')!.click();
    });
    expect(command).toHaveBeenLastCalledWith({ type: "test_app_event_task", scheduledTaskId: "task-1", text: "Test build" });
    expect(mount.textContent).toContain("Test event processed.");
    expect(mount.textContent).toContain("Test message");
  });
});
