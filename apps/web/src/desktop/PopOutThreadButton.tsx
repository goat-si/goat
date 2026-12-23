// P15: the open thread's "Pop out thread" in the thread header (desktop app only), in the header's action slot between
// the breadcrumb and the window controls, so the window controls keep their order.
import { HintTooltip } from "../HintTooltip.tsx";
import { ExternalLinkIcon } from "../components/solar";
import { useWebT } from "../i18n/index.ts";
import { popOutThread, threadPopoutRefOf } from "./threadPopouts.ts";

export function PopOutThreadButton({ card }: { readonly card: { readonly id: string; readonly machine?: { readonly nodeId: string } | null | undefined } }) {
  const t = useWebT();
  const label = t("popout.menu.popOut");
  return (
    <HintTooltip label={label} side="bottom">
      <button type="button" className="goat2-chrome-btn" data-thread-pop-out="" aria-label={label} onClick={() => void popOutThread(threadPopoutRefOf(card))}>
        <ExternalLinkIcon aria-hidden="true" size={16} />
      </button>
    </HintTooltip>
  );
}
