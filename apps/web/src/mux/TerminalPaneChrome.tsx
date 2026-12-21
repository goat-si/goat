// A Space terminal pane's lifecycle chrome (MUX-3 §3.3, §4.1-§4.2): the six UX states over v1's terminal view.
// spawning: a spinner after 200ms with Cancel. reconnecting: a frozen buffer (scroll and copy work, keys are dropped,
// the cursor is hollow) under a 24px bar with [Retry now]. exited_ok: never closed by itself, [Restart ↵] and
// [Close]. exited_error: the exit badge and [Attach last 50 lines to chat]. host_offline: input paused. A
// "↓ New output" pill appears when output lands while the person has scrolled up. Nothing here moves DOM focus on
// a PTY event: only the person's own clicks and keys do.
import { useEffect, useState, type ReactNode } from "react";
import {
  acceptsTerminalInput,
  TERMINAL_SPAWN_SPINNER_DELAY_MS,
  terminalUxState,
  type SpawnCwdStep,
  type TerminalHostReach,
  type TerminalUxState,
} from "@goat2/client";
import { clearTerminalNeedsYou, setTerminalMuted, terminalSurface, useTerminalRuntime, useTerminalSurfacesVersion } from "../surfaces.ts";
import { useWebT } from "../i18n/index.ts";
import { observeVisibleAnimation } from "../lib/visibleAnimation.ts";
import { BellGlyph, CloseGlyph } from "./muxIcons.tsx";

export interface TerminalFallbackNotice {
  readonly step: Exclude<SpawnCwdStep, "requested">;
  readonly missing: string;
}

export interface TerminalPaneActions {
  readonly onCancel: () => void;
  readonly onRetry: () => void;
  readonly onRestart: () => void;
  readonly onClose: () => void;
  readonly onAttachLastLines: (() => void) | null;
  readonly onDismissNotice: () => void;
}

/** The pane's UX state from its runtime facts and its machine's reach. */
export function paneUxState(runtime: ReturnType<typeof useTerminalRuntime>, reach: TerminalHostReach): TerminalUxState {
  return terminalUxState({ spawnPending: false, hostReach: reach, status: runtime.status, everLive: runtime.everLive, exitCode: runtime.exitCode, signal: runtime.signal });
}

/** The spinner shows only once spawning has lasted 200ms, so a fast open never flashes it. */
function useSpinner(spawning: boolean): boolean {
  const [late, setLate] = useState(false);
  // ratchet-allow react-effect-hooks -- times the 200ms spinner delay for a spawning terminal (a timer, external to React)
  useEffect(() => {
    if (!spawning) return;
    const timer = setTimeout(() => setLate(true), TERMINAL_SPAWN_SPINNER_DELAY_MS);
    return () => { clearTimeout(timer); setLate(false); };
  }, [spawning]);
  return spawning && late;
}

/** A terminal pane header's Needs-you dot and its per-terminal alert mute. */
export function TerminalHeaderExtras({ threadId, terminalId }: { readonly threadId: string; readonly terminalId: string }) {
  const t = useWebT();
  const runtime = useTerminalRuntime(threadId, terminalId);
  return (
    <>
      {runtime.needsYou !== null ? <span className="goat-mux-needs-you" role="img" aria-label={t("mux.needsYou.badge")} data-terminal-needs-you="" /> : null}
      <button
        type="button"
        className="goat-mux-icon-button"
        aria-pressed={runtime.muted}
        aria-label={t(runtime.muted ? "mux.terminal.unmute" : "mux.terminal.mute")}
        data-terminal-mute=""
        onClick={() => setTerminalMuted(threadId, terminalId, !runtime.muted)}
      >
        <BellGlyph muted={runtime.muted} />
      </button>
    </>
  );
}

