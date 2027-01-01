// Navigation chrome toolbar and active takeover banner extracted from RemoteBrowserLiveView.tsx
// so every browser live-view module stays strictly <= 600 lines.
import type { LiveViewInputEvent } from "@goat2/contracts-rs";
import type { FormEvent as ReactFormEvent, RefObject } from "react";

import { useWebT } from "../i18n/index";
import {
  ArrowLeftIcon,
  ArrowRightIcon,
  GlobeIcon,
  MousePointerClickIcon,
  PlusIcon,
} from "../components/solar/index";
import { Button } from "../components/ui/button";
import { RefreshIcon } from "../components/ui/refresh-icon";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { BrowserEnginePill } from "./BrowserEnginePill";
import { SiteAddress } from "./SiteAddress.tsx";
import type { BrowserEngineInfo } from "./browserEngineChoice";
import { cn } from "../lib/utils";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

interface RemoteBrowserToolbarProps {
  readonly machineName: string;
  readonly isRemote: boolean;
  readonly state: string;
  readonly engineInfo: BrowserEngineInfo | null;
  readonly displayedAddress: string;
  readonly addressDraft: string | null;
  readonly storedUrl: string | undefined;
  readonly label: string | undefined;
  readonly openNewTabNext: boolean;
  readonly canNavigate: boolean;
  readonly navigating: boolean;
  readonly canControl: boolean;
  readonly inControl: boolean;
  readonly anotherViewer: boolean;
  readonly controlBusy: boolean;
  readonly navButtonsDisabled: boolean;
  readonly addressInputRef: RefObject<HTMLInputElement | null>;
  readonly takeControlBtnRef: RefObject<HTMLButtonElement | null>;
  readonly onAddressDraftChange: (value: string | null) => void;
  readonly onOpenNewTabNextChange: (next: boolean) => void;
  readonly onAddressFormSubmit: (ev: ReactFormEvent<HTMLFormElement>) => void;
  readonly onNewTabClick: () => void;
  readonly onDispatchToolbarInput: (inputEvent: LiveViewInputEvent) => void;
  readonly onTakeControl: () => void;
  readonly onReleaseControl: () => void;
}

