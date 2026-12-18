// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { threadsOnScreen } from "../notifications/ThreadNotifications.tsx";
import { createHostRoutinesStore } from "../settings/routines/hostAdapter.ts";
import { RoutinesGlobalSettingsMain } from "../settings/routines/RoutinesGlobalSettingsMain.tsx";
import { createHostSecretsStore } from "../settings/secrets/hostAdapter.ts";
import { UiStore } from "../ui-state/uiState.ts";
import { ThreadComputerUseStrip } from "../surfaces.ts";
import { executeReturnToBotAction } from "./ThreadMode.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let hostEl: HTMLDivElement | null = null;
let root: Root | null = null;

function mount(node: ReactElement): HTMLDivElement {
  hostEl = document.createElement("div");
  document.body.appendChild(hostEl);
  root = createRoot(hostEl);
  act(() => {
    root!.render(node);
  });
  return hostEl;
}

afterEach(() => {
  if (root) {
    act(() => {
      root!.unmount();
    });
    root = null;
  }
  if (hostEl) {
    hostEl.remove();
    hostEl = null;
  }
  localStorage.clear();
});

describe("executeReturnToBotAction & ThreadComputerUseStrip in-flight guard", () => {
  it("resolves an active handoff and clears the desktop cursor only when the host succeeds", async () => {
    const resolveHandoff = vi.fn().mockResolvedValue({ ok: true });
    const resumeComputerUse = vi.fn().mockResolvedValue({ ok: true });
    const clearThreadAgentCursor = vi.fn();
    const setError = vi.fn();

    await executeReturnToBotAction({
      cardId: "thread-1",
      openHandoffRequestId: "req-handoff-1",
      emergencyStopped: false,
      resolveHandoff,
      resumeComputerUse,
      clearThreadAgentCursor,
      setError,
      translate: (key) => key,
    });

    expect(resolveHandoff).toHaveBeenCalledWith("thread-1", "req-handoff-1");
    expect(resumeComputerUse).not.toHaveBeenCalled();
    expect(clearThreadAgentCursor).toHaveBeenCalledWith("thread-1");
    expect(setError).not.toHaveBeenCalled();
  });

  it("refuses to send no-op resume_computer_use or clear the cursor when no handoff/pause/emergency-stop is active", async () => {
    const resolveHandoff = vi.fn().mockResolvedValue({ ok: true });
    const resumeComputerUse = vi.fn().mockResolvedValue({ ok: true });
    const clearThreadAgentCursor = vi.fn();
    const setError = vi.fn();

    await executeReturnToBotAction({
      cardId: "thread-1",
      openHandoffRequestId: null,
      emergencyStopped: false,
      resolveHandoff,
      resumeComputerUse,
      clearThreadAgentCursor,
      setError,
      translate: (key) => `translated:${key}`,
    });

    expect(resolveHandoff).not.toHaveBeenCalled();
    expect(resumeComputerUse).not.toHaveBeenCalled();
    expect(clearThreadAgentCursor).not.toHaveBeenCalled();
    expect(setError).toHaveBeenCalledWith("translated:cua.returnToBot.noActiveHandoff");
  });

  it("disables the Return to bot button while an async return action is in flight so double-clicks submit once", async () => {
    let finishReturn!: () => void;
    const onReturnToBot = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          finishReturn = resolve;
        }),
    );

    const container = mount(
      <ThreadComputerUseStrip
        emergencyStopped={false}
        cursorPhase="yielded"
        botName="GOAT"
        onStopComputerUse={vi.fn()}
        onResumeComputerUse={vi.fn()}
        onReturnToBot={onReturnToBot}
      />,
    );

    const button = Array.from(container.querySelectorAll("button")).find((btn) =>
      /Return to GOAT/i.test(btn.textContent ?? ""),
    ) as HTMLButtonElement | undefined;
    expect(button).toBeDefined();

    act(() => {
      button!.click();
      button!.click();
    });

    expect(onReturnToBot).toHaveBeenCalledTimes(1);
    expect(button!.disabled).toBe(true);

    await act(async () => {
      finishReturn();
      await Promise.resolve();
    });

    expect(button!.disabled).toBe(false);
  });
});

describe("Routines UiState mode integration", () => {
  it("supports routines mode cleanly in UiStore and does not suppress thread notifications while viewing Routines", () => {
    const store = new UiStore({ mode: "threads", threadId: "t-1" }, null);
    expect(threadsOnScreen(store.get(), { cards: {}, bots: {}, cardsCaughtUp: true })).toEqual(["t-1"]);

    store.set({ mode: "routines" });
    expect(store.get().mode).toBe("routines");
    expect(threadsOnScreen(store.get(), { cards: {}, bots: {}, cardsCaughtUp: true })).toEqual([]);

    // Direct store writes (notifications, tray menu, history) immediately leave routines mode.
    store.set({ mode: "threads", threadId: "t-2" });
    expect(store.get().mode).toBe("threads");
    expect(store.get().threadId).toBe("t-2");
    expect(threadsOnScreen(store.get(), { cards: {}, bots: {}, cardsCaughtUp: true })).toEqual(["t-2"]);
  });
});

describe("Secrets & Routines host adapters timeout handling and interval validation", () => {
  it("maps transient no_answer timeouts to retryable error instead of permanent unavailable", async () => {
    const mockClient = {
      getSnapshot: () => ({ connection: "open" }),
      command: vi.fn().mockResolvedValue({
        ok: false,
        error: { code: "timeout", reason: "no_answer", message: "Host timed out" },
      }),
    } as unknown as HostClient;

    const secretsRes = await createHostSecretsStore(mockClient).listSecrets();
    expect(secretsRes).toEqual({ ok: false, kind: "error", message: "Host timed out" });

    const routinesRes = await createHostRoutinesStore(mockClient).listRoutines();
    expect(routinesRes).toEqual({ ok: false, kind: "error", message: "Host timed out" });
  });

  it("rejects global default interval values above 43200 with a validation error instead of silently resetting", () => {
    const container = mount(<RoutinesGlobalSettingsMain onOpenRoutines={vi.fn()} />);

    const input = container.querySelector('input[type="number"]') as HTMLInputElement | null;
    const form = container.querySelector("form") as HTMLFormElement | null;
    expect(input).not.toBeNull();
    expect(form).not.toBeNull();

    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    act(() => {
      setter?.call(input, "50000");
      input!.dispatchEvent(new Event("input", { bubbles: true }));
      input!.dispatchEvent(new Event("change", { bubbles: true }));
    });

    act(() => {
      form!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });

    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    expect(container.textContent ?? "").not.toMatch(/Defaults saved|기본값이 저장되었어요/i);
  });
});
