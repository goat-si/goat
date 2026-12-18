import { MaximizeIcon as Maximize2Icon, TriangleAlertIcon, WrenchIcon, XIcon } from "~/components/solar";
import { Button } from "~/components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { useWebT } from "../../i18n/index.ts";

export function LiveVisualExpandButton(props: { readonly onExpand: () => void }) {
  const t = useWebT();
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            aria-label={t("chat.visualFullScreen")}
            size="icon-xs"
            variant="ghost"
            className="text-muted-foreground hover:text-foreground"
            onClick={props.onExpand}
          />
        }
      >
        <Maximize2Icon className="size-3.5" />
      </TooltipTrigger>
      <TooltipPopup side="left">{t("chat.visualFullScreen")}</TooltipPopup>
    </Tooltip>
  );
}

export function LiveVisualSkeleton(props: { readonly displayTitle: string }) {
  const t = useWebT();
  return (
    <div
      data-visual-skeleton="true"
      className="absolute inset-0 flex items-center justify-center rounded-[10px] border-[length:var(--hairline-width,1px)] border-(--border-subtle,var(--border)) bg-(--surface-code-well,var(--muted)) text-xs text-muted-foreground"
    >
      {t("chat.visualRenderingTitle", { title: props.displayTitle })}
    </div>
  );
}

export interface LiveVisualDehydratedCardProps {
  readonly displayTitle: string;
  readonly height: number;
  readonly onRestore: () => void;
}

export function LiveVisualDehydratedCard(props: LiveVisualDehydratedCardProps) {
  const t = useWebT();
  return (
    <button
      type="button"
      data-visual-dehydrated="true"
      onClick={props.onRestore}
      className="flex w-full flex-col items-center justify-center gap-1 rounded-[10px] border-[length:var(--hairline-width,1px)] border-(--border-subtle,var(--border)) bg-(--surface-code-well,var(--muted)) px-4 text-center text-xs text-muted-foreground hover:bg-(--surface-row-hover,var(--muted))"
      style={{ height: props.height }}
    >
      <span className="font-medium text-foreground">{props.displayTitle}</span>
      <span>{t("chat.visualRestore")}</span>
    </button>
  );
}

export interface LiveVisualErrorBannerProps {
  readonly message: string;
  readonly onFixVisual: () => void;
  readonly onDismiss: () => void;
}

export function LiveVisualErrorBanner(props: LiveVisualErrorBannerProps) {
  const t = useWebT();
  return (
    <div
      role="status"
      data-visual-error-banner="true"
      className="mt-1.5 flex items-center justify-between gap-2 rounded-[10px] border-[length:var(--hairline-width,1px)] border-(--border-subtle,var(--border)) bg-(--surface-code-well,var(--card)) px-2.5 py-1.5 text-xs text-foreground"
    >
      <div className="flex min-w-0 items-center gap-1.5">
        <TriangleAlertIcon className="size-3.5 shrink-0 text-destructive" />
        <span className="truncate text-muted-foreground">
          {t("chat.visualError", { error: props.message })}
        </span>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        <Button type="button" size="xs" variant="outline" onClick={props.onFixVisual}>
          <WrenchIcon className="size-3" />
          <span>{t("chat.visualFix")}</span>
        </Button>
        <Button
          type="button"
          size="icon-xs"
          variant="ghost"
          aria-label={t("chat.visualDismiss")}
          onClick={props.onDismiss}
        >
          <XIcon className="size-3" />
        </Button>
      </div>
    </div>
  );
}
