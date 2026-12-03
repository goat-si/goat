// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, useState, useSyncExternalStore, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost, item } from "../../../../host/fakeHost.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import {
  useV1RequestDock,
  type Goat2ResolveRequest,
} from "../dock/useRequestDock.tsx";
import type { Goat2OpenRequest } from "../dock/requests.ts";
import {
  CUA_EMERGENCY_STOP_EVENT,
  ComputerUseApprovalDock,
  ComputerUseApprovalReceipt,
  ComputerUseEscStopHistoryLine,
  ComputerUseEscStopNotice,
  ComputerUsePermissionDock,
  ComputerUseResumeDock,
  ComputerUseStatusPill,
  ThreadComputerUseStrip,
  getCuaCopy,
  useEscEmergencyStop,
  type ComputerUseApprovalCategory,
  type ComputerUseSessionStatus,
  type CuaLocale,
} from "./index.ts";
import { isDesktopComputerUseCursor } from "./ThreadComputerUseStrip.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

async function render(element: ReactElement): Promise<{ container: HTMLDivElement; root: Root }> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

describe("ComputerUseStatusPill", () => {
  const ALL_STATUSES: ReadonlyArray<ComputerUseSessionStatus> = [
    "agent_controlling",
    "user_controlling",
    "waiting_for_you",
    "private_paused",
    "screen_locked",
    "permission_needed",
    "stopped",
  ];

  it("renders all 7 states cleanly in English with Esc hint, Return to {bot}, blue waiting dot, and SVG glyphs", async () => {
    const onReturn = vi.fn();
    const onResume = vi.fn();
    const { container } = await render(
      <div>
        {ALL_STATUSES.map((status) => (
          <ComputerUseStatusPill
            key={status}
            status={status}
            botName="Scout"
            pausedByHumanInput={status === "private_paused"}
            onReturnToBot={onReturn}
            onResume={onResume}
            locale="en"
          />
        ))}
      </div>,
    );

    expect(container.textContent).toContain("Agent controlling");
    expect(container.textContent).toContain("Esc to stop");
    expect(container.textContent).toContain("You're controlling");
    expect(container.textContent).toContain("Return to Scout");
    expect(container.textContent).toContain("Waiting for you");
    expect(container.textContent).toContain("Private (paused)");
    expect(container.textContent).toContain("Paused, you used the screen");
    expect(container.textContent).toContain("Resume");
    expect(container.textContent).toContain("Screen locked");
    expect(container.textContent).toContain("Permission needed");
    expect(container.textContent).toContain("Stopped");

    // Waiting for you dot uses #0169CC accent blue token.
    const waitingPill = container.querySelector('[data-cua-status-pill="waiting_for_you"]');
    const dot = waitingPill?.querySelector<HTMLElement>('[data-cua-status-dot=""]');
    expect(dot).not.toBeNull();
    expect(dot?.style.backgroundColor).toContain("--goat2-accent-blue");

    // Stopped pill uses crisp SVG icon, never a raw Unicode stop glyph.
    const stoppedPill = container.querySelector('[data-cua-status-pill="stopped"]');
    expect(stoppedPill?.querySelector("svg")).not.toBeNull();
    expect(stoppedPill?.textContent).not.toMatch(/[⏹🛑■]/u);

    const returnBtn = container.querySelector<HTMLButtonElement>('button[data-cua-return-to-bot=""]');
    expect(returnBtn).not.toBeNull();
    act(() => {
      returnBtn!.click();
    });
    expect(onReturn).toHaveBeenCalledTimes(1);

    const resumeBtn = container.querySelector<HTMLButtonElement>('button[data-cua-human-resume=""]');
    expect(resumeBtn).not.toBeNull();
    act(() => {
      resumeBtn!.click();
    });
    expect(onResume).toHaveBeenCalledTimes(1);
  });

  it("renders all 7 states cleanly in Korean", async () => {
    const ko = getCuaCopy("ko");
    const { container } = await render(
      <div>
        {ALL_STATUSES.map((status) => (
          <ComputerUseStatusPill
            key={status}
            status={status}
            botName="Scout"
            pausedByHumanInput={status === "private_paused"}
            onReturnToBot={() => {}}
            onResume={() => {}}
            locale="ko"
          />
        ))}
      </div>,
    );

    for (const status of ALL_STATUSES) {
      expect(container.textContent).toContain(ko.statusPills.labels[status]);
    }
    expect(container.textContent).toContain("Esc로 중지");
    expect(container.textContent).toContain("Scout에게 돌려주기");
    expect(container.textContent).toContain("화면을 사용해 일시 정지됨");
  });
});

