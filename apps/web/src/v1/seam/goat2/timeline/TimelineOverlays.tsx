// GOAT 2 seam (Wave 2C): scroll-to-bottom pill overlay for V1ThreadTimeline, ported from GOAT v1
// apps/web/src/components/chat/TimelineOverlays.tsx @916b5ccc1b2.
import type { Ref } from "react";
import { ChevronDownIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";

/** Sits `bottom` pixels up inside its positioned host, horizontally aligned to `--chat-lane-inset-start/end`. */
export function ScrollToEndButton(props: {
  readonly bottom?: number;
  readonly buttonRef?: Ref<HTMLButtonElement>;
  readonly onScrollToEnd: () => void;
}) {
  return (
    <div
      data-scroll-to-end-overlay=""
      className="chat-scroll-to-bottom pointer-events-none absolute z-30 flex justify-center py-1.5"
      style={{ bottom: props.bottom ?? 12 }}
    >
      <Button
        ref={props.buttonRef}
        type="button"
        aria-label="Scroll to end"
        data-scroll-to-end=""
        onPointerDown={(event) => event.preventDefault()}
        onClick={props.onScrollToEnd}
        className="pointer-events-auto shadow-sm motion-reduce:transition-none motion-reduce:active:scale-100"
        size="xs"
        variant="glass"
      >
        <ChevronDownIcon className="size-3.5" aria-hidden="true" />
        Scroll to end
      </Button>
    </div>
  );
}
