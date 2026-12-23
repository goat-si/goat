// The Pane Switcher Strip (Part 7 MUX-4): 36px over a Space in a window under 880px whose panes no longer fit. It shows
// i/N and one tab per pane; choosing a tab focuses that pane (the strip shows the focused pane), never editing the split.
import { stepSwitcherPane, type NarrowDesktopView } from "@goat2/client";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";

export function PaneSwitcherStrip({ view, titleOf, onShow }: {
  readonly view: NarrowDesktopView;
  readonly titleOf: (paneId: string) => string;
  readonly onShow: (paneId: string) => void;
}) {
  const t = useWebT();
  return (
    <nav className="goat-mux-strip" data-mux-pane-strip="" aria-label={t("mux.strip.label")}>
      <HintTooltip label={t("mux.strip.previous")} side="bottom">
        <button type="button" className="goat2-pane-btn" aria-label={t("mux.strip.previous")} data-mux-strip-prev=""
          onClick={() => onShow(stepSwitcherPane(view.paneIds, view.visiblePaneId, -1))}>
          <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M10 3.5 5.5 8l4.5 4.5" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" /></svg>
        </button>
      </HintTooltip>
      <span className="goat-mux-strip-count" data-mux-strip-count="">{t("mux.strip.count", { index: view.index, total: view.count })}</span>
      <div className="goat-mux-strip-tabs" role="tablist" aria-label={t("mux.strip.label")}>
        {view.paneIds.map((paneId) => {
          const selected = paneId === view.visiblePaneId;
          return (
            <button key={paneId} type="button" role="tab" aria-selected={selected} tabIndex={selected ? 0 : -1}
              className="goat-mux-strip-tab" data-mux-strip-tab={paneId} onClick={() => onShow(paneId)}>
              {titleOf(paneId)}
            </button>
          );
        })}
      </div>
      <HintTooltip label={t("mux.strip.next")} side="bottom">
        <button type="button" className="goat2-pane-btn" aria-label={t("mux.strip.next")} data-mux-strip-next=""
          onClick={() => onShow(stepSwitcherPane(view.paneIds, view.visiblePaneId, 1))}>
          <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3.5 10.5 8 6 12.5" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" /></svg>
        </button>
      </HintTooltip>
    </nav>
  );
}
