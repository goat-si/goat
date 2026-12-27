// The zoom level of a right-panel tab in its own toolbar: the browser's page or an artifact. Nothing at 100%; at any other
// level minus, the level (a click goes back to 100%) and plus, in the toolbar's own ghost buttons. A narrow Browser tab
// keeps its address bar: there only the level shows, and minus and plus stay in the tab's menu.
import type { ZoomDirection } from "../artifacts/artifactZoom.ts";
import { useWebT } from "../i18n/index.ts";
import { MinusIcon as Minus, PlusIcon } from "../components/solar";
import { Button } from "../components/ui/button";

/** On a wrapper: a Button sets its own display. */
const STEP = "contents @max-md/browser-tab:hidden";

export function PanelZoomControl({ level, onZoom }: { readonly level: number; readonly onZoom: (direction: ZoomDirection) => void }) {
  const t = useWebT();
  const percent = `${Math.round(level * 100)}%`;
  if (percent === "100%") return null;
  return (
    <div role="group" aria-label={t("browser.preview.zoom")} data-panel-zoom="" className="flex shrink-0 items-center">
      <span className={STEP}>
        <Button variant="ghost" size="icon-xs" type="button" data-panel-zoom-step="out" aria-label={t("browser.preview.zoomOut")} onClick={() => onZoom("out")}>
          <Minus />
        </Button>
      </span>
      <Button
        variant="ghost"
        size="xs"
        type="button"
        className="min-w-11 px-1 tabular-nums"
        data-panel-zoom-level=""
        aria-label={`${percent}, ${t("browser.preview.resetZoom")}`}
        onClick={() => onZoom("reset")}
      >
        {percent}
      </Button>
      <span className={STEP}>
        <Button variant="ghost" size="icon-xs" type="button" data-panel-zoom-step="in" aria-label={t("browser.preview.zoomIn")} onClick={() => onZoom("in")}>
          <PlusIcon />
        </Button>
      </span>
    </div>
  );
}
