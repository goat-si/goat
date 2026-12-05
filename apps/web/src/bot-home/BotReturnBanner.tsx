// The return banner (PRD v3 A4): after a Connect Hub line, a Suggested card, Edit or Memory took the person from a bot
// chat into Settings or Routines, one neutral pill at the bottom leads straight back to that chat. It shows only while
// the trip lasts (uiState clears returnTo on any other destination) and can be dismissed.
import type { BotRowData } from "../host/store.ts";
import { fillCopy } from "./copy.ts";
import { Face } from "./Face.tsx";
import { useBotSidebarCopy } from "./sidebarCopy.ts";
import "./botHome.css";

export function BotReturnBanner({ bot, onReturn, onDismiss }: { readonly bot: BotRowData; readonly onReturn: () => void; readonly onDismiss: () => void }) {
  const copy = useBotSidebarCopy();
  return (
    <div role="navigation" aria-label={fillCopy(copy.returnToLabel, { name: bot.name })} className="bh-return bh-font" data-return-banner={bot.botId}>
      <button type="button" className="bh-button" data-return-banner-back="" onClick={onReturn} style={{ borderRadius: 999, gap: 8, padding: "4px 12px 4px 6px" }}>
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"><path d="M19 12H5m6-6-6 6 6 6" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" /></svg>
        <span style={{ height: 20, width: 20 }}><Face bot={bot} size={20} /></span>
        {fillCopy(copy.returnTo, { name: bot.name })}
      </button>
      <button type="button" className="bh-button" data-variant="quiet" data-return-banner-dismiss="" aria-label={copy.returnDismiss} onClick={onDismiss} style={{ borderRadius: 999, minWidth: 28, padding: 4 }}>
        <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" /></svg>
      </button>
    </div>
  );
}
