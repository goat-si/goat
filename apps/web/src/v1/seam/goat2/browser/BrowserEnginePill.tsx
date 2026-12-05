// GOAT 2: the small pill that says which browser engine draws a page and on which machine ("in GOAT browser · mac-studio",
// PRD part3/engines.md:92 "the pill always shows the engine" and :181 "engine + device"). GOAT 1 has one engine and no
// such pill; its look is GOAT 1's outline Badge in the address row's leading slot (PreviewView.tsx:959-967 @ 916b5ccc1b2,
// where v1 names a non-default browser profile), with the full text in a tooltip. GOAT 2 has no browser profiles
// (browserDefaults.ts plan D2), so that slot is free.
//
// "responsive" (the address row): the address field keeps its room. The full text shows only when the Browser tab is at
// least 34rem wide (container "browser-tab", V1BrowserTab.tsx); narrower, the pill shows the machine name alone (the
// engine name when the machine is not known), capped like v1's badge (max-w-28). Tooltip and accessible name always
// carry the full text. "full" (a card's own line): the full text, truncated to the line.
import type { BrowserEngine } from "@goat2/contracts-rs";

import { useWebT } from "../../../../i18n/index.ts";
import { Badge } from "../../../components/ui/badge";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";

const ENGINE_NAMES: Readonly<Record<string, string>> = { aside: "Aside", ego: "Ego" };

export interface BrowserEnginePillProps {
  /** The engine drawing the page (contracts BrowserEngine); GOAT 2's own browser is "builtin". */
  readonly engine: BrowserEngine;
  /** The machine it runs on; null while unknown (the pill then names the engine only). */
  readonly device: string | null;
  readonly layout?: "full" | "responsive" | undefined;
}

export function BrowserEnginePill({ engine, device, layout = "full" }: BrowserEnginePillProps) {
  const t = useWebT();
  const engineText =
    engine === "builtin"
      ? t("browser.enginePill.builtin")
      : t("browser.enginePill.named", { engine: ENGINE_NAMES[engine] ?? engine });
  const text = device ? t("browser.enginePill.onDevice", { engine: engineText, device }) : engineText;
  const responsive = layout === "responsive";
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Badge
            variant="outline"
            className={responsive ? "min-w-0 max-w-28 shrink-0 @min-[34rem]/browser-tab:max-w-56" : "min-w-0 max-w-full shrink"}
            data-browser-engine-pill={engine}
            aria-label={text}
          />
        }
      >
        {responsive ? (
          <>
            <span aria-hidden="true" data-browser-engine-pill-short="" className="truncate @min-[34rem]/browser-tab:hidden">
              {device ?? engineText}
            </span>
            <span aria-hidden="true" data-browser-engine-pill-full="" className="hidden truncate @min-[34rem]/browser-tab:inline">
              {text}
            </span>
          </>
        ) : (
          <span aria-hidden="true" className="truncate">{text}</span>
        )}
      </TooltipTrigger>
      <TooltipPopup side="top">{text}</TooltipPopup>
    </Tooltip>
  );
}
