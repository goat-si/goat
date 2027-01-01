import { type ReactElement, type ReactNode, useState } from "react";
import { useAssetUrlState } from "../assets/assetUrls.ts";
import { buildNativeAppIconRef } from "../assets/NativeAppLogo.tsx";
import { BrowserUseIcon, ComputerUseIcon, PhoneUseIcon } from "../components/icons/SurfaceUseIcons.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";

function CardHeaderIcon({ card }: { readonly card: PreviewCard }) {
  const ref = card.kind === "desktop" ? buildNativeAppIconRef({ bundleId: card.bundleId, name: card.target }) : null;
  const resource =
    ref === null
      ? null
      : ref._tag === "app-path"
        ? ({ _tag: "native-app-icon", app: { _tag: "app-path", path: ref.path } } as const)
        : ref._tag === "bundle-id"
          ? ({ _tag: "native-app-icon", app: { _tag: "app-id", appId: ref.bundleId } } as const)
          : ref._tag === "app-id"
            ? ({ _tag: "native-app-icon", app: { _tag: "app-id", appId: ref.appId } } as const)
            : ({ _tag: "native-app-icon", app: { _tag: "display-name", displayName: ref.displayName } } as const);
  const minted = useAssetUrlState(GOAT2_ENVIRONMENT_ID, resource);
  const iconUrl = minted._tag === "Success" ? minted.url : null;
  if (card.kind === "browser") return <BrowserUseIcon className="size-4" />;
  if (card.kind === "device") return <PhoneUseIcon className="size-4" />;
  if (iconUrl) {
    return (
      <span
        data-native-app-icon="true"
        data-icon-src={iconUrl}
        className="size-4 shrink-0 rounded-[3px] bg-contain bg-center bg-no-repeat"
        style={{ backgroundImage: `url("${encodeURI(iconUrl)}")` }}
      />
    );
  }
  return <ComputerUseIcon className="size-4" />;
}

export function CardTooltip({
  label,
  children,
}: {
  readonly label: string;
  readonly children: ReactElement;
}) {
  const [open, setOpen] = useState(false);
  return (
    <Tooltip
      open={open}
      onOpenChange={(next, details) => {
        if (details.reason === "escape-key") {
          details.cancel();
          details.allowPropagation();
          setOpen(false);
          return;
        }
        setOpen(next);
      }}
    >
      <TooltipTrigger render={children} />
      <TooltipPopup side="top">{label}</TooltipPopup>
    </Tooltip>
  );
}

/** The card's header row. `page` is a second, quieter line that names the page when several cards share the site. */
export function PreviewCardHeader({ card, target, page, children }: { readonly card: PreviewCard; readonly target: string; readonly page: string | undefined; readonly children: ReactNode }) {
  return (
    <div className={`relative flex ${page ? "h-11" : "h-[30px]"} items-center gap-1.5 bg-code px-2.5`}>
      <span
        aria-hidden="true"
        data-card-app-icon={card.kind}
        className="flex size-4 shrink-0 items-center justify-center text-muted-foreground"
      >
        <CardHeaderIcon card={card} />
      </span>
      <CardTooltip label={[target, page, card.thread].filter(Boolean).join(" · ")}>
        <span className="flex min-w-0 flex-1 flex-col gap-0.5 text-xs">
          <span data-card-target="" className="truncate font-medium leading-tight">{target}</span>
          {page ? <span data-card-page="" className="truncate text-muted-foreground leading-tight">{page}</span> : null}
        </span>
      </CardTooltip>
      {children}
    </div>
  );
}
