// The corner where a computer or phone asks to join. It hangs below the top bar on the right, so it never lies over the
// composer or an answer's buttons, and it can be put aside: it folds into one line that says how many wait and opens the
// cards again. A new request opens it too. Inside a dialog that asks for the approval (approvalSlot.ts) it stays open.
import { useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useWebT } from "../i18n/index.ts";
import { IN_SLOT, useApprovalSlot } from "./approvalSlot.ts";
import { dockCardStyle } from "./onboardingStyles.ts";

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
  const [aside, setAside] = useState<ReadonlyArray<string>>([]);
  const folded = slot === null && waiting.length > 0 && waiting.every((id) => aside.includes(id));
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
      {folded ? (
        <button
          type="button"
          autoFocus
          data-join-aside=""
          aria-expanded={false}
          onClick={() => setAside([])}
          style={{ ...dockCardStyle, alignItems: "center", alignSelf: "flex-end", cursor: "pointer", flexDirection: "row", fontSize: 13, gap: 8, lineHeight: "18px", padding: "8px 12px", width: "auto" }}
        >
          <span aria-hidden="true" style={{ backgroundColor: "var(--signal-needs)", borderRadius: "50%", flexShrink: 0, height: 6, width: 6 }} />
          {waiting.length === 1 ? webT("onboarding.j4.waitingOne") : webT("onboarding.j4.waitingMany", { count: waiting.length })}
        </button>
      ) : cards(slot === null ? () => setAside(waiting) : undefined)}
    </div>
  );
  return slot !== null ? createPortal(corner, slot) : corner;
}
