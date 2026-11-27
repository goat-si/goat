import { providerInstanceInitials } from "@goat/client-runtime/state/provider-instance-display";
import type { RoomMessage } from "@goat/contracts";
import { useGT } from "gt-react";
import type { ReactNode } from "react";
import { UserRoundIcon } from "../solar";
import { cn } from "../../lib/utils";
import type { ProviderInstanceEntry } from "../../providerInstances";
import { ProviderInstanceIcon } from "../chat/ProviderInstanceIcon";

type RoomAuthorIcon = Pick<
  ProviderInstanceEntry,
  "driverKind" | "accentColor" | "acpRegistryAgentId" | "acpRegistryIconUrl"
>;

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
  const hasLogo =
    provider &&
    (provider.driverKind !== "acpRegistry" ||
      provider.acpRegistryAgentId ||
      provider.acpRegistryIconUrl);
  return (
    <li
      className={cn(
        "flex items-start gap-2.5",
        own && "ms-auto w-fit max-w-[90%] flex-row-reverse",
      )}
    >
      <span
        aria-hidden="true"
        className="mt-0.5 inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-muted text-xs font-semibold ring-1 ring-inset ring-border"
      >
        {own ? (
          <UserRoundIcon className="size-4" />
        ) : hasLogo ? (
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
      <div className={cn("min-w-0", own && "rounded-xl bg-muted px-4 py-2.5")}>
        <div className="mb-1 flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
          <strong className="text-sm">{name}</strong>
          <span className="text-xs tabular-nums text-muted-foreground">
            {time === null ? (
              gt("Time unavailable")
            ) : (
              <time dateTime={iso ?? undefined}>
                {message.postedAt
                  ? time
                  : own
                    ? gt("Dispatched at {time}", { time })
                    : gt("Completed at {time}", { time })}
              </time>
            )}
          </span>
        </div>
        {children}
      </div>
    </li>
  );
}
