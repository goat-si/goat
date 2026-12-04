// The Overview's scroll body under the Home/Library tabs: Tasks, Routines and Computers stack here and scroll inside
// the fixed-width panel, so a long task list never clips the cards below it.
import type { ReactNode } from "react";

export function BotOverviewBody({ children }: { readonly children: ReactNode }) {
  return (
    <div
      data-bot-overview-body=""
      style={{
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        gap: 20,
        marginInline: -4,
        minHeight: 0,
        overflowY: "auto",
        paddingBottom: 4,
        paddingInline: 4,
      }}
    >
      {children}
    </div>
  );
}
