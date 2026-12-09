// GOAT 2 seam (Wave 2C): scroll-to-bottom pill overlay for V1ThreadTimeline, ported from GOAT v1
// apps/web/src/components/chat/TimelineOverlays.tsx @916b5ccc1b2.
import type { Ref } from "react";
import { ChevronDownIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { useWebT } from "../../../../i18n/index.ts";

/** Sits `bottom` pixels up inside its positioned host, horizontally aligned to `--chat-lane-inset-start/end`; `docked`
 * lays it out in flow instead (a strip of its own between a timeline and its composer). */
export function ScrollToEndButton({ bottom, docked, buttonRef, onScrollToEnd }: {
  readonly bottom?: number;
  readonly docked?: boolean;
  readonly buttonRef?: Ref<HTMLButtonElement>;
  readonly onScrollToEnd: () => void;
}) {
  const t = useWebT();
  return (
    <div
      data-scroll-to-end-overlay=""
      className={docked ? "flex h-full items-center justify-center" : "chat-scroll-to-bottom pointer-events-none absolute z-30 flex justify-center py-1.5"}
      style={docked ? undefined : { bottom: bottom ?? 12 }}
    >
      <Button
        ref={buttonRef}
        type="button"
        aria-label={t("timeline.scrollToEnd")}
        data-scroll-to-end=""
        onPointerDown={(event) => event.preventDefault()}
        onClick={onScrollToEnd}
        className="pointer-events-auto shadow-sm motion-reduce:transition-none motion-reduce:active:scale-100"
        size="xs"
        variant="glass"
      >
        <ChevronDownIcon className="size-3.5" aria-hidden="true" />
        {t("timeline.scrollToEnd")}
      </Button>
    </div>
  );
}