export function RemoteBrowserToolbar({
  machineName,
  isRemote,
  state,
  engineInfo,
  displayedAddress,
  addressDraft,
  storedUrl,
  label,
  openNewTabNext,
  canNavigate,
  navigating,
  canControl,
  inControl,
  anotherViewer,
  controlBusy,
  navButtonsDisabled,
  addressInputRef,
  takeControlBtnRef,
  onAddressDraftChange,
  onOpenNewTabNextChange,
  onAddressFormSubmit,
  onNewTabClick,
  onDispatchToolbarInput,
  onTakeControl,
  onReleaseControl,
}: RemoteBrowserToolbarProps) {
  const t = useWebT();
  const imeForm = useImeSafeFormProps();
  // An input always shows the start of its text, so the address of the page is drawn over it until the person edits it.
  const drawnAddress = storedUrl && displayedAddress === storedUrl ? storedUrl : null;

  return (
    <>
      <div
        className="flex h-10 min-h-10 shrink-0 items-center gap-1 border-b border-border/60 bg-background px-2 text-xs text-muted-foreground"
        data-remote-browser-toolbar=""
      >
        <div
          className="flex shrink-0 items-center gap-0.5"
          role="group"
          aria-label={t("browser.remote.title", { machine: machineName })}
        >
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  type="button"
                  disabled={navButtonsDisabled}
                  aria-label={t("browser.remote.back")}
                  data-remote-browser-back=""
                  onClick={() => onDispatchToolbarInput({ type: "history", direction: "back" })}
                />
              }
            >
              <ArrowLeftIcon />
            </TooltipTrigger>
            <TooltipPopup>{t("browser.remote.back")}</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  type="button"
                  disabled={navButtonsDisabled}
                  aria-label={t("browser.remote.forward")}
                  data-remote-browser-forward=""
                  onClick={() => onDispatchToolbarInput({ type: "history", direction: "forward" })}
                />
              }
            >
              <ArrowRightIcon />
            </TooltipTrigger>
            <TooltipPopup>{t("browser.remote.forward")}</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  type="button"
                  disabled={navButtonsDisabled}
                  aria-label={t("browser.remote.reload")}
                  data-remote-browser-reload=""
                  onClick={(ev) =>
                    onDispatchToolbarInput({
                      type: "reload",
                      ...(ev.shiftKey ? { ignoreCache: true } : {}),
                    })
                  }
                />
              }
            >
              <RefreshIcon refreshing={navigating} />
            </TooltipTrigger>
            <TooltipPopup>{t("browser.remote.reloadTooltip")}</TooltipPopup>
          </Tooltip>
        </div>

        <BrowserEnginePill
          engine={engineInfo?.engine ?? "builtin"}
          choice={engineInfo?.choice ?? null}
          device={machineName}
          isRemote={isRemote}
        />

        <form {...imeForm} onSubmit={onAddressFormSubmit} className="flex min-w-0 flex-1 items-center gap-1">
          <div className="relative flex min-w-0 flex-1 items-center">
            <GlobeIcon className="pointer-events-none absolute left-2 size-3.5 text-muted-foreground/70" />
            <input
              ref={addressInputRef}
              type="text"
              value={displayedAddress}
              disabled={!canNavigate || navigating}
              aria-label={t("browser.remote.addressAria", { machine: machineName })}
              placeholder={
                navigating
                  ? t("browser.remote.opening", { machine: machineName })
                  : t("browser.remote.addressPlaceholder", { machine: machineName })
              }
              data-remote-browser-address-input=""
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              onFocus={(ev) => {
                if (addressDraft === null) {
                  onAddressDraftChange(storedUrl ?? (label && !openNewTabNext ? label : ""));
                }
                ev.currentTarget.select();
              }}
              onChange={(ev) => onAddressDraftChange(ev.currentTarget.value)}
              onBlur={() => {
                if (addressDraft !== null && addressDraft.trim() === "") {
                  onAddressDraftChange(null);
                  onOpenNewTabNextChange(false);
                }
              }}
              onKeyDown={(ev) => {
                if (ev.key === "Escape" && !isImeComposingEvent(ev)) {
                  onAddressDraftChange(null);
                  onOpenNewTabNextChange(false);
                  ev.currentTarget.blur();
                }
              }}
              className={cn(
                "peer h-7 w-full min-w-0 rounded-md border border-border/70 bg-muted/40 pl-7 pr-2 text-xs text-foreground placeholder:text-placeholder focus:border-ring focus:bg-background focus:outline-none disabled:cursor-not-allowed disabled:opacity-50",
                drawnAddress && "not-focus:text-transparent",
              )}
            />
            {drawnAddress ? (
              <span aria-hidden="true" data-remote-browser-address="" className="pointer-events-none absolute inset-x-2 left-7 text-xs text-foreground peer-focus:hidden">
                <SiteAddress address={drawnAddress} />
              </span>
            ) : null}
          </div>
        </form>

        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                variant={openNewTabNext ? "secondary" : "ghost"}
                size="icon-xs"
                type="button"
                disabled={!canNavigate || navigating}
                aria-label={t("browser.remote.newTab", { machine: machineName })}
                data-remote-browser-new-tab=""
                onClick={onNewTabClick}
              />
            }
          >
            <PlusIcon />
          </TooltipTrigger>
          <TooltipPopup>{t("browser.remote.newTab", { machine: machineName })}</TooltipPopup>
        </Tooltip>

        <span className="sr-only">{t("browser.remote.title", { machine: machineName })}</span>

        {canControl && !inControl ? (
          <Button
            ref={takeControlBtnRef}
            variant="outline"
            size="xs"
            type="button"
            disabled={controlBusy || anotherViewer}
            data-remote-browser-take-control=""
            onClick={onTakeControl}
            className="shrink-0 gap-1"
          >
            <MousePointerClickIcon className="size-3" />
            <span>{anotherViewer ? t("browser.remote.anotherViewer") : t("browser.remote.takeControl")}</span>
          </Button>
        ) : !canControl && state === "live" ? (
          <span className="shrink-0 font-medium text-foreground">{t("browser.remote.live")}</span>
        ) : null}
      </div>

      {inControl ? (
        <div
          data-remote-browser-control-banner=""
          className="flex shrink-0 items-center justify-between gap-2 border-b border-border/60 bg-muted/60 px-3 py-1 text-xs text-foreground"
        >
          <span className="flex min-w-0 items-center gap-1.5 truncate font-medium">
            <span className="size-1.5 shrink-0 rounded-full bg-foreground" aria-hidden />
            <span className="truncate">{t("browser.remote.controllingBanner", { machine: machineName })}</span>
          </span>
          <Button
            type="button"
            size="xs"
            variant="outline"
            disabled={controlBusy}
            data-remote-browser-release-control=""
            onClick={onReleaseControl}
          >
            {t("browser.remote.releaseControl")}
          </Button>
        </div>
      ) : null}
    </>
  );
}