export function TerminalPaneChrome({ threadId, terminalId, reach, machineName, closeShortcut, notice, actions, children }: {
  readonly threadId: string;
  readonly terminalId: string;
  readonly reach: TerminalHostReach;
  readonly machineName: string;
  readonly closeShortcut: string;
  readonly notice: TerminalFallbackNotice | null;
  readonly actions: TerminalPaneActions;
  readonly children: ReactNode;
}) {
  const t = useWebT();
  const runtime = useTerminalRuntime(threadId, terminalId);
  const surfaces = useTerminalSurfacesVersion();
  const ux = paneUxState(runtime, reach);
  const spinner = useSpinner(ux === "spawning");
  const [newOutput, setNewOutput] = useState(false);
  const blocked = !acceptsTerminalInput(ux) && (ux === "reconnecting" || ux === "host_offline");

  // ratchet-allow react-effect-hooks -- tells the drawn terminal surface (imperative canvas) to drop keys and draw a hollow cursor
  useEffect(() => {
    const surface = terminalSurface(threadId, terminalId);
    surface?.setInputBlocked(blocked);
    return () => surface?.setInputBlocked(false);
  }, [threadId, terminalId, blocked, surfaces]);

  // ratchet-allow react-effect-hooks -- follows the surface's output writes for the smart scroll lock pill
  useEffect(() => {
    const surface = terminalSurface(threadId, terminalId);
    if (!surface) return;
    return surface.onOutput(() => { if (!surface.isAtBottom()) setNewOutput(true); });
  }, [threadId, terminalId, surfaces]);

  const recheckBottom = () => {
    if (newOutput && terminalSurface(threadId, terminalId)?.isAtBottom()) setNewOutput(false);
  };

  let bar: ReactNode = null;
  if (ux === "spawning" && spinner) {
    bar = (
      <div className="goat-mux-term-bar" data-terminal-bar="spawning" role="status">
        <span ref={observeVisibleAnimation} className="goat-mux-spinner" aria-hidden="true" />
        <span>{t("mux.terminal.spawning")}</span>
        <button type="button" className="goat-mux-ghost" onClick={actions.onCancel}>{t("mux.terminal.cancel")}</button>
      </div>
    );
  } else if (ux === "reconnecting") {
    bar = (
      <div className="goat-mux-term-bar" data-terminal-bar="reconnecting" role="status">
        <span ref={observeVisibleAnimation} className="goat-mux-spinner" aria-hidden="true" />
        <span>{t("mux.terminal.reconnecting")}</span>
        <button type="button" className="goat-mux-ghost" data-terminal-retry="" onClick={actions.onRetry}>{t("mux.terminal.retry")}</button>
      </div>
    );
  } else if (ux === "host_offline") {
    bar = (
      <div className="goat-mux-term-bar" data-terminal-bar="host_offline" role="status">
        <span>{t("mux.terminal.hostOfflineBar", { machine: machineName })}</span>
      </div>
    );
  } else if (ux === "exited_ok" || ux === "exited_error") {
    const message = ux === "exited_ok"
      ? t("mux.terminal.exitedOk")
      : runtime.signal !== null
        ? t("mux.terminal.exitedSignal", { signal: runtime.signal })
        : runtime.exitCode !== null ? t("mux.terminal.exitedCode", { code: runtime.exitCode }) : t("mux.terminal.exitedError");
    bar = (
      <div className="goat-mux-term-bar" data-terminal-bar={ux} role="status">
        {ux === "exited_error" ? <span className="goat-mux-exit-badge" data-terminal-exit-badge="">{runtime.signal ?? runtime.exitCode ?? "!"}</span> : null}
        <span>{message}</span>
        {ux === "exited_error" && actions.onAttachLastLines ? <button type="button" className="goat-mux-ghost" data-terminal-attach-last="" onClick={actions.onAttachLastLines}>{t("mux.terminal.attachLast")}</button> : null}
        <button type="button" className="goat-mux-ghost" data-terminal-restart="" onClick={actions.onRestart}>{t("mux.terminal.restart")}</button>
        <button type="button" className="goat-mux-ghost" data-terminal-close="" onClick={actions.onClose}>{t("mux.terminal.close", { shortcut: closeShortcut })}</button>
      </div>
    );
  }

  return (
    <div
      className="goat-mux-term"
      data-terminal-ux={ux}
      data-terminal-input-blocked={blocked ? "true" : "false"}
      onFocusCapture={() => { if (runtime.needsYou !== null) clearTerminalNeedsYou(threadId, terminalId); }}
      onWheel={recheckBottom}
      onKeyUp={recheckBottom}
      onPointerUp={recheckBottom}
      onKeyDownCapture={(event) => {
        // [Restart ↵]: Enter in an exited pane restarts it (the PTY takes no input then anyway).
        if (ux === "exited_ok" && event.key === "Enter" && !event.metaKey && !event.ctrlKey && !event.altKey && !event.nativeEvent.isComposing) {
          event.preventDefault();
          event.stopPropagation();
          actions.onRestart();
        }
      }}
    >
      {notice ? (
        <div className="goat-mux-term-bar" data-terminal-bar="fallback" role="status">
          <span>{t(notice.step === "project" ? "mux.terminal.fallbackProject" : "mux.terminal.fallbackHome", { missing: notice.missing })}</span>
          <button type="button" className="goat-mux-icon-button" aria-label={t("mux.spaces.dismiss")} onClick={actions.onDismissNotice}><CloseGlyph /></button>
        </div>
      ) : null}
      {bar}
      <div className="goat-mux-term-body">{children}</div>
      {newOutput ? (
        <button type="button" className="goat-mux-new-output" data-terminal-new-output="" onClick={() => {
          terminalSurface(threadId, terminalId)?.scrollToBottom();
          setNewOutput(false);
        }}>{t("mux.terminal.newOutput")}</button>
      ) : null}
    </div>
  );
}
