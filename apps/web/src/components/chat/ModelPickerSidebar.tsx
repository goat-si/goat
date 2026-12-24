import { Toolbar } from "@base-ui/react/toolbar";
import { type ProviderInstanceId } from "@goat2/contracts";
import { memo, useLayoutEffect, useRef, useState } from "react";
import { PlusIcon, StarIcon } from "~/components/solar";
import { ProviderInstanceIcon } from "./ProviderInstanceIcon";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { cn } from "~/lib/utils";
import {
  isProviderInstancePickerReady,
  shouldShowInstanceBadge,
  type ProviderInstanceEntry,
} from "../../providerInstances";
import "../../i18n/groups/composerView.ts";
import { useWebT } from "../../i18n/index.ts";

function describeUnavailableInstance(
  entry: ProviderInstanceEntry,
  t: ReturnType<typeof useWebT>,
): string {
  const provider = entry.displayName;
  if (!entry.enabled || entry.status === "disabled") {
    return t("composerView.providerDisabled", { provider });
  }
  if (entry.status === "ready" && entry.isAvailable) {
    return provider;
  }
  const message = entry.snapshot.message?.trim();
  if (entry.status === "error") {
    return message
      ? t("composerView.providerUnavailableDetail", { provider, message })
      : t("composerView.providerUnavailable", { provider });
  }
  if (entry.status === "warning") {
    return message
      ? t("composerView.providerLimitedDetail", { provider, message })
      : t("composerView.providerLimited", { provider });
  }
  return message
    ? t("composerView.providerNotReadyDetail", { provider, message })
    : t("composerView.providerNotReady", { provider });
}

const SELECTED_INDICATOR_CLASS =
  "pointer-events-none absolute right-0.5 top-1/2 z-10 h-5 w-0.75 -translate-y-1/2 rounded-full bg-(--fg-primary)";
const NEW_BADGE_CLASS =
  "pointer-events-none absolute right-0.5 top-0.5 z-10 size-1.5 rounded-full bg-(--fg-primary)";

const PICKER_TOOLTIP_SIDE = "left" as const;
const PICKER_TOOLTIP_SIDE_OFFSET = 8;

