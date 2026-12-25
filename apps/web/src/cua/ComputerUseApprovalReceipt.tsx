// The one history line a thread keeps after an answered Computer Use request. Its own module: the timeline draws it, while
// the request docks (ComputerUseApprovalDock.tsx) load with the needs-you panels (#7115).
import { webT } from "../i18n/index.ts";
import { useCuaCopy, type ComputerUseReceiptDecision, type CuaLocale } from "./cuaCopy.ts";
import { CheckReceiptGlyph, DenyReceiptGlyph } from "./cuaIcons.tsx";

export interface ComputerUseApprovalReceiptProps {
  readonly decision: ComputerUseReceiptDecision;
  readonly botName: string;
  readonly target: string;
  readonly timestampLabel?: string | null;
  readonly locale?: CuaLocale;
  readonly className?: string;
}

/** Single concise thread history line shown after answering a dock approval (never an inline card). */
export function ComputerUseApprovalReceipt({
  decision,
  botName,
  target,
  timestampLabel,
  locale,
  className,
}: ComputerUseApprovalReceiptProps) {
  const copy = useCuaCopy(locale);
  const resolvedBot = botName.trim().length > 0 ? botName.trim() : "GOAT";
  const resolvedTarget = target.trim().length > 0 ? target.trim() : webT("cua.target.desktop", undefined, copy.locale);
  const approved = decision === "allowed_once" || decision === "always_allowed";

  return (
    <div
      data-cua-approval-receipt=""
      data-cua-receipt-decision={decision}
      className={className}
      style={{
        display: "flex",
        alignItems: "center",
        gap: 8,
        minWidth: 0,
        padding: "4px 0",
        fontSize: 12,
        lineHeight: "17px",
        color: "var(--goat2-muted, #5D5D5D)",
      }}
    >
      <span
        style={{
          display: "inline-flex",
          alignItems: "center",
          color: approved ? "var(--goat2-status-ready, #1F9D55)" : "var(--goat2-muted, #5D5D5D)",
        }}
      >
        {approved ? <CheckReceiptGlyph size={12} /> : <DenyReceiptGlyph size={12} />}
      </span>
      <span
        style={{
          color: "var(--goat2-ink, #0D0D0D)",
          fontWeight: 500,
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
        }}
      >
        {copy.approvalDock.receiptLine({ decision, botName: resolvedBot, target: resolvedTarget })}
      </span>
      {timestampLabel ? (
        <span
          style={{
            color: "var(--goat2-faint, #8F8F8F)",
            fontSize: 12,
            fontVariantNumeric: "tabular-nums",
            flexShrink: 0,
          }}
        >
          {timestampLabel}
        </span>
      ) : null}
    </div>
  );
}
