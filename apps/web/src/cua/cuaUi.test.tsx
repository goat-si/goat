// @vitest-environment jsdom
import { act, useState, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { item } from "../host/fakeHost.ts";
import {
  useV1RequestDock,
  type Goat2ResolveRequest,
} from "../dock/useRequestDock.tsx";
import type { Goat2OpenRequest } from "../dock/requests.ts";
import { CUA_EMERGENCY_STOP_EVENT, ComputerUseEscStopHistoryLine, useEscEmergencyStop } from "./ComputerUseEscStopNotice.tsx";
import {
  ComputerUseApprovalDock,
  ComputerUsePermissionDock,
  ComputerUseResumeDock,
  type ComputerUseApprovalRequestView,
} from "./ComputerUseApprovalDock.tsx";
import { ComputerUseApprovalReceipt } from "./ComputerUseApprovalReceipt.tsx";
import { ComputerUseStatusPill } from "./ComputerUseStatusPill.tsx";
import { ThreadComputerUseStrip, type ThreadComputerUseStripProps } from "./ThreadComputerUseStrip.tsx";
import { getCuaCopy, type ComputerUseSessionStatus, type CuaLocale } from "./cuaCopy.ts";
import { isDesktopComputerUseCursor } from "./ThreadComputerUseStrip.tsx";
import { DOCK_PANELS } from "../dock/deferredDockPanels.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

async function render(element: ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const rerender = (next: ReactElement) => act(async () => {
    root.render(next);
  });
  await rerender(element);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, rerender };
}

beforeAll(async () => { await Promise.all(DOCK_PANELS.map((panel) => panel.preload())); });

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

  async function renderStatuses(locale: CuaLocale, onReturn?: () => void, onResume?: () => void) {
    const { container } = await render(
      <div>
        {ALL_STATUSES.map((status) => (
          <ComputerUseStatusPill
            key={status}
            status={status}
            botName="Scout"
            pausedByHumanInput={status === "private_paused"}
            onReturnToBot={onReturn ?? (() => {})}
            onResume={onResume ?? (() => {})}
            locale={locale}
          />
        ))}
      </div>,
    );

    return container;
  }

  it("renders all 7 states cleanly in English with Esc hint, Return to {bot}, blue waiting dot, and SVG glyphs", async () => {
    const onReturn = vi.fn();
    const onResume = vi.fn();
    const container = await renderStatuses("en", onReturn, onResume);
    expect(container.textContent).toContain("Agent controlling");
    expect(container.textContent).toContain("Stop");
    expect(container.textContent).toContain("You're controlling");
    expect(container.textContent).toContain("Return to Scout");
    expect(container.textContent).toContain("Waiting for you");
    expect(container.textContent).toContain("Private (paused)");
    expect(container.textContent).toContain("Paused, you used the screen");
    expect(container.textContent).toContain("Resume");
    expect(container.textContent).toContain("Screen locked");
    expect(container.textContent).toContain("Permission needed");
    expect(container.textContent).toContain("Stopped");

    // Waiting for you dot uses the needs-you signal token.
    const waitingPill = container.querySelector('[data-cua-status-pill="waiting_for_you"]');
    const dot = waitingPill?.querySelector<HTMLElement>('[data-cua-status-dot=""]');
    expect(dot).not.toBeNull();
    expect(dot?.style.backgroundColor).toContain("--signal-needs");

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
    const container = await renderStatuses("ko");

    for (const status of ALL_STATUSES) {
      expect(container.textContent).toContain(ko.statusPills.labels[status]);
    }
    expect(container.textContent).toContain("중지");
    expect(container.textContent).toContain("Scout에게 돌려주기");
    expect(container.textContent).toContain("화면을 사용해 일시 정지됨");
  });
});

function keyDown(target: EventTarget, key: string, options: KeyboardEventInit = {}) {
  target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, ...options }));
}