describe("Physical Esc emergency stop notice, history line, and hook", () => {
  it("renders Esc stop notice and single-line history record with explicit-only Resume", async () => {
    const onResume = vi.fn();
    const { container, root } = await render(
      <div>
        <ComputerUseEscStopNotice onResume={onResume} targetSummary="Notes" locale="en" />
        <ComputerUseEscStopHistoryLine
          targetSummary="Notes"
          timestampLabel="14:02"
          onResume={onResume}
          locale="en"
        />
      </div>,
    );

    expect(container.querySelector('[data-cua-esc-stop-headline=""]')?.textContent).toBe(
      "Stopped computer use (Esc)",
    );
    expect(container.querySelector('[data-cua-esc-history-line=""]')?.textContent).toContain(
      "Stopped computer use (Esc) · Notes",
    );
    expect(onResume).not.toHaveBeenCalled();

    const resumeBtn = container.querySelector<HTMLButtonElement>('button[data-cua-esc-resume=""]');
    expect(resumeBtn?.disabled).toBe(false);
    act(() => {
      resumeBtn!.click();
    });
    expect(onResume).toHaveBeenCalledTimes(1);

    // Resuming state disables the button and shows Resuming…
    await act(async () => {
      root.render(
        <ComputerUseEscStopNotice onResume={onResume} resuming locale="en" />,
      );
    });
    const busyBtn = container.querySelector<HTMLButtonElement>('button[data-cua-esc-resume=""]');
    expect(busyBtn?.disabled).toBe(true);
    expect(busyBtn?.textContent).toBe("Resuming…");
  });

  it("handles active-session Escape without stealing Escape from inputs/modals or when inactive", async () => {
    const onStop = vi.fn();
    function Harness({ active }: { readonly active: boolean }) {
      useEscEmergencyStop({ active, onEmergencyStop: onStop });
      return (
        <div>
          <input data-test-input="" />
          <div role="dialog">
            <button type="button" data-test-modal-btn="">Close</button>
          </div>
          <button type="button" data-test-surface-btn="">Canvas</button>
        </div>
      );
    }

    const { container, root } = await render(<Harness active={false} />);

    // Inactive: Escape is ignored.
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).not.toHaveBeenCalled();

    // Active: Escape inside input or dialog is NOT stolen.
    await act(async () => {
      root.render(<Harness active={true} />);
    });
    const inputEl = container.querySelector<HTMLInputElement>("[data-test-input]")!;
    const modalBtn = container.querySelector<HTMLButtonElement>("[data-test-modal-btn]")!;
    const surfaceBtn = container.querySelector<HTMLButtonElement>("[data-test-surface-btn]")!;

    act(() => {
      inputEl.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      modalBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).not.toHaveBeenCalled();

    // Composing IME event is ignored.
    act(() => {
      surfaceBtn.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", isComposing: true, bubbles: true }),
      );
    });
    expect(onStop).not.toHaveBeenCalled();

    // Active outside modals/inputs: Escape triggers emergency stop.
    act(() => {
      surfaceBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).toHaveBeenCalledWith("keyboard");

    // Host CustomEvent triggers emergency stop immediately.
    act(() => {
      window.dispatchEvent(new CustomEvent(CUA_EMERGENCY_STOP_EVENT));
    });
    expect(onStop).toHaveBeenCalledWith("host");
  });
});

