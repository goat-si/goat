// Keep engine and machine details in the tooltip and popover. Only remote engines get a dot.
import { useState } from "react";
import type { BrowserEngine, EngineChoice } from "@goat2/contracts-rs";
import { asideIcon } from "@goat2/provider-icons";

import { useWebT } from "../i18n/index.ts";
import { GlobeIcon } from "../components/solar/index.tsx";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { cn } from "../lib/utils";

const ENGINE_NAMES: Readonly<Record<string, string>> = { aside: "Aside", chrome: "Chrome", ego: "Ego" };

function resolveEngineTitle(engine: BrowserEngine, builtinName: string): string {
  if (engine === "builtin") return builtinName;
  return ENGINE_NAMES[engine] ?? engine;
}

export function BrowserEngineIcon({
  engine,
  className = "size-4",
}: {
  readonly engine: BrowserEngine;
  readonly className?: string | undefined;
}) {
  if (engine === "aside") {
    return (
      <svg
        aria-hidden="true"
        className={cn("shrink-0", className)}
        viewBox={asideIcon.viewBox}
        fill="currentColor"
      >
        {asideIcon.paths.map((p, idx) => (
          <path key={idx} d={p.d} />
        ))}
      </svg>
    );
  }
  if (engine === "chrome") {
    return (
      <svg
        aria-hidden="true"
        className={cn("shrink-0", className)}
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <circle cx="12" cy="12" r="9" />
        <circle cx="12" cy="12" r="3" />
        <path d="M12 9h8.4" />
        <path d="M14.598 13.5l-4.2 7.275" />
        <path d="M9.402 13.5l-4.2 -7.275" />
      </svg>
    );
  }
  if (engine === "ego") {
    return (
      <svg
        aria-hidden="true"
        className={cn("shrink-0", className)}
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <circle cx="12" cy="12" r="9" />
        <path d="M9.5 8.5h5.5M9.5 12h4.5M9.5 15.5h5.5M9.5 8.5v7" />
      </svg>
    );
  }
  return <GlobeIcon aria-hidden="true" className={cn("shrink-0", className)} />;
}

export interface BrowserEnginePillProps {
  readonly engine: BrowserEngine;
  /** The machine it runs on; null while unknown (the pill then names the engine only). */
  readonly device: string | null;
  readonly isRemote?: boolean | undefined;
  /** Optional host EngineChoice metadata (reason, fallback attempts) shown in the click popover. */
  readonly choice?: EngineChoice | null | undefined;
  /** "toolbar" hides local default builtin (0px); "card" renders the frosted 24px hover-corner trigger. */
  readonly variant?: "toolbar" | "card" | undefined;
  readonly thread?: string | undefined;
  /** Backwards-compatible layout prop; toolbar rendering is logo-only. */
  readonly layout?: "full" | "responsive" | undefined;
  readonly onOpenChange?: ((open: boolean) => void) | undefined;
  readonly className?: string | undefined;
}

