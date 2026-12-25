// The corner where a computer or phone asks to join. It hangs below the top bar on the right, so it never lies over the
// composer or an answer's buttons, and it can be put aside: it folds into a small button in the title bar
// (joinAsidePlace.tsx) that says how many wait and opens the cards again. A new request opens it too. Inside a dialog that asks for the approval (approvalSlot.ts) it stays open.
import { useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { LaptopIcon } from "../solarEntry.ts";
import { IN_SLOT, useApprovalSlot } from "./approvalSlot.ts";
import { useJoinAsidePlace } from "./joinAsidePlace.tsx";

export function ApprovalCorner({ dock, waiting, notices, cards }: {
  readonly dock: "account" | "code";
  /** The ids of the requests that wait for an answer. */
  readonly waiting: ReadonlyArray<string>;
  /** Shown whether the cards are put aside or not. */
  readonly notices?: ReactNode;
  readonly cards: (onLater: (() => void) | undefined) => ReactNode;
}) {
  const webT = useWebT();
  const slot = useApprovalSlot();
  const place = useJoinAsidePlace();
  const [aside, setAside] = useState<ReadonlyArray<string>>([]);
  const folded = slot === null && waiting.length > 0 && waiting.every((id) => aside.includes(id));
  // The focus follows the cards into the line once; a page change that moves the line leaves it where it is.
  const followFocus = useRef(false);
  const takeFocus = (button: HTMLButtonElement | null) => {
    if (button === null || !followFocus.current) return;
    followFocus.current = false;
    button.focus();
  };
  const putAside = () => {
    followFocus.current = true;
    setAside(waiting);
  };
  const label = waiting.length === 1 ? webT("onboarding.j4.waitingOne") : webT("onboarding.j4.waitingMany", { count: waiting.length });
  const line = (
    <HintTooltip label={label}>
      <button type="button" ref={takeFocus} className="goat2-chrome-btn" data-join-aside="" aria-label={label} aria-expanded={false} onClick={() => setAside([])}
        style={{ display: "inline-flex", alignItems: "center", flexShrink: 0, gap: 4, width: "auto", minWidth: 28, paddingInline: 6, fontSize: 12, fontWeight: 500, fontVariantNumeric: "tabular-nums" }}>
        <LaptopIcon size={16} />
        <span aria-hidden="true" style={{ backgroundColor: "var(--signal-needs)", borderRadius: "50%", flexShrink: 0, height: 6, width: 6 }} />
        <span aria-hidden="true">{waiting.length}</span>
      </button>
    </HintTooltip>
  );
  const corner = (
    <div
      {...(dock === "account" ? { "data-account-join-dock": "" } : { "data-code-join-dock": "" })}
      style={slot !== null ? IN_SLOT : {
        position: "fixed",
        right: 16,
        top: 52,
        zIndex: dock === "account" ? 905 : 900,
        display: "flex",
        flexDirection: "column",
        gap: 12,
        maxWidth: "min(380px, calc(100vw - 32px))",
        maxHeight: "calc(100dvh - 68px)",
        overflowY: "auto",
      }}
    >
      {notices}
      {folded ? (place === null ? line : createPortal(line, place)) : cards(slot === null ? putAside : undefined)}
    </div>
  );
  return slot !== null ? createPortal(corner, slot) : corner;
}