export const ModelPickerSidebar = memo(function ModelPickerSidebar(props: {
  selectedInstanceId: ProviderInstanceId | "favorites";
  onSelectInstance: (instanceId: ProviderInstanceId | "favorites") => void;
  onFocusSearch: () => void;
  instanceEntries: ReadonlyArray<ProviderInstanceEntry>;
  showFavorites?: boolean;
  disabledInstanceIds?: ReadonlySet<ProviderInstanceId>;
  selectableUnavailableInstanceIds?: ReadonlySet<ProviderInstanceId>;
  getDisabledInstanceTooltip?: (entry: ProviderInstanceEntry) => string;
  newBadgeInstanceIds?: ReadonlySet<ProviderInstanceId>;
  /** Shows an "Add provider" button at the bottom of the rail. */
  onAddProvider?: () => void;
  addProviderDisabledReason?: string | null;
}) {
  const t = useWebT();
  const handleSelect = (instanceId: ProviderInstanceId | "favorites") => {
    props.onSelectInstance(instanceId);
  };
  const showFavorites = props.showFavorites ?? true;
  const sidebarContentRef = useRef<HTMLDivElement>(null);
  const [selectedIndicatorTop, setSelectedIndicatorTop] = useState<number | null>(null);
  useLayoutEffect(() => {
    const content = sidebarContentRef.current;
    if (!content) {
      return;
    }
    const selectedItem = Array.from(
      content.querySelectorAll<HTMLElement>("[data-model-picker-provider]"),
    ).find((item) => item.dataset.modelPickerProvider === props.selectedInstanceId);
    if (!selectedItem) {
      setSelectedIndicatorTop(null);
      return;
    }
    setSelectedIndicatorTop(selectedItem.offsetTop + selectedItem.offsetHeight / 2 - 10);
  }, [
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Adding, removing or reordering providers moves the selected item, so the indicator re-measures.
    props.instanceEntries,
    props.selectedInstanceId,
    showFavorites,
  ]);

  return (
    <Toolbar.Root
      className="w-11 shrink-0 overflow-hidden bg-(--surface-bevel-outer)"
      data-model-picker-sidebar="true"
      aria-label={t("usage.sidebar.providersSection")}
      orientation="vertical"
      onKeyDown={(event) => {
        if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        if (event.key === "ArrowRight") {
          event.preventDefault();
          props.onFocusSearch();
          return;
        }
      }}
    >
      <div className="h-full overflow-y-auto overscroll-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
        <div ref={sidebarContentRef} className="relative flex min-h-full flex-col items-center gap-1 px-1.5 py-2">
          {selectedIndicatorTop !== null ? (
            <div
              data-model-picker-selected-indicator="true"
              className={cn(
                SELECTED_INDICATOR_CLASS,
                "translate-y-0 transition-[top] duration-150 ease-out",
              )}
              style={{ top: selectedIndicatorTop }}
            />
          ) : null}
          {showFavorites ? (
            <>
              <div className="relative flex w-full justify-center" data-model-picker-provider="favorites">
                <Tooltip>
                  <TooltipTrigger
                    render={
                      <Toolbar.Button
                        className={cn(
                          "relative isolate flex size-7 cursor-pointer items-center justify-center rounded-lg transition-[background-color,color] duration-90 ease-out hover:duration-0 hover:bg-(--surface-row-hover) focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none",
                          props.selectedInstanceId === "favorites" &&
                            "bg-(--surface-row-active) ring-1 ring-inset ring-(--border-bevel-inner)",
                        )}
                        onClick={() => handleSelect("favorites")}
                        type="button"
                        aria-label={t("providers.modelChip.favorites")}
                        aria-pressed={props.selectedInstanceId === "favorites"}
                      >
                        <StarIcon className="size-4 fill-current shrink-0" aria-hidden />
                      </Toolbar.Button>
                    }
                  />
                  <TooltipPopup
                    side={PICKER_TOOLTIP_SIDE}
                    sideOffset={PICKER_TOOLTIP_SIDE_OFFSET}
                    align="center"
                  >
                    {t("providers.modelChip.favorites")}
                  </TooltipPopup>
                </Tooltip>
              </div>
              <div className="border-b border-border/70" aria-hidden="true" />
            </>
          ) : null}

          {props.instanceEntries.map((entry) => {
            const isUnavailable = !isProviderInstancePickerReady(entry);
            const isContextDisabled = props.disabledInstanceIds?.has(entry.instanceId) ?? false;
            const unavailableSelectionIsReachable =
              props.selectableUnavailableInstanceIds?.has(entry.instanceId) ?? false;
            const isDisabled =
              (isUnavailable && !unavailableSelectionIsReachable) || isContextDisabled;
            const isSelected = props.selectedInstanceId === entry.instanceId;
            const showNewBadge = props.newBadgeInstanceIds?.has(entry.instanceId) ?? false;
            const showInstanceBadge = shouldShowInstanceBadge(entry, props.instanceEntries);

            const tooltip = isUnavailable
              ? describeUnavailableInstance(entry, t)
              : isContextDisabled
                ? (props.getDisabledInstanceTooltip?.(entry) ?? entry.displayName)
                : showNewBadge
                  ? t("composerView.providerNewTooltip", { provider: entry.displayName })
                  : entry.displayName;

            const button = (
              <Toolbar.Button
                className={cn(
                  "relative isolate flex size-7 cursor-pointer items-center justify-center rounded-lg transition-[background-color,color] duration-90 ease-out hover:duration-0 hover:bg-(--surface-row-hover) focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none",
                  isSelected &&
                    "bg-(--surface-row-active) ring-1 ring-inset ring-(--border-bevel-inner)",
                  isDisabled && "opacity-50 cursor-not-allowed hover:bg-transparent",
                )}
                data-provider-accent-color={entry.accentColor}
                onClick={() => !isDisabled && handleSelect(entry.instanceId)}
                disabled={isDisabled}
                focusableWhenDisabled={!isDisabled}
                aria-pressed={isSelected}
                type="button"
                aria-label={
                  isUnavailable || isContextDisabled
                    ? tooltip
                    : showNewBadge
                      ? t("composerView.providerNew", { provider: entry.displayName })
                      : entry.displayName
                }
              >
                <ProviderInstanceIcon
                  driverKind={entry.driverKind}
                  displayName={entry.displayName}
                  accentColor={entry.accentColor}
                  acpRegistryAgentId={entry.acpRegistryAgentId}
                  acpRegistryIconUrl={entry.acpRegistryIconUrl}
                  showBadge={showInstanceBadge}
                  className="size-5 z-30"
                  iconClassName="size-4"
                  indicatorBackground={
                    isSelected ? "var(--surface-row-active)" : "var(--surface-bevel-outer)"
                  }
                  {...(entry.accentColor ? { badgeClassName: "h-3 min-w-3 px-0.5 text-5xs" } : {})}
                />
                {showNewBadge ? <span className={NEW_BADGE_CLASS} aria-hidden /> : null}
              </Toolbar.Button>
            );

            const trigger = isDisabled ? (
              <span className="relative block w-full">{button}</span>
            ) : (
              button
            );

            return (
              <div
                key={entry.instanceId}
                className="relative flex w-full justify-center"
                data-model-picker-provider={entry.instanceId}
              >
                <Tooltip>
                  <TooltipTrigger render={trigger} />
                  <TooltipPopup
                    side={PICKER_TOOLTIP_SIDE}
                    sideOffset={PICKER_TOOLTIP_SIDE_OFFSET}
                    align="center"
                  >
                    {tooltip}
                  </TooltipPopup>
                </Tooltip>
              </div>
            );
          })}
          {props.onAddProvider ? (
            <AddProviderRailButton
              onAddProvider={props.onAddProvider}
              disabledReason={props.addProviderDisabledReason ?? null}
            />
          ) : null}
        </div>
      </div>
    </Toolbar.Root>
  );
});

function AddProviderRailButton(props: {
  onAddProvider: () => void;
  disabledReason: string | null;
}) {
  const t = useWebT();
  const disabled = props.disabledReason !== null;
  return (
    <div className="mt-auto flex w-full justify-center pt-1" data-model-picker-add-provider="true">
      <Tooltip>
        <TooltipTrigger
          render={
            <Toolbar.Button
              className={cn(
                "relative isolate flex size-7 cursor-pointer items-center justify-center rounded-lg text-muted-foreground transition-[background-color,color] duration-90 ease-out hover:duration-0 hover:bg-(--surface-row-hover) hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none",
                disabled && "opacity-50 cursor-not-allowed hover:bg-transparent",
              )}
              type="button"
              disabled={disabled}
              focusableWhenDisabled
              aria-label={props.disabledReason ?? t("composerView.addProvider")}
              onClick={() => {
                if (!disabled) props.onAddProvider();
              }}
            >
              <PlusIcon className="size-4 shrink-0" aria-hidden />
            </Toolbar.Button>
          }
        />
        <TooltipPopup
          side={PICKER_TOOLTIP_SIDE}
          sideOffset={PICKER_TOOLTIP_SIDE_OFFSET}
          align="center"
        >
          {props.disabledReason ?? t("composerView.addProvider")}
        </TooltipPopup>
      </Tooltip>
    </div>
  );
}