describe("ComputerUseApprovalDock, ComputerUseApprovalReceipt, ComputerUsePermissionDock, and dock wiring", () => {
  it("renders exact approval dock copy for all 4 categories in EN and KO and leaves single-line receipts", async () => {
    const onDecision = vi.fn();
    const categories: ReadonlyArray<{
      readonly category: ComputerUseApprovalCategory;
      readonly target: string;
      readonly actionLabel?: string;
    }> = [
      { category: "app", target: "Notes" },
      { category: "site", target: "github.com" },
      { category: "sensitive_action", target: "Mail", actionLabel: "send this email" },
      { category: "bring_to_front", target: "Safari" },
    ];

    const { container } = await render(
      <div>
        {categories.map((entry, idx) => (
          <ComputerUseApprovalDock
            key={entry.category}
            request={{
              requestId: `req-${idx}`,
              category: entry.category,
              botName: "Scout",
              target: entry.target,
              ...(entry.actionLabel ? { actionLabel: entry.actionLabel } : {}),
            }}
            onDecision={onDecision}
            locale="en"
          />
        ))}
        <ComputerUseApprovalReceipt
          decision="allowed_once"
          botName="Scout"
          target="Notes"
          timestampLabel="14:05"
          locale="en"
        />
      </div>,
    );

    expect(container.textContent).toContain("Allow Scout to use Notes on your computer?");
    expect(container.textContent).toContain("Runs in the background · won't take your cursor");
    expect(container.textContent).toContain("Allow once");
    expect(container.textContent).toContain("Always allow");
    expect(container.textContent).toContain("Deny");
    expect(container.textContent).toContain("Requested by Scout");
    expect(container.textContent).toContain("Allow Scout to use github.com in your browser?");
    expect(container.textContent).toContain("Allow Scout to send this email in Mail?");
    expect(container.textContent).toContain("Allow Scout to bring Safari to the front?");

    // Receipt is a concise single-line history entry with zero inline approval buttons.
    const receipt = container.querySelector('[data-cua-approval-receipt=""]');
    expect(receipt?.textContent).toContain("Allowed Notes once · Scout");
    expect(receipt?.querySelector("button")).toBeNull();

    // Korean parity check.
    const { container: koContainer } = await render(
      <ComputerUseApprovalDock
        request={{
          requestId: "req-ko",
          category: "app",
          botName: "Scout",
          target: "Notes",
        }}
        onDecision={onDecision}
        locale="ko"
      />,
    );
    expect(koContainer.textContent).toContain("Scout에게 이 컴퓨터의 Notes 사용을 허용할까요?");
    expect(koContainer.textContent).toContain("백그라운드에서 실행 · 내 커서를 빼앗지 않음");
    expect(koContainer.textContent).toContain("한 번 허용");
    expect(koContainer.textContent).toContain("항상 허용");
    expect(koContainer.textContent).toContain("거부");
    expect(koContainer.textContent).toContain("요청: Scout");
  });

  it("renders Permission needed dock card and Helper did not answer dock card cleanly", async () => {
    const onOpenSettings = vi.fn();
    const onNotNow = vi.fn();
    const onCheckAgain = vi.fn();

    const { container } = await render(
      <div>
        <ComputerUsePermissionDock
          request={{
            requestId: "perm-1",
            missingPermissions: "Accessibility and Screen Recording",
          }}
          onOpenSettings={onOpenSettings}
          onNotNow={onNotNow}
          locale="en"
        />
        <ComputerUsePermissionDock
          request={{
            requestId: "perm-2",
            helperUnreachable: true,
          }}
          onOpenSettings={onOpenSettings}
          onNotNow={onNotNow}
          onCheckAgain={onCheckAgain}
          locale="en"
        />
      </div>,
    );

    const permCard = container.querySelector('[data-cua-permission-mode="permission_needed"]');
    expect(permCard?.textContent).toContain("Permission needed");
    expect(permCard?.textContent).toContain("Open settings");
    expect(permCard?.textContent).toContain("Not now");

    act(() => {
      permCard!.querySelector<HTMLButtonElement>('button[data-cua-permission-action="open_settings"]')!.click();
      permCard!.querySelector<HTMLButtonElement>('button[data-cua-permission-action="not_now"]')!.click();
    });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
    expect(onNotNow).toHaveBeenCalledWith("perm-1");

    const unreachableCard = container.querySelector('[data-cua-permission-mode="helper_unreachable"]');
    expect(unreachableCard?.textContent).toContain("Helper did not answer");
    expect(unreachableCard?.textContent).toContain("do not need to be re-granted");
    act(() => {
      unreachableCard!.querySelector<HTMLButtonElement>('button[data-cua-permission-action="check_again"]')!.click();
    });
    expect(onCheckAgain).toHaveBeenCalledTimes(1);
  });

  it("wires useV1RequestDock to render ComputerUseApprovalDock and ComputerUsePermissionDock and sends resolve payloads", async () => {
    const resolved: Goat2ResolveRequest[] = [];
    const onOpenSettings = vi.fn();

    function DockHarness({
      openRequests,
      requestItems,
      locale = "en",
    }: {
      readonly openRequests: ReadonlyArray<Goat2OpenRequest>;
      readonly requestItems: Readonly<Record<string, ReturnType<typeof item>>>;
      readonly locale?: CuaLocale;
    }) {
      const [draft, setDraft] = useState("");
      const dock = useV1RequestDock({
        threadId: "thread-1",
        openRequests,
        requestItems,
        draft,
        setDraft,
        botName: "Scout",
        onOpenComputerUseSettings: onOpenSettings,
        locale,
        resolve: async (body) => {
          resolved.push(body);
          return null;
        },
      });
      return <div data-test-dock={dock.active ?? "none"}>{dock.drawer}</div>;
    }

    const T = "2026-12-01T12:00:00.000Z";
    const appApprovalItem = item("thread-1", "run-1", "it-1", T, {
      type: "approval_request",
      requestId: "req-notes",
      requestKind: "computer_use_app",
      prompt: "Notes",
      options: [
        { decision: "accept", label: "Allow once" },
        { decision: "acceptAlways", label: "Always allow" },
        { decision: "decline", label: "Deny" },
      ],
    });

    const { container, root } = await render(
      <DockHarness
        openRequests={[
          {
            requestId: "req-notes",
            runId: "run-1",
            itemId: "it-1",
            kind: "approval",
            summary: "Allow Scout to use Notes",
            computerUseApp: { app: "Notes" },
            at: T,
          },
        ]}
        requestItems={{ "req-notes": appApprovalItem }}
      />,
    );

    expect(container.querySelector('[data-cua-approval-dock=""]')).not.toBeNull();
    expect(container.textContent).toContain("Allow Scout to use Notes on your computer?");
    expect(container.textContent).toContain("Requested by Scout");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-cua-action="always_allow"]')!.click();
    });
    expect(resolved).toEqual([{ requestId: "req-notes", outcome: "acceptAlways" }]);

    // Permission-needed request docks with Open settings / Not now.
    resolved.length = 0;
    await act(async () => {
      root.render(
        <DockHarness
          openRequests={[
            {
              requestId: "req-perm",
              runId: "run-1",
              itemId: null,
              kind: "computer_use_permission",
              summary: "Accessibility permission missing",
              at: T,
            },
          ]}
          requestItems={{}}
        />,
      );
    });

    expect(container.querySelector('[data-cua-permission-dock=""]')).not.toBeNull();
    expect(container.textContent).toContain("Permission needed");
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-cua-permission-action="open_settings"]')!.click();
      container.querySelector<HTMLButtonElement>('button[data-cua-permission-action="not_now"]')!.click();
    });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
    expect(resolved).toEqual([{ requestId: "req-perm", outcome: "cancel" }]);

    // HostDesk item-less "Paused, you used the screen" docks with Resume (accept) and Keep paused (decline).
    resolved.length = 0;
    await act(async () => {
      root.render(
        <DockHarness
          openRequests={[
            {
              requestId: "cua_resume_1",
              runId: "run-1",
              itemId: null,
              kind: "approval",
              summary: "Paused, you used the screen",
              context:
                "GOAT's computer use stopped sending input to apps when you used the mouse or keyboard. Approve to resume it; Decline keeps it paused.",
              at: T,
            },
          ]}
          requestItems={{}}
        />,
      );
    });

    expect(container.querySelector('[data-cua-resume-dock=""]')).not.toBeNull();
    expect(container.textContent).toContain("Paused, you used the screen");
    expect(container.textContent).toContain("Resume");
    expect(container.textContent).toContain("Keep paused");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-cua-resume-action="resume"]')!.click();
    });
    expect(resolved).toEqual([{ requestId: "cua_resume_1", outcome: "accept" }]);

    // Keep paused sends outcome: "decline".
    resolved.length = 0;
    await act(async () => {
      root.render(
        <DockHarness
          openRequests={[
            {
              requestId: "cua_resume_2",
              runId: "run-1",
              itemId: null,
              kind: "approval",
              summary: "Paused, you used the screen",
              at: T,
            },
          ]}
          requestItems={{}}
        />,
      );
    });

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-cua-resume-action="keep_paused"]')!.click();
    });
    expect(resolved).toEqual([{ requestId: "cua_resume_2", outcome: "decline" }]);

    // ComputerUseResumeDock Korean locale copy check.
    const { container: koResumeContainer } = await render(
      <ComputerUseResumeDock
        request={{ requestId: "cua_resume_ko" }}
        onResume={() => {}}
        onKeepPaused={() => {}}
        locale="ko"
      />,
    );
    expect(koResumeContainer.textContent).toContain("화면을 사용해 일시 정지됨");
    expect(koResumeContainer.textContent).toContain("재개");
    expect(koResumeContainer.textContent).toContain("일시 정지 유지");
  });
});

