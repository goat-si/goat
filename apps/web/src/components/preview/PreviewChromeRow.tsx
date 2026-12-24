import { RefreshIcon } from "~/components/ui/refresh-icon";
import {
  ArrowLeftIcon as ArrowLeft,
  ArrowRightIcon as ArrowRight,
  CameraIcon as Camera,
  MousePointerClickIcon as MousePointerClick,
  PictureInPictureIcon as PictureInPicture2,
} from "~/components/solar";
import { type ReactNode, useEffect, useRef } from "react";

import { Button } from "~/components/ui/button";
import { PreviewAddressBar, type PreviewAddressBarProps } from "./PreviewAddressBar";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { cn } from "~/lib/utils";
import "../../i18n/groups/surfaceView.ts";
import { useWebT } from "../../i18n/index.ts";

interface Props extends Omit<PreviewAddressBarProps, "disabled" | "inputRef"> {
  density?: "default" | "compact";
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  refreshDisabled: boolean;
  inputDisabled?: boolean | undefined;
  focusUrlNonce?: number | undefined;
  onBack: () => void;
  onForward: () => void;
  onRefresh: () => void;
  /** GOAT 2: Shift+Click on Refresh hard-reloads, as in a web browser; without it Shift+Click refreshes. */
  onHardReload?: (() => void) | undefined;
  /** Present only where Stop reaches the page; otherwise the button refreshes while loading. */
  onStopLoading?: (() => void) | undefined;
  onSubmit: (url: string) => void;
  onOpenInBrowser?: (() => void) | undefined;
  onCapture?: ((record: boolean) => void) | undefined;
  captureDisabled?: boolean | undefined;
  recording?: boolean | undefined;
  onPictureInPicture?: (() => void) | undefined;
  pictureInPicture?: boolean | undefined;
  pictureInPictureDisabled?: boolean | undefined;
  onPickElement?: (() => void) | undefined;
  pickActive?: boolean | undefined;
  pickDisabled?: boolean | undefined;
  pickDisabledReason?: string | undefined;
  trailingActions?: ReactNode;
  leadingActions?: ReactNode;
}

const NOOP = () => {};

