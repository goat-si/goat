// Runs tab.emulate's CDP plans on the tab's own debugger session (2026-12-09). The plan itself is pure
// (../../screen/ScreenTabEmulate.ts); this module owns the session calls, the JS-dialog rule and the per-guest media
// registry (../EmulatedMedia.ts) that ControlSession.sendColorScheme composes with, so a preview theme change keeps the agent's emulated
// media and a reset restores the preview's own theme.
import { emulationPlan, type CdpStep, type PreviewColorScheme, type TabEmulationState } from "../../screen/ScreenTabEmulate.ts";
import { setAgentMedia } from "../EmulatedMedia.ts";
import type { AutomationCdpSession } from "./AutomationPortsContract.ts";

export { mediaFeaturesFor, setAgentMedia } from "../EmulatedMedia.ts";

/** Longest wait for one Emulation/Network command (a renderer paused on a dialog never answers them). */
export const EMULATION_STEP_TIMEOUT_MS = 2_000;
/** Longest a reset waits for an open JS dialog to close before it gives up. */
export const EMULATION_RESET_DIALOG_WAIT_MS = 60_000;

export type EmulationRun = "ok" | "dialog_open" | "failed";

function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T | "timeout"> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return Promise.race([
    promise,
    new Promise<"timeout">((resolve) => {
      timer = setTimeout(() => resolve("timeout"), ms);
    }),
  ]).finally(() => clearTimeout(timer));
}

/** Sends the steps in order; stops at an open dialog (nothing more is sent) or a failed or unanswered step. */
export async function runEmulationPlan(
  session: Pick<AutomationCdpSession, "send">,
  steps: ReadonlyArray<CdpStep>,
  dialogOpen: () => boolean,
  timeoutMs: number = EMULATION_STEP_TIMEOUT_MS,
): Promise<EmulationRun> {
  for (const step of steps) {
    if (dialogOpen()) return "dialog_open";
    const answered = await withTimeout(
      session.send(step.method, step.params).then(
        () => "ok" as const,
        () => "failed" as const,
      ),
      timeoutMs,
    );
    if (answered !== "ok") return "failed";
  }
  return "ok";
}

/**
 * Clears a tab's emulation. The media registry is cleared first, so the preview's next theme update is plain; while a
 * JS dialog holds the renderer the clear waits for Page.javascriptDialogClosed (bounded), as focus emulation does.
 */
export async function clearTabEmulation(input: {
  readonly session: Pick<AutomationCdpSession, "send" | "onEvent">;
  readonly previous: TabEmulationState;
  readonly preview: PreviewColorScheme;
  readonly webContentsId: number | null;
  readonly dialogOpen: () => boolean;
  readonly dialogWaitMs?: number;
}): Promise<EmulationRun> {
  setAgentMedia(input.webContentsId, null);
  const steps = emulationPlan(input.previous, null, input.preview);
  if (steps.length === 0) return "ok";
  if (input.dialogOpen()) {
    const closed = await new Promise<boolean>((resolve) => {
      const timer = setTimeout(() => {
        off();
        resolve(false);
      }, input.dialogWaitMs ?? EMULATION_RESET_DIALOG_WAIT_MS);
      const off = input.session.onEvent((method) => {
        if (method !== "Page.javascriptDialogClosed") return;
        clearTimeout(timer);
        off();
        resolve(true);
      });
    });
    if (!closed) return "dialog_open";
  }
  return runEmulationPlan(input.session, steps, input.dialogOpen);
}