describe("ThreadComputerUseStrip and HostClient emergency-stop wiring", () => {
  it("renders null when idle, shows live pills when active, triggers stop on Esc, and requires explicit Resume when stopped", async () => {
    const onStop = vi.fn();
    const onResume = vi.fn();
    const onReturn = vi.fn();
    const onResumePause = vi.fn();
    const onOpenSettings = vi.fn();

    const { container, root } = await render(
      <ThreadComputerUseStrip
        emergencyStopped={false}
        cursorPhase={null}
        dockState="idle"
        botName="Scout"
        onStopComputerUse={onStop}
        onResumeComputerUse={onResume}
        onReturnToBot={onReturn}
        onResumePause={onResumePause}
        onOpenSettings={onOpenSettings}
        locale="en"
      />,
    );

    // Idle non-CUA thread stays completely uncluttered.
    expect(container.innerHTML).toBe("");

    // Active agent controlling renders pill + Esc to stop; pressing Esc triggers onStopComputerUse.
    await act(async () => {
      root.render(
        <ThreadComputerUseStrip
          emergencyStopped={false}
          cursorPhase="acting"
          dockState="idle"
          botName="Scout"
          onStopComputerUse={onStop}
          onResumeComputerUse={onResume}
          locale="en"
        />,
      );
    });
    expect(container.querySelector('[data-cua-status-pill="agent_controlling"]')).not.toBeNull();
    expect(container.textContent).toContain("Esc to stop");

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).toHaveBeenCalledWith("Stopped computer use (Esc)");

    // Yielded cursor shows You're controlling + Return to Scout.
    await act(async () => {
      root.render(
        <ThreadComputerUseStrip
          emergencyStopped={false}
          cursorPhase="yielded"
          dockState="idle"
          botName="Scout"
          onStopComputerUse={onStop}
          onResumeComputerUse={onResume}
          onReturnToBot={onReturn}
          locale="en"
        />,
      );
    });
    expect(container.querySelector('[data-cua-status-pill="user_controlling"]')).not.toBeNull();
    expect(container.textContent).toContain("Return to Scout");

    // Emergency stopped renders Stopped pill + Esc stop notice, never auto-resuming.
    await act(async () => {
      root.render(
        <ThreadComputerUseStrip
          emergencyStopped={true}
          emergencyReason="Stopped computer use (Esc)"
          stoppedAt={1_700_000_000_000}
          cursorPhase="acting"
          dockState="idle"
          botName="Scout"
          onStopComputerUse={onStop}
          onResumeComputerUse={onResume}
          locale="en"
        />,
      );
    });
    expect(container.querySelector('[data-cua-status-pill="stopped"]')).not.toBeNull();
    expect(container.querySelector('[data-cua-esc-stop-notice=""]')).not.toBeNull();
    expect(onResume).not.toHaveBeenCalled();

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-cua-esc-resume=""]')!.click();
    });
    expect(onResume).toHaveBeenCalledTimes(1);
  });

  it("ignores browser tab cursors and resting phase and only arms host-wide Esc during active desktop control", async () => {
    const makeCursor = (targetId: string, phase: string) => ({
      identity: {
        environmentId: "local",
        runId: "run-1",
        turnId: "turn-1",
        targetId,
        generation: 1,
        sequence: 1,
      },
      phase,
    });

    // Helper discrimination: browser tabs and hidden/resting are never desktop CUA control.
    expect(isDesktopComputerUseCursor(makeCursor("tab:1", "moving"))).toBe(false);
    expect(isDesktopComputerUseCursor(makeCursor("12345678-1234-1234-1234-123456789abc", "moving"))).toBe(false);
    expect(isDesktopComputerUseCursor(makeCursor("tab_42", "acting"))).toBe(false);
    expect(isDesktopComputerUseCursor(makeCursor("tab", "thinking"))).toBe(false);
    expect(isDesktopComputerUseCursor(makeCursor("tab:1", "resting"))).toBe(false);
    expect(isDesktopComputerUseCursor(makeCursor("desktop:Notes", "resting"))).toBe(false);
    expect(isDesktopComputerUseCursor(makeCursor("desktop:Notes", "hidden"))).toBe(false);
    expect(isDesktopComputerUseCursor(makeCursor("desktop:Notes", "moving"))).toBe(true);
    expect(isDesktopComputerUseCursor(makeCursor("desktop:Notes", "acting"))).toBe(true);
    expect(isDesktopComputerUseCursor(makeCursor("desktop:Notes", "thinking"))).toBe(true);
    expect(isDesktopComputerUseCursor(makeCursor("desktop:Notes", "yielded"))).toBe(true);

    const onStop = vi.fn();
    const onResume = vi.fn();
    const onReturn = vi.fn();

    // Browser tab cursor ("tab:1", moving) must NOT show "Agent controlling" and must NOT arm Esc.
    const { container, root } = await render(
      <ThreadComputerUseStrip
        emergencyStopped={false}
        cursor={makeCursor("tab:1", "moving")}
        dockState="idle"
        botName="Scout"
        onStopComputerUse={onStop}
        onResumeComputerUse={onResume}
        onReturnToBot={onReturn}
        locale="en"
      />,
    );
    expect(container.innerHTML).toBe("");
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).not.toHaveBeenCalled();

    // Browser tab cursor ("tab:1", resting) stays inert.
    await act(async () => {
      root.render(
        <ThreadComputerUseStrip
          emergencyStopped={false}
          cursor={makeCursor("tab:1", "resting")}
          dockState="idle"
          botName="Scout"
          onStopComputerUse={onStop}
          onResumeComputerUse={onResume}
          onReturnToBot={onReturn}
          locale="en"
        />,
      );
    });
    expect(container.innerHTML).toBe("");
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).not.toHaveBeenCalled();

    // Desktop app cursor in "resting" phase must NOT show "Agent controlling" or arm Esc.
    await act(async () => {
      root.render(
        <ThreadComputerUseStrip
          emergencyStopped={false}
          cursor={makeCursor("desktop:Notes", "resting")}
          dockState="idle"
          botName="Scout"
          onStopComputerUse={onStop}
          onResumeComputerUse={onResume}
          onReturnToBot={onReturn}
          locale="en"
        />,
      );
    });
    expect(container.innerHTML).toBe("");
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).not.toHaveBeenCalled();

    // Desktop app cursor in "yielded" phase shows "You're controlling" + "Return to Scout" and does NOT arm host-wide Esc.
    await act(async () => {
      root.render(
        <ThreadComputerUseStrip
          emergencyStopped={false}
          cursor={makeCursor("desktop:Notes", "yielded")}
          dockState="idle"
          botName="Scout"
          onStopComputerUse={onStop}
          onResumeComputerUse={onResume}
          onReturnToBot={onReturn}
          locale="en"
        />,
      );
    });
    expect(container.querySelector('[data-cua-status-pill="user_controlling"]')).not.toBeNull();
    expect(container.textContent).toContain("Return to Scout");
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).not.toHaveBeenCalled();

    // Active desktop app cursor ("moving") shows "Agent controlling" and DOES arm host-wide Esc.
    await act(async () => {
      root.render(
        <ThreadComputerUseStrip
          emergencyStopped={false}
          cursor={makeCursor("desktop:Notes", "moving")}
          dockState="idle"
          botName="Scout"
          onStopComputerUse={onStop}
          onResumeComputerUse={onResume}
          onReturnToBot={onReturn}
          locale="en"
        />,
      );
    });
    expect(container.querySelector('[data-cua-status-pill="agent_controlling"]')).not.toBeNull();
    expect(container.textContent).toContain("Agent controlling");
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onStop).toHaveBeenCalledWith("Stopped computer use (Esc)");
  });

  it("wires HostClient stopComputerUse / resumeComputerUse / computer_use_state and dispatches emergency-stop event on false->true", async () => {
    const fake = new FakeHost(demoWorld(), { runStepMs: 60_000 });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });

    const events: Array<{ reason: string | null }> = [];
    const onStopEvent = (event: Event) => {
      const detail = (event as CustomEvent<{ reason: string | null }>).detail;
      events.push(detail);
    };
    window.addEventListener(CUA_EMERGENCY_STOP_EVENT, onStopEvent);
    cleanups.push(() => window.removeEventListener(CUA_EMERGENCY_STOP_EVENT, onStopEvent));

    expect(client.getSnapshot().computerUseState).toEqual({
      emergencyStopped: false,
      reason: null,
      stoppedAt: null,
    });

    const stopResult = await client.stopComputerUse("Stopped computer use (Esc)");
    expect(stopResult.ok).toBe(true);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });

    expect(client.getSnapshot().computerUseState?.emergencyStopped).toBe(true);
    expect(client.getSnapshot().computerUseState?.reason).toBe("Stopped computer use (Esc)");
    expect(events).toEqual([{ reason: "Stopped computer use (Esc)" }]);

    // Re-emitting emergencyStopped: true does not re-fire the transition event.
    fake.emitComputerUseState({ emergencyStopped: true, reason: "Still stopped" });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(events).toHaveLength(1);

    // Explicit resume clears emergencyStopped.
    const resumeResult = await client.resumeComputerUse();
    expect(resumeResult.ok).toBe(true);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    expect(client.getSnapshot().computerUseState?.emergencyStopped).toBe(false);
  });

  it("keeps ThreadComputerUseStrip mounted and Esc emergency stop armed while browser cursor frames interleave with OS desktop CUA", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open", runStepMs: 60_000 });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });

    const threadId = Object.keys(client.getSnapshot().state.cards)[0]!;
    const unwatch = client.watchThread(threadId);
    cleanups.push(unwatch);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 25));
    });

    const onStop = vi.fn();
    const onResume = vi.fn();

    function LiveCursorStripHarness() {
      const desktopCursor = useSyncExternalStore(
        (listener) => client.subscribeThreadAgentCursor(threadId, listener),
        () => client.getThreadDesktopAgentCursor(threadId),
        () => null,
      );
      return (
        <ThreadComputerUseStrip
          emergencyStopped={false}
          cursor={desktopCursor}
          dockState="idle"
          botName="Scout"
          onStopComputerUse={onStop}
          onResumeComputerUse={onResume}
          locale="en"
        />
      );
    }

    const { container } = await render(<LiveCursorStripHarness />);
    expect(container.innerHTML).toBe("");

    const pushCursor = (targetId: string, phase: "moving" | "acting" | "hidden", sequence: number) => {
      fake.emitAgentCursor(threadId, {
        identity: {
          environmentId: "local",
          runId: "run-1",
          turnId: "turn-1",
          targetId,
          generation: 1,
          sequence,
        },
        phase,
        point: { fx: 0.4, fy: 0.6 },
        label: "Scout",
      });
    };

    // Desktop CUA starts acting on Notes -> strip mounts and Esc is armed.
    await act(async () => {
      pushCursor("desktop:Notes", "acting", 1);
    });
    expect(container.querySelector('[data-cua-status-pill="agent_controlling"]')).not.toBeNull();

    // Browser cursor animates and then hides on the same thread -> desktop strip MUST stay mounted and Esc MUST stay armed!
    await act(async () => {
      pushCursor("tab:1", "moving", 2);
      pushCursor("tab:1", "acting", 3);
      pushCursor("tab:1", "hidden", 4);
    });
    expect(container.querySelector('[data-cua-status-pill="agent_controlling"]')).not.toBeNull();
    expect(client.getThreadDesktopAgentCursor(threadId)?.identity.targetId).toBe("desktop:Notes");

    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onStop).toHaveBeenCalledWith("Stopped computer use (Esc)");

    // Another active browser tab stays alive when desktop:Notes hides -> strip cleanly unmounts and Esc disarms.
    onStop.mockClear();
    await act(async () => {
      pushCursor("tab:1", "moving", 5);
      pushCursor("desktop:Notes", "hidden", 6);
    });
    expect(container.innerHTML).toBe("");
    expect(client.getThreadAgentCursor(threadId, "tab:1")?.phase).toBe("moving");
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(onStop).not.toHaveBeenCalled();
  });
});

