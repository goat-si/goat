import { describe, expect, it, vi } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import { threadKey } from "../host/threadIdentity.ts";
import { deriveThreadComputerUseStatus } from "../cua/ThreadComputerUseStrip.tsx";
import { hasActiveComputerUseStrip } from "../surfaces.ts";
import {
  executeReturnToBotAction,
  resolveThreadEmergencyStopState,
  sendComputerUseControl,
} from "./ThreadMode.tsx";

describe("ThreadMode Computer Use remote machine forwarding and viewId cursor alignment", () => {
  it("routes local stop/resume to client helpers and remote stop/resume with machine via command (C-P0-1)", async () => {
    const stopComputerUse = vi.fn().mockResolvedValue({ ok: true, value: {} });
    const resumeComputerUse = vi.fn().mockResolvedValue({ ok: true, value: {} });
    const command = vi.fn().mockResolvedValue({ ok: true, value: {} });
    const client = { stopComputerUse, resumeComputerUse, command };

    await sendComputerUseControl(client, "stop", undefined, "Stopped with Esc");
    expect(stopComputerUse).toHaveBeenCalledWith("Stopped with Esc");
    expect(command).not.toHaveBeenCalled();

    await sendComputerUseControl(client, "resume", null);
    expect(resumeComputerUse).toHaveBeenCalledTimes(1);
    expect(command).not.toHaveBeenCalled();

    stopComputerUse.mockClear();
    resumeComputerUse.mockClear();

    const remoteMachine: MachineRef = { nodeId: "peer-mac-studio", name: "Mac Studio" };
    await sendComputerUseControl(client, "stop", remoteMachine, "Stopped computer use (Esc)");
    expect(stopComputerUse).not.toHaveBeenCalled();
    expect(command).toHaveBeenCalledWith({
      type: "stop_computer_use",
      reason: "Stopped computer use (Esc)",
      machine: remoteMachine,
    });

    command.mockClear();
    await sendComputerUseControl(client, "resume", remoteMachine);
    expect(resumeComputerUse).not.toHaveBeenCalled();
    expect(command).toHaveBeenCalledWith({
      type: "resume_computer_use",
      machine: remoteMachine,
    });
  });

  it("clears remote agent cursor using scoped viewId while resolving handoff with raw cardId (C-P0-2)", async () => {
    const remoteMachine: MachineRef = { nodeId: "peer-studio", name: "Mac Studio" };
    const viewId = threadKey("thread-shared", remoteMachine);
    const resolveHandoff = vi.fn().mockResolvedValue({ ok: true });
    const resumeComputerUse = vi.fn().mockResolvedValue({ ok: true });
    const clearThreadAgentCursor = vi.fn();
    const setError = vi.fn();

    await executeReturnToBotAction({
      cardId: "thread-shared",
      cursorThreadKey: viewId,
      openHandoffRequestId: "handoff-42",
      emergencyStopped: false,
      resolveHandoff,
      resumeComputerUse,
      clearThreadAgentCursor,
      setError,
      translate: (key) => key,
    });

    expect(resolveHandoff).toHaveBeenCalledWith("thread-shared", "handoff-42");
    expect(clearThreadAgentCursor).toHaveBeenCalledWith(viewId);
    expect(clearThreadAgentCursor).not.toHaveBeenCalledWith("thread-shared");

    clearThreadAgentCursor.mockClear();
    await executeReturnToBotAction({
      cardId: "thread-shared",
      cursorThreadKey: viewId,
      openHandoffRequestId: null,
      emergencyStopped: true,
      resolveHandoff,
      resumeComputerUse,
      clearThreadAgentCursor,
      setError,
      translate: (key) => key,
    });

    expect(resumeComputerUse).toHaveBeenCalledTimes(1);
    expect(clearThreadAgentCursor).toHaveBeenCalledWith(viewId);
  });

  it("excludes browser tab cursors when cursorTargetId is supplied to hasActiveComputerUseStrip (C-P2)", () => {
    // Ordinary acting never mounts the strip (BD-219), while status derivation still excludes browser tabs.
    expect(
      hasActiveComputerUseStrip({
        emergencyStopped: false,
        cursorPhase: "acting",
        cursorTargetId: "tab:1",
        cursorNeedsYou: false,
        dockState: "idle",
      }),
    ).toBe(false);
    expect(
      hasActiveComputerUseStrip({
        emergencyStopped: false,
        cursorPhase: "acting",
        cursorTargetId: "desktop:Notes",
        cursorNeedsYou: false,
        dockState: "idle",
      }),
    ).toBe(false);
    expect(
      deriveThreadComputerUseStatus({
        emergencyStopped: false,
        cursorPhase: "acting",
        cursorTargetId: "tab:1",
        cursorNeedsYou: false,
        dockState: "idle",
      }).status,
    ).toBeNull();
    expect(
      deriveThreadComputerUseStatus({
        emergencyStopped: false,
        cursorPhase: "acting",
        cursorTargetId: "desktop:Notes",
        cursorNeedsYou: false,
        dockState: "idle",
      }).status,
    ).toBe("agent_controlling");

    // Intervention states mount the strip for desktop cursors, while still excluding browser tab cursors.
    const runtimeTabId = JSON.stringify([
      "goat2-local",
      "thread-1",
      null,
      "12345678-1234-1234-1234-123456789abc",
    ]);
    for (const intervention of [
      { cursorPhase: "yielded" as const, cursorNeedsYou: false },
      { cursorPhase: "screen_locked" as const, cursorNeedsYou: false },
      { cursorPhase: "acting" as const, cursorNeedsYou: true },
    ]) {
      expect(
        hasActiveComputerUseStrip({
          emergencyStopped: false,
          ...intervention,
          cursorTargetId: "tab:1",
          dockState: "idle",
        }),
      ).toBe(false);
      expect(
        hasActiveComputerUseStrip({
          emergencyStopped: false,
          ...intervention,
          cursorTargetId: runtimeTabId,
          dockState: "idle",
        }),
      ).toBe(false);
      expect(
        hasActiveComputerUseStrip({
          emergencyStopped: false,
          ...intervention,
          cursorTargetId: "desktop:Notes",
          dockState: "idle",
        }),
      ).toBe(true);
    }
  });

  it("gates local emergencyStopped off remote threads and scopes optimistic remote stops by thread/machine (R4B-P1-2)", () => {
    const localStopped = {
      emergencyStopped: true,
      reason: "Local Esc stop",
      stoppedAt: 1765033200000,
    };

    // Local thread inherits local gateway emergency stop.
    expect(
      resolveThreadEmergencyStopState({
        isRemoteThread: false,
        scopeKey: "t-local",
        localState: localStopped,
        remoteStop: null,
      }),
    ).toEqual(localStopped);

    // Remote thread MUST NOT bleed local gateway emergency stop.
    expect(
      resolveThreadEmergencyStopState({
        isRemoteThread: true,
        scopeKey: "remote-a:peer-1",
        localState: localStopped,
        remoteStop: null,
      }),
    ).toEqual({ emergencyStopped: false, reason: null, stoppedAt: null });

    // Optimistic remote stop surfaces ONLY for the matching remote thread/machine scope.
    const remoteStop = {
      scopeKey: "remote-a:peer-1",
      reason: "Stopped computer use (Esc)",
      stoppedAt: 1765033500000,
    };
    expect(
      resolveThreadEmergencyStopState({
        isRemoteThread: true,
        scopeKey: "remote-a:peer-1",
        localState: { emergencyStopped: false, reason: null, stoppedAt: null },
        remoteStop,
      }),
    ).toEqual({
      emergencyStopped: true,
      reason: "Stopped computer use (Esc)",
      stoppedAt: 1765033500000,
    });

    // Switching to a different remote thread automatically clears the previous remote stop.
    expect(
      resolveThreadEmergencyStopState({
        isRemoteThread: true,
        scopeKey: "remote-b:peer-1",
        localState: { emergencyStopped: false, reason: null, stoppedAt: null },
        remoteStop,
      }),
    ).toEqual({ emergencyStopped: false, reason: null, stoppedAt: null });
  });
});
