// Nudge the width for two frames so the terminal measures and sends its actual grid to reclaim the shared PTY size.
import "../i18n/groups/terminals.ts";
import type { RefObject } from "react";
import { focusMuxTerminal, useTerminalRuntime } from "../surfaces.ts";
import { useWebT } from "../i18n/index.ts";
import { gridControl, showFitPill } from "./fitPill.ts";
import { useTerminalProtocol } from "./terminalProtocol.ts";
import { FitGlyph } from "./terminalsIcons.tsx";

export function reclaimTerminalSize(body: HTMLElement | null, done: () => void): void {
  if (!body || body.dataset.fitNudge === "true") return;
  body.dataset.fitNudge = "true";
  requestAnimationFrame(() => requestAnimationFrame(() => {
    delete body.dataset.fitNudge;
    done();
  }));
}

export function FitPill({ threadId, terminalId, bodyRef }: { readonly threadId: string; readonly terminalId: string; readonly bodyRef: RefObject<HTMLElement | null> }) {
  const t = useWebT();
  const runtime = useTerminalRuntime(threadId, terminalId);
  const protocol = useTerminalProtocol(threadId, terminalId);
  if (!showFitPill(gridControl({ leads: protocol.leads }), runtime.status === "running")) return null;
  return (
    <button
      type="button"
      className="goat-terminals-fit-pill"
      data-terminals-fit-pill=""
      onClick={() => reclaimTerminalSize(bodyRef.current, () => focusMuxTerminal(threadId, terminalId))}
    >
      <FitGlyph />
      <span>{t("terminals.fit.label")}</span>
    </button>
  );
}