export function PreviewChromeRow({
  density = "default",
  addressKey,
  threadRef,
  tabId,
  tabs,
  history,
  onActivateTab,
  url,
  loading,
  canGoBack,
  canGoForward,
  refreshDisabled,
  inputDisabled,
  focusUrlNonce,
  onBack,
  onForward,
  onRefresh,
  onHardReload,
  onStopLoading,
  onSubmit,
  onInvalidInput,
  onOpenInBrowser,
  onCapture,
  captureDisabled,
  recording,
  onPictureInPicture,
  pictureInPicture,
  pictureInPictureDisabled,
  onPickElement,
  pickActive,
  pickDisabled,
  pickDisabledReason,
  trailingActions,
  leadingActions,
}: Props) {
  const t = useWebT();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const stoppable = loading && onStopLoading !== undefined;
  useEffect(() => {
    if (focusUrlNonce === undefined) return;
    inputRef.current?.focus();
    inputRef.current?.select();
  }, [focusUrlNonce]);

  return (
    <div className="relative">
      <div
        className={cn(
          "flex h-10 min-h-10 shrink-0 items-center gap-1 border-b border-border/60 bg-background px-2 in-data-[preview-panel-mode=inline]:mb-3 in-data-[preview-panel-mode=inline]:h-7 in-data-[preview-panel-mode=inline]:min-h-7 in-data-[preview-panel-mode=inline]:border-b-transparent",
          density === "compact" && "h-7 min-h-7 rounded-lg border-b-0 px-1",
        )}
        data-surface-subheader
      >
        <div className="flex items-center gap-0.5" role="group" aria-label={t("shortcuts.help.group.navigation")}>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  onClick={canGoBack ? onBack : NOOP}
                  disabled={!canGoBack}
                  aria-label={t("browser.remote.back")}
                  type="button"
                />
              }
            >
              <ArrowLeft />
            </TooltipTrigger>
            <TooltipPopup>{t("browser.remote.back")}</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  onClick={canGoForward ? onForward : NOOP}
                  disabled={!canGoForward}
                  aria-label={t("browser.remote.forward")}
                  type="button"
                />
              }
            >
              <ArrowRight />
            </TooltipTrigger>
            <TooltipPopup>{t("browser.remote.forward")}</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  onClick={
                    refreshDisabled
                      ? NOOP
                      : stoppable
                        ? onStopLoading
                        : (event) => (event.shiftKey && onHardReload ? onHardReload() : onRefresh())
                  }
                  disabled={refreshDisabled}
                  aria-label={stoppable ? t("previewSessions.stop") : t("botHome.waits.refresh")}
                  type="button"
                />
              }
            >
              <RefreshIcon refreshing={loading} />
            </TooltipTrigger>
            <TooltipPopup>{stoppable ? t("previewSessions.stop") : loading ? t("app.loading") : t("botHome.waits.refresh")}</TooltipPopup>
          </Tooltip>
        </div>

        {leadingActions}

        <PreviewAddressBar
          key={addressKey}
          addressKey={addressKey}
          threadRef={threadRef}
          tabId={tabId}
          url={url}
          tabs={tabs}
          history={history}
          disabled={inputDisabled}
          inputRef={inputRef}
          onSubmit={onSubmit}
          onInvalidInput={onInvalidInput}
          onActivateTab={onActivateTab}
          onOpenInBrowser={onOpenInBrowser}
        />

        {onPickElement ? (
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant={pickActive ? "secondary" : "ghost"}
                  size="icon-xs"
                  onClick={onPickElement}
                  disabled={pickDisabled}
                  aria-label={pickActive ? t("surfaceView.cancelAnnotation") : t("surfaceView.annotatePreview")}
                  aria-pressed={pickActive ? "true" : "false"}
                  type="button"
                />
              }
            >
              <MousePointerClick className={cn(pickActive && "text-primary")} />
            </TooltipTrigger>
            <TooltipPopup>
              {pickDisabled && pickDisabledReason
                ? pickDisabledReason
                : pickActive
                  ? t("surfaceView.cancelAnnotationEsc")
                  : t("surfaceView.annotateHint")}
            </TooltipPopup>
          </Tooltip>
        ) : null}
        {onCapture ? (
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant={recording ? "secondary" : "ghost"}
                  size="icon-xs"
                  onClick={(event) => onCapture(event.shiftKey)}
                  aria-label={recording ? t("surfaceView.stopRecording") : t("surfaceView.captureScreenshot")}
                  type="button"
                  className="relative"
                  disabled={captureDisabled}
                />
              }
            >
              <Camera className={cn(recording && "text-destructive")} />
              {recording ? (
                <span className="absolute right-0.5 top-0.5 size-1.5 motion-safe:animate-status-pulse rounded-full bg-destructive" />
              ) : null}
            </TooltipTrigger>
            <TooltipPopup>
              {recording ? t("surfaceView.stopRecording") : t("surfaceView.screenshotHint")}
            </TooltipPopup>
          </Tooltip>
        ) : null}
        {onPictureInPicture ? (
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant={pictureInPicture ? "secondary" : "ghost"}
                  size="icon-xs"
                  onClick={onPictureInPicture}
                  aria-label={
                    pictureInPicture ? t("surfaceView.closeFloatingPreview") : t("surfaceView.floatPreview")
                  }
                  aria-pressed={pictureInPicture ? "true" : "false"}
                  type="button"
                  disabled={pictureInPictureDisabled}
                />
              }
            >
              <PictureInPicture2 className={cn(pictureInPicture && "text-primary")} />
            </TooltipTrigger>
            <TooltipPopup>
              {pictureInPicture ? t("surfaceView.closeFloatingPreview") : t("surfaceView.floatPreview")}
            </TooltipPopup>
          </Tooltip>
        ) : null}
        {trailingActions}
      </div>
      <div
        aria-hidden
        data-loading={loading}
        className="preview-loading-progress pointer-events-none absolute bottom-0 left-0 z-10 h-0.5 w-full origin-left rounded-r-full bg-primary"
        style={{ boxShadow: "0 0 6px 1px var(--color-ring)" }}
      />
    </div>
  );
}
