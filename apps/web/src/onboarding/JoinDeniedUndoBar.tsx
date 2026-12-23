// After a denial: ten seconds to take it back. The time stands still while the pointer or the focus is on the bar.
import { useEffect, useState } from "react";
import { formatRemaining } from "../auth/recoveryTime.ts";
import { useWebT } from "../i18n/index.ts";
import { disabledStyle, dockCardStyle, secondaryButtonStyle, subtitleStyle } from "./onboardingStyles.ts";

export const UNDO_MS = 10_000;
const UNDONE_MS = 5_000;

export interface DeniedUndo {
  readonly requestId: string;
  readonly name: string;
  /** How long the denial lasts from now; null when the host did not say. */
  readonly blockedForMs: number | null;
  readonly state: "offered" | "clearing" | "undone" | "failed";
}

export interface JoinDeniedUndoBarProps {
  readonly undo: DeniedUndo;
  readonly onUndo: () => void;
  readonly onClose: () => void;
}

export function JoinDeniedUndoBar({ undo, onUndo, onClose }: JoinDeniedUndoBarProps) {
  const webT = useWebT();
  const [held, setHeld] = useState(false);
  const lifetime = undo.state === "offered" ? UNDO_MS : undo.state === "undone" ? UNDONE_MS : null;
  // oxlint-disable-next-line goat/react-effect-budget -- one timer closes the bar; holding it stops the timer and leaving starts it again, unmounting clears it
  useEffect(() => {
    if (lifetime === null || held) return;
    const timer = setTimeout(onClose, lifetime);
    return () => clearTimeout(timer);
  }, [lifetime, held]);
  const message =
    undo.state === "undone"
      ? webT("authGate.recovery.undone")
      : undo.state === "failed"
        ? webT("authGate.recovery.undoFailed")
        : undo.blockedForMs === null
          ? webT("authGate.recovery.undoBarPlain", { machine: undo.name })
          : webT("authGate.recovery.undoBar", { machine: undo.name, time: formatRemaining(webT, undo.blockedForMs, false) });
  return (
    <section
      data-join-undo={undo.requestId}
      data-state={undo.state}
      onPointerEnter={() => setHeld(true)}
      onPointerLeave={() => setHeld(false)}
      onFocus={() => setHeld(true)}
      onBlur={() => setHeld(false)}
      style={{ ...dockCardStyle, display: "flex", flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, padding: "12px 14px" }}
    >
      <p role={undo.state === "failed" ? "alert" : "status"} style={{ ...subtitleStyle, margin: 0, minWidth: 0, overflowWrap: "anywhere" }}>{message}</p>
      {undo.state === "undone" ? null : (
        <button
          type="button"
          data-join-undo-action={undo.state === "failed" ? "close" : "undo"}
          disabled={undo.state === "clearing"}
          onClick={undo.state === "failed" ? onClose : onUndo}
          style={{ ...secondaryButtonStyle, flexShrink: 0, ...disabledStyle(undo.state === "clearing") }}
        >
          {webT(undo.state === "failed" ? "authGate.recovery.repDismiss" : "authGate.recovery.undo")}
        </button>
      )}
    </section>
  );
}