describe("Physical Esc emergency stop history line and hook", () => {
  it("renders single-line Esc stop history record with explicit-only Resume", async () => {
    const onResume = vi.fn();
    const history = { targetSummary: "Notes", timestampLabel: "14:02", onResume, locale: "en" } as const;
    const { container, rerender } = await render(<ComputerUseEscStopHistoryLine {...history} />);

    expect(container.querySelector('[data-cua-esc-history-line=""]')?.textContent).toContain(
      "Stopped computer use · Notes",
    );
    expect(onResume).not.toHaveBeenCalled();

    const resumeBtn = container.querySelector<HTMLButtonElement>('button[data-cua-esc-history-resume=""]');
    expect(resumeBtn?.disabled).toBe(false);
    act(() => {
      resumeBtn!.click();
    });
    expect(onResume).toHaveBeenCalledTimes(1);

    // Resuming state disables the button and shows Resuming…
    await rerender(<ComputerUseEscStopHistoryLine {...history} resuming />);
    const busyBtn = container.querySelector<HTMLButtonElement>('button[data-cua-esc-history-resume=""]');
    expect(busyBtn?.disabled).toBe(true);
    expect(busyBtn?.textContent).toBe("Resuming…");
  });

  it("ignores bare Escape everywhere and triggers emergency stop only on non-conflicting panic chords", async () => {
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

    const { container, rerender } = await render(<Harness active={false} />);

    // Inactive: both bare Escape and panic chords are ignored.
    act(() => {
      keyDown(window, "Escape");
      keyDown(window, "Escape", { code: "Escape", metaKey: true, shiftKey: true });
      keyDown(window, ".", { code: "Period", metaKey: true });
    });
    expect(onStop).not.toHaveBeenCalled();

    // Active: bare Escape is NEVER intercepted (inputs, dialogs, or canvas), nor is Cmd+Option+Esc.
    await rerender(<Harness active={true} />);
    const inputEl = container.querySelector<HTMLInputElement>("[data-test-input]")!;
    const modalBtn = container.querySelector<HTMLButtonElement>("[data-test-modal-btn]")!;
    const surfaceBtn = container.querySelector<HTMLButtonElement>("[data-test-surface-btn]")!;

    act(() => {
      keyDown(inputEl, "Escape");
      keyDown(modalBtn, "Escape");
      keyDown(surfaceBtn, "Escape");
      keyDown(surfaceBtn, "Escape", { metaKey: true, altKey: true });
      keyDown(surfaceBtn, "Escape", { metaKey: true, shiftKey: true, isComposing: true });
    });
    expect(onStop).not.toHaveBeenCalled();

    // Active: Cmd/Ctrl+Shift+Escape and Cmd/Ctrl+. trigger emergency stop.
    act(() => keyDown(surfaceBtn, "Escape", { code: "Escape", metaKey: true, shiftKey: true }));
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onStop).toHaveBeenCalledWith("keyboard");

    onStop.mockClear();
    act(() => keyDown(inputEl, ".", { code: "Period", ctrlKey: true }));
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onStop).toHaveBeenCalledWith("keyboard");

    // Dead CUA_EMERGENCY_STOP_EVENT listener is removed: host state flows through HostSnapshot.
    onStop.mockClear();
    act(() => {
      window.dispatchEvent(new CustomEvent(CUA_EMERGENCY_STOP_EVENT));
    });
    expect(onStop).not.toHaveBeenCalled();
  });
});

function approval(requestId: string, details: Omit<ComputerUseApprovalRequestView, "requestId" | "botName">) {
  return { requestId, botName: "Scout", ...details };
}

