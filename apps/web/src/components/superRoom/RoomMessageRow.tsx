import { providerInstanceInitials } from "@goat/client-runtime/state/provider-instance-display";
import type { RoomMessage } from "@goat/contracts";
import { useGT } from "gt-react";
import { useContext, useState, type ReactNode } from "react";
import { AccountAvatarContext } from "../../cloud/accountAvatar";
import { UserRoundIcon } from "../solar";
import type { ProviderInstanceEntry } from "../../providerInstances";
import { Tooltip, TooltipTrigger, TooltipPopup } from "../ui/tooltip";
import { ProviderInstanceIcon } from "../chat/ProviderInstanceIcon";

type RoomAuthorIcon = Pick<
  ProviderInstanceEntry,
  "driverKind" | "accentColor" | "acpRegistryAgentId" | "acpRegistryIconUrl"
>;

function OwnAvatar() {
  const url = useContext(AccountAvatarContext);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  return (
    <span
      aria-hidden="true"
      className="mt-0.5 inline-flex size-8 shrink-0 items-center justify-center overflow-hidden rounded-full bg-muted ring-1 ring-inset ring-border"
    >
      {url && url !== failedUrl ? (
        <img
          alt=""
          src={url}
          className="size-full object-cover"
          onError={() => setFailedUrl(url)}
        />
      ) : (
        <UserRoundIcon className="size-5 text-muted-foreground" />
      )}
    </span>
  );
}

export function RoomMessageRow({
  message,
  name,
  provider,
  clock,
  children,
}: {
  message: RoomMessage;
  name: string;
  provider: RoomAuthorIcon | undefined;
  clock: Intl.DateTimeFormat;
  children: ReactNode;
}) {
  const gt = useGT();
  const own = message.author === null;
  const iso = message.postedAt ?? message.activityAt;
  const instant = iso ? Date.parse(iso) : NaN;
  const time = Number.isFinite(instant) ? clock.format(instant) : null;
  const timeLabel = !time
    ? gt("Time unavailable")
    : message.postedAt
      ? time
      : own
        ? gt("Dispatched at {time}", { time })
        : gt("Completed at {time}", { time });
  const timestamp = time ? <time dateTime={iso ?? undefined}>{timeLabel}</time> : timeLabel;
  if (own) {
    return (
      <Tooltip>
        <TooltipTrigger
          render={
            <li
              data-room-seq={message.seq}
              tabIndex={-1}
              className="ms-auto flex w-fit max-w-[90%] min-w-0 items-start gap-2.5"
            />
          }
        >
          <span className="sr-only">
            {name} · {timestamp}
          </span>
          <div className="min-w-0 rounded-xl bg-muted px-4 py-2.5">{children}</div>
          <OwnAvatar />
        </TooltipTrigger>
        <TooltipPopup role="tooltip">{timeLabel}</TooltipPopup>
      </Tooltip>
    );
  }
  const hasLogo =
    provider &&
    (provider.driverKind !== "acpRegistry" ||
      provider.acpRegistryAgentId ||
      provider.acpRegistryIconUrl);
  return (
    <li data-room-seq={message.seq} tabIndex={-1} className="flex items-start gap-2.5">
      <span
        aria-hidden="true"
        className="mt-0.5 inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-muted text-xs font-semibold ring-1 ring-inset ring-border"
      >
        {hasLogo ? (
          <ProviderInstanceIcon
            driverKind={provider.driverKind}
            displayName={name}
            accentColor={provider.accentColor}
            acpRegistryAgentId={provider.acpRegistryAgentId}
            acpRegistryIconUrl={provider.acpRegistryIconUrl}
            iconClassName="size-5"
          />
        ) : (
          providerInstanceInitials(name)
        )}
      </span>
      <div className="min-w-0">
        <div className="mb-1 flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
          <strong className="text-sm">{name}</strong>
          <span className="text-xs tabular-nums text-muted-foreground">{timestamp}</span>
        </div>
        {children}
      </div>
    </li>
  );
}