describe("CUA UI design hygiene and theme token guards", () => {
  it("uses CSS theme tokens with zero un-tokenized light hexes, zero Unicode stop glyphs, zero em-dashes in copy, and zero native title attributes", () => {
    const forbiddenNeutralLightHex =
      /#(?:ffffff|fafafa|f7f7f7|f3f3f3|f2f2f3|f0f0f0|ededed|ececec|e8e8e8|e2e2e2|dfdfdf|dadada|d9d9d9|bdbdbd|8f8f8f|5d5d5d|0d0d0d)\b/gi;
    const cuaFiles = [
      "cuaCopy.ts",
      "cuaIcons.tsx",
      "ComputerUseStatusPill.tsx",
      "ComputerUseEscStopNotice.tsx",
      "ComputerUseApprovalDock.tsx",
      "ThreadComputerUseStrip.tsx",
    ];
    for (const file of cuaFiles) {
      const fullPath = path.resolve(import.meta.dirname, file);
      const raw = fs.readFileSync(fullPath, "utf8");
      const cleaned = raw
        .split("\n")
        .filter((line) => {
          const trimmed = line.trim();
          return !trimmed.startsWith("//") && !trimmed.startsWith("*") && !trimmed.startsWith("/*");
        })
        .join("\n")
        .replace(/var\(--goat2-[^)]+\)/g, "");
      expect(cleaned.match(forbiddenNeutralLightHex), `${file} has raw light hex`).toBeNull();
      expect(raw, `${file} must not use raw Unicode stop glyphs`).not.toMatch(/[⏹🛑■]/u);
      expect(raw, `${file} must not use native HTML title attributes`).not.toMatch(/\btitle=/);
    }

    const copyRaw = fs.readFileSync(path.resolve(import.meta.dirname, "cuaCopy.ts"), "utf8");
    expect(copyRaw).not.toContain("—");
  });
});
