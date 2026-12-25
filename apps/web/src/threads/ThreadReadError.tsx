// The strip above a conversation whose log could not be read: what failed, and Retry. The thread view and the bot chat
// show the same one, in the chat's lane, above the lines they kept.
import type { ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";

export function ThreadReadError({ children, onRetry }: { readonly children: ReactNode; readonly onRetry: () => void }) {
  const webT = useWebT();
  return (
    <div data-thread-subscription-error="" style={{ boxSizing: "border-box", flexShrink: 0, width: "100%", paddingTop: 16, paddingInlineStart: "calc(var(--chat-lane-inset-start, 0px) + clamp(16px, 4.5cqi, 48px))", paddingInlineEnd: "calc(var(--chat-lane-inset-end, 0px) + clamp(16px, 4.5cqi, 48px))" }}>
      <div role="alert" style={{ boxSizing: "border-box", display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, maxWidth: "var(--chat-lane-max-width)", margin: "0 auto", padding: "10px 14px", borderRadius: "var(--radius-card)", border: "1px solid var(--goat2-danger-border)", backgroundColor: "var(--goat2-surface-subtle)", color: "var(--goat2-ink)", fontSize: 13, lineHeight: "18px" }}>
        <span style={{ minWidth: 0, overflowWrap: "anywhere" }}>{children}</span>
        <button type="button" className="goat2-btn goat2-btn--sm" style={{ flexShrink: 0 }} onClick={onRetry}>
          {webT("status.action.retry")}
        </button>
      </div>
    </div>
  );
}