export function BrowserEnginePill({
  engine,
  device,
  isRemote = false,
  choice = null,
  variant = "toolbar",
  thread,
  onOpenChange,
  className,
}: BrowserEnginePillProps) {
  const t = useWebT();
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [tooltipOpen, setTooltipOpen] = useState(false);

  // The local GOAT browser hides in the address bar, unless the host fell back to it: then the
  // skipped engines and why stay one click away.
  const fellBack = choice?.attempts.some((attempt) => !attempt.ok) ?? false;
  if (variant === "toolbar" && engine === "builtin" && !isRemote && !fellBack) {
    return null;
  }

  const builtinName = t("browser.enginePill.builtinName");
  const engineTitle = resolveEngineTitle(engine, builtinName);
  const deviceName = device ?? choice?.device ?? null;
  const scopeLabel = isRemote ? t("browser.enginePill.remote") : t("providers.detail.thisMac");
  const accessibleLabel = deviceName
    ? t("browser.enginePill.onDevice", { engine: engineTitle, device: deviceName })
    : engineTitle;
  const tooltipText = deviceName
    ? accessibleLabel
    : t("browser.enginePill.onDevice", { engine: engineTitle, device: scopeLabel });

  const handleOpenChange = (open: boolean) => {
    setPopoverOpen(open);
    if (open) setTooltipOpen(false);
    onOpenChange?.(open);
  };

  const triggerClassName =
    variant === "card"
      ? cn(
          "pointer-events-auto relative flex size-6 shrink-0 items-center justify-center rounded-full border border-border bg-popover text-popover-foreground shadow-sm transition-colors duration-[90ms] ease-out hover:duration-0 outline-none hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring",
          className,
        )
      : cn(
          "relative flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors duration-[90ms] ease-out hover:duration-0 outline-none hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring",
          isRemote && "bg-accent/60 text-foreground",
          className,
        );

  const remoteDotClassName =
    variant === "card"
      ? "absolute -right-0.5 -bottom-0.5 size-2 rounded-full bg-foreground ring-1 ring-popover"
      : "absolute -right-0.5 -bottom-0.5 size-2 rounded-full bg-foreground ring-2 ring-background";

  return (
    <Popover open={popoverOpen} onOpenChange={handleOpenChange}>
      <Tooltip
        open={popoverOpen ? false : tooltipOpen}
        onOpenChange={(next, details) => {
          if (details.reason === "escape-key") {
            details.cancel();
            details.allowPropagation();
            setTooltipOpen(false);
            return;
          }
          setTooltipOpen(next);
        }}
      >
        <TooltipTrigger
          render={
            <PopoverTrigger
              render={
                <button
                  type="button"
                  className={triggerClassName}
                  data-browser-engine-pill={engine}
                  data-browser-engine-remote={isRemote ? "true" : undefined}
                  aria-label={accessibleLabel}
                  onClick={(event) => event.stopPropagation()}
                />
              }
            />
          }
        >
          <BrowserEngineIcon engine={engine} className={variant === "card" ? "size-3.5" : "size-4"} />
          {isRemote ? <span aria-hidden="true" data-browser-engine-remote-dot="" className={remoteDotClassName} /> : null}
        </TooltipTrigger>
        <TooltipPopup side="top">{tooltipText}</TooltipPopup>
      </Tooltip>
      <PopoverPopup side="bottom" align="start" padding="none" className="w-60 p-3">
        <div data-browser-engine-popover="" className="space-y-2 text-xs">
          <div className="flex items-center justify-between gap-2">
            <span className="truncate font-semibold text-foreground">{engineTitle}</span>
            <span className="shrink-0 text-muted-foreground">{scopeLabel}</span>
          </div>
          <div className="space-y-1 text-muted-foreground">
            {deviceName ? (
              <div className="truncate">
                {t("fleet.table.colMachine")}
                {": "}
                <span className="text-foreground">{deviceName}</span>
              </div>
            ) : null}
            {thread ? (
              <div className="truncate">
                {t("composer.thread")}
                {": "}
                <span className="text-foreground">{thread}</span>
              </div>
            ) : null}
            {choice?.reason ? (
              <div className="break-words">
                {t("browser.enginePill.reason")}
                {": "}
                <span className="text-foreground">{choice.reason}</span>
              </div>
            ) : null}
            {choice && choice.attempts.length > 0 ? (
              <div className="space-y-0.5 pt-0.5">
                <div className="text-muted-foreground">{t("browser.enginePill.attempts")}</div>
                <ul className="space-y-0.5">
                  {choice.attempts.map((attempt, index) => (
                    <li key={`${attempt.engine}-${index}`} className="break-words text-foreground">
                      {resolveEngineTitle(attempt.engine, builtinName)}
                      {attempt.reason ? ` · ${attempt.reason}` : ""}
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
          </div>
        </div>
      </PopoverPopup>
    </Popover>
  );
}