describe("ComputerUseApprovalDock, ComputerUseApprovalReceipt, ComputerUsePermissionDock, and dock wiring", () => {
  it("renders exact approval dock copy for all 4 categories in EN and KO and leaves single-line receipts", async () => {
    const onDecision = vi.fn();
    const categories = [
      { category: "app", target: "Notes" },
      { category: "site", target: "github.com" },
      { category: "sensitive_action", target: "Mail", actionLabel: "send this email" },
      { category: "bring_to_front", target: "Safari" },
    ] as const;

    const { container } = await render(
      <div>
        {categories.map((entry, idx) => (
          <ComputerUseApprovalDock
            key={entry.category}
            request={approval(`req-${idx}`, entry)}
            onDecision={onDecision}
            locale="en"
          />
        ))}
        <ComputerUseApprovalReceipt
          decision="allowed_once" botName="Scout" target="Notes" timestampLabel="14:05" locale="en"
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
        request={approval("req-ko", { category: "app", target: "Notes" })}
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
    const props = { onOpenSettings, onNotNow, locale: "en" } as const;
    const { container } = await render(
      <div>
        <ComputerUsePermissionDock
          {...props}
          request={{ requestId: "perm-1", missingPermissions: "Accessibility and Screen Recording" }}
        />
        <ComputerUsePermissionDock
          {...props}
          request={{ requestId: "perm-2", helperUnreachable: true }}
          onCheckAgain={onCheckAgain}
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

    function DockHarness({ openRequests, requestItems }: {
      openRequests: ReadonlyArray<Goat2OpenRequest>;
      requestItems: Readonly<Record<string, ReturnType<typeof item>>>;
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
        locale: "en",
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

    const { container, rerender } = await render(
      <DockHarness
        openRequests={[{
          requestId: "req-notes",
          runId: "run-1",
          itemId: "it-1",
          kind: "approval",
          summary: "Allow Scout to use Notes",
          computerUseApp: { app: "Notes" },
          at: T,
        }]}
        requestItems={{ "req-notes": appApprovalItem }}
      />,
    );

    function showItemlessRequest(request: Pick<Goat2OpenRequest, "requestId" | "kind" | "summary" | "context">) {
      resolved.length = 0;
      const entry = { ...request, runId: "run-1", itemId: null, at: T };
      return rerender(<DockHarness openRequests={[entry]} requestItems={{}} />);
    }

    expect(container.querySelector('[data-cua-approval-dock=""]')).not.toBeNull();
    expect(container.textContent).toContain("Allow Scout to use Notes on your computer?");
    expect(container.textContent).toContain("Requested by Scout");

    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[data-cua-action="always_allow"]')!.click();
    });
    expect(resolved).toEqual([{ requestId: "req-notes", outcome: "acceptAlways" }]);

    // Permission-needed request docks with Open settings / Not now.
    await showItemlessRequest({
      requestId: "req-perm",
      kind: "computer_use_permission",
      summary: "Accessibility permission missing",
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
    await showItemlessRequest({
      requestId: "cua_resume_1",
      kind: "approval",
      summary: "Paused, you used the screen",
      context:
        "GOAT's computer use stopped sending input to apps when you used the mouse or keyboard. Approve to resume it; Decline keeps it paused.",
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
    await showItemlessRequest({
      requestId: "cua_resume_2",
      kind: "approval",
      summary: "Paused, you used the screen",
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

  it("avoids false background cursor promise on foreground-only / Win / Linux sessions and avoids macOS leaks in PermissionDock", async () => {
    const props = { onDecision: vi.fn(), locale: "en" } as const;
    const permissionProps = () => ({ onOpenSettings: () => {}, onNotNow: () => {}, locale: "en" } as const);
    const { container } = await render(
      <div>
        <ComputerUseApprovalDock
          {...props}
          request={approval("req-fg", { category: "app", target: "Firefox", inputMode: "foreground_only" })}
        />
        <ComputerUseApprovalDock
          {...props}
          request={approval("req-win", { category: "app", target: "Notepad" })}
          platform="windows"
        />
        <ComputerUsePermissionDock {...permissionProps()} request={{ requestId: "perm-linux" }} platform="linux" />
        <ComputerUsePermissionDock
          {...permissionProps()}
          request={{ requestId: "perm-win-unreach", helperUnreachable: true }}
          platform="windows"
        />
      </div>,
    );

    expect(container.textContent).toContain("May bring the window forward and move the cursor while acting");
    expect(container.textContent).not.toContain("Runs in the background · won't take your cursor");
    expect(container.textContent).not.toMatch(/macOS/i);
    expect(container.textContent).toContain("AT-SPI");
    expect(container.textContent).toContain("Retry the check or restart the helper");
  });
});

function stripProps() {
  return {
    emergencyStopped: false,
    onStopComputerUse: vi.fn(),
    onResumeComputerUse: vi.fn(),
    locale: "en",
  } satisfies ThreadComputerUseStripProps;
}

describe("ThreadComputerUseStrip and HostClient emergency-stop wiring", () => {
  it("renders null when idle, shows live pills when active, triggers stop on Esc, and requires explicit Resume when stopped", async () => {
    const props = { ...stripProps(), dockState: "idle", botName: "Scout" } as const;
    const { onStopComputerUse: onStop, onResumeComputerUse: onResume } = props;
    const onReturn = vi.fn();

    const { container, rerender } = await render(
      <ThreadComputerUseStrip
        {...props}
        cursorPhase={null}
        onReturnToBot={onReturn}
        onResumePause={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );

    // Idle non-CUA thread stays completely uncluttered.
    expect(container.innerHTML).toBe("");

    // Normal agent control does not mount the strip.
    // Keyboard Esc listening is owned solely by the app-root ComputerUseEmergencyStopCoordinator (no duplicate listener here).
    await rerender(<ThreadComputerUseStrip {...props} cursorPhase="acting" />);
    expect(container.querySelector('[data-cua-thread-strip]')).toBeNull();

    act(() => keyDown(window, "Escape"));
    expect(onStop).not.toHaveBeenCalled();

    // Yielded cursor shows You're controlling + Return to Scout.
    await rerender(<ThreadComputerUseStrip {...props} cursorPhase="yielded" onReturnToBot={onReturn} />);
    expect(container.querySelector('[data-cua-status-pill="user_controlling"]')).not.toBeNull();
    expect(container.textContent).toContain("Return to Scout");

    // Emergency stopped renders Stopped pill + Esc stop notice, never auto-resuming.
    await rerender(
      <ThreadComputerUseStrip
        {...props}
        emergencyStopped
        emergencyReason="Stopped computer use (Esc)"
        stoppedAt={1_700_000_000_000}
        cursorPhase="acting"
      />,
    );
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

    // Helper discrimination: browser tabs (including 4-tuple runtimeTabId) and hidden/resting are never desktop CUA control.
    const runtimeTabId = JSON.stringify(["goat2-local", "thread-1", null, "12345678-1234-1234-1234-123456789abc"]);
    expect(isDesktopComputerUseCursor(makeCursor(runtimeTabId, "acting"))).toBe(false);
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

    const props = { ...stripProps(), dockState: "idle", botName: "Scout", onReturnToBot: vi.fn() } as const;
    const strip = (targetId: string, phase: string) => (
      <ThreadComputerUseStrip {...props} cursor={makeCursor(targetId, phase)} />
    );
    const { container, rerender } = await render(strip("tab:1", "moving"));

    function expectInertCursor() {
      expect(container.innerHTML).toBe("");
      act(() => keyDown(window, "Escape"));
      expect(props.onStopComputerUse).not.toHaveBeenCalled();
    }

    // Browser tab cursors and resting desktop cursors must neither show control nor arm Esc.
    expectInertCursor();
    await rerender(strip("tab:1", "resting"));
    expectInertCursor();
    await rerender(strip("desktop:Notes", "resting"));
    expectInertCursor();

    // Desktop app cursor in "yielded" phase shows "You're controlling" + "Return to Scout" and does NOT arm host-wide Esc.
    await rerender(strip("desktop:Notes", "yielded"));
    expect(container.querySelector('[data-cua-status-pill="user_controlling"]')).not.toBeNull();
    expect(container.textContent).toContain("Return to Scout");
    act(() => keyDown(window, "Escape"));
    expect(props.onStopComputerUse).not.toHaveBeenCalled();

    // Normal desktop control does not mount the strip.
    await rerender(strip("desktop:Notes", "moving"));
    expect(container.querySelector('[data-cua-thread-strip]')).toBeNull();
    expect(props.onStopComputerUse).not.toHaveBeenCalled();
  });

  it("suppresses duplicate Resume and Open settings buttons when hasActiveDockDrawer is true", async () => {
    const props = stripProps();
    const paused = { ...props, dockState: "human_paused", onResumePause: vi.fn() } as const;
    const { container, rerender } = await render(
      <ThreadComputerUseStrip {...props} dockState="permission_needed" hasActiveDockDrawer onOpenSettings={vi.fn()} />,
    );
    expect(container.querySelector('[data-cua-status-pill="permission_needed"]')).not.toBeNull();
    expect(container.querySelector('[data-cua-open-settings-pill=""]')).toBeNull();

    await rerender(<ThreadComputerUseStrip {...paused} hasActiveDockDrawer={true} />);
    expect(container.querySelector('[data-cua-status-pill="private_paused"]')).not.toBeNull();
    expect(container.querySelector('[data-cua-human-resume=""]')).toBeNull();

    // Without an active drawer below it, the cap still offers Resume.
    await rerender(<ThreadComputerUseStrip {...paused} hasActiveDockDrawer={false} />);
    expect(container.querySelector('[data-cua-human-resume=""]')).not.toBeNull();
  });

  it("guards Escape against open popovers and CJK IME while honoring Cmd+. / Ctrl+. panic-stop unconditionally", async () => {
    const onStop = vi.fn();
    function Harness() {
      useEscEmergencyStop({ active: true, onEmergencyStop: onStop, capture: true });
      return (
        <div>
          <input data-testid="field" />
          <div data-slot="popover-popup">
            <button type="button" data-testid="inside-pop">Item</button>
          </div>
        </div>
      );
    }
    const { container } = await render(<Harness />);

    // Open popover blocks plain Escape even when focus is on body.
    act(() => keyDown(window, "Escape", { cancelable: true }));
    expect(onStop).not.toHaveBeenCalled();

    // Focus inside popover blocks plain Escape.
    const popBtn = container.querySelector<HTMLButtonElement>('[data-testid="inside-pop"]')!;
    act(() => keyDown(popBtn, "Escape", { cancelable: true }));
    expect(onStop).not.toHaveBeenCalled();

    // Unconditional Cmd+. and Ctrl+. fire even while focused inside an input and with an open popover.
    const input = container.querySelector<HTMLInputElement>('[data-testid="field"]')!;
    act(() => keyDown(input, ".", { code: "Period", metaKey: true, cancelable: true }));
    expect(onStop).toHaveBeenCalledTimes(1);
    act(() => keyDown(popBtn, ".", { code: "Period", ctrlKey: true, cancelable: true }));
    expect(onStop).toHaveBeenCalledTimes(2);

    // Even after removing the popover, bare Escape NEVER triggers emergency stop,
    // while Cmd+Shift+Escape triggers stop (except during IME composition).
    container.querySelector('[data-slot="popover-popup"]')!.remove();
    act(() => {
      keyDown(window, "Escape", { cancelable: true });
      keyDown(window, "Escape", { metaKey: true, shiftKey: true, isComposing: true, cancelable: true });
      keyDown(window, "Escape", { metaKey: true, shiftKey: true, keyCode: 229, cancelable: true });
    });
    expect(onStop).toHaveBeenCalledTimes(2);

    act(() => keyDown(window, "Escape", { code: "Escape", metaKey: true, shiftKey: true, cancelable: true }));
    expect(onStop).toHaveBeenCalledTimes(3);
  });
});
