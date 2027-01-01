import { ComputerUseIcon } from "../components/icons/SurfaceUseIcons.tsx";
import { XIcon } from "../components/solar/index.tsx";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { finalScreenshots, useFinalScreenshot } from "./finalScreenshotStore.ts";

/** How the app looked when the agent finished, in the place of its live card. Goes with the next run. */
export function FinalScreenshotCard({ client, threadId }: { readonly client: HostClient | null; readonly threadId: string }) {
  const t = useWebT();
  const picture = useFinalScreenshot(client, threadId);
  if (picture === null) return null;
  return (
    <article
      data-final-screenshot=""
      data-stack-interactive=""
      aria-label={t("previewSessions.finalScreenshot")}
      className="pointer-events-auto shrink-0 overflow-hidden rounded-xl border border-border bg-popover p-0 text-popover-foreground shadow-md"
      style={{ width: 240 }}
    >
      <div className="flex h-[30px] items-center gap-1.5 bg-code px-2.5">
        <span aria-hidden="true" className="flex size-4 shrink-0 items-center justify-center text-muted-foreground">
          <ComputerUseIcon className="size-4" />
        </span>
        <span className="min-w-0 flex-1 truncate font-medium text-xs leading-tight">{t("previewSessions.finalScreenshot")}</span>
        <button
          type="button"
          className="flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-2"
          aria-label={t("previewSessions.close")}
          onClick={() => finalScreenshots.dismiss(threadId)}
        >
          <XIcon className="size-3.5" />
        </button>
      </div>
      <div className="aspect-[16/10] w-full overflow-hidden bg-muted/50">
        <img src={picture.url} alt={t("previewSessions.finalScreenshotAlt")} draggable={false} className="size-full object-contain" />
      </div>
    </article>
  );
}
