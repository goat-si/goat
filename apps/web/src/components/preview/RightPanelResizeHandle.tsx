import type { ResizableWidthHandlers } from "~/hooks/useResizableWidth";
import { cn } from "~/lib/utils";
import { useWebT } from "../../i18n/index.ts";

interface Props {
  handlers: ResizableWidthHandlers;
  className?: string;
}

export function RightPanelResizeHandle({ handlers, className }: Props) {
  const t = useWebT();
  return (
    <div
      role="separator"
      aria-label={t("rightPanel.resize")}
      aria-orientation="vertical"
      data-resize-handle="vertical"
      className={cn(
        "group absolute inset-y-0 -left-1 z-40 w-2.5 cursor-col-resize touch-none select-none [-webkit-app-region:no-drag] any-pointer-coarse:w-4",
        className,
      )}
      {...handlers}
    >
      <span
        aria-hidden
        data-resize-rail=""
        className="pointer-events-none absolute inset-y-0 left-1 w-[1.5px] -translate-x-1/2"
      />
    </div>
  );
}
