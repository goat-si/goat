import { InfoIcon } from "~/components/solar";
import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";

import { flushSync } from "react-dom";

import { cn } from "~/lib/utils";
import { Button } from "../ui/button";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/popover";
import { ComposerBanner, type ComposerBannerVariant } from "./ComposerBanner";
import { observeResize } from "~/lib/observeResize";
import "../../i18n/groups/composerView.ts";
import { useWebT } from "../../i18n/index.ts";

// Match the duration-220 exit transition before removing a dismissed notice.
const DISMISS_TRANSITION_MS = 220;

export interface ComposerBannerStackItem {
  readonly id: string;
  readonly variant: ComposerBannerVariant;
  readonly priority?: "urgent" | "activity" | "notice";
  readonly icon: ReactNode;
  readonly title: ReactNode;
  readonly description?: ReactNode;
  readonly children?: ReactNode;
  readonly actions?: ReactNode;
  readonly dismissLabel?: string;
  readonly onDismiss?: () => void;
}

export type ComposerBannerStackContent = Pick<
  ComposerBannerStackItem,
  "id" | "variant" | "priority"
> & { readonly content: ReactNode };

type ComposerBannerStackEntry = ComposerBannerStackItem | ComposerBannerStackContent;

function bannerPriority(item: ComposerBannerStackEntry) {
  if (item.priority === "urgent" || item.variant === "error" || item.variant === "warning") {
    return 0;
  }
  if (item.priority === "activity") {
    return 1;
  }
  return 2;
}

interface ComposerBannerStackProps {
  readonly className?: string;
  readonly items: ReadonlyArray<ComposerBannerStackEntry>;
  readonly attachedAbove?: ReactNode;
}

export function ComposerBannerStack({ className, items, attachedAbove }: ComposerBannerStackProps) {
  const t = useWebT();
  const [stackExpanded, setStackExpanded] = useState(false);
  const noticesRef = useRef<HTMLDivElement>(null);
  const peekRef = useRef<HTMLButtonElement>(null);
  const expandedItemsRef = useRef<HTMLDivElement>(null);
  const expandedItemsId = useId();
  const [requestedExitingItemId, setExitingItemId] = useState<string | null>(null);
  const exitingItemPresent =
    requestedExitingItemId !== null && items.some((item) => item.id === requestedExitingItemId);
  const exitingItemId = exitingItemPresent ? requestedExitingItemId : null;
  // Forget a dismissed notice once it is gone, so the same notice coming back shows again.
  if (requestedExitingItemId !== null && !exitingItemPresent) {
    setExitingItemId(null);
  }

  if (items.length < 2 && stackExpanded) {
    setStackExpanded(false);
  }

  const expandAndFocusNotice = () => {
    flushSync(() => setStackExpanded(true));
    const container = expandedItemsRef.current;
    const firstControl = container?.querySelector<HTMLElement>(
      'button:not(:disabled), a[href], input:not(:disabled), [tabindex="0"]',
    );
    (firstControl ?? container)?.focus({ preventScroll: true });
  };

  const orderedItems = items.toSorted((a, b) => bannerPriority(a) - bannerPriority(b));
  const frontItem = orderedItems[0];
  if (!frontItem) {
    return (
      <>
        {null}
        {attachedAbove}
        {null}
      </>
    );
  }
  const stackedItems = orderedItems.slice(1);
  const hasStack = stackedItems.length > 0;
  const showCollapsedStackCap = hasStack && exitingItemId !== frontItem.id;
  const firstStackedItem = stackedItems[0];

  const requestDismiss = (item: ComposerBannerStackEntry) => {
    if (!("onDismiss" in item) || !item.onDismiss || exitingItemId) {
      return;
    }
    setExitingItemId(item.id);
    // A timer, not transitionend: the dismissal must commit even when the stack unmounts
    // (thread switch) or a collapsed composer hides it mid-exit, and transitionend never fires then.
    setTimeout(() => item.onDismiss?.(), DISMISS_TRANSITION_MS);
  };

  return (
    <>
      {hasStack ? (
        <div
          ref={noticesRef}
          data-composer-banner-stack="true"
          data-chat-composer-collapsed-controls="true"
          className={cn("relative z-20 min-h-3", stackExpanded && "z-50")}
          onPointerEnter={(event) => {
            if (event.pointerType === "touch") return;
            if (document.activeElement === peekRef.current) {
              expandAndFocusNotice();
              return;
            }
            setStackExpanded(true);
          }}
          onPointerLeave={(event) => {
            if (!event.currentTarget.contains(document.activeElement)) setStackExpanded(false);
          }}
          onBlurCapture={(event) => {
            if (
              !event.currentTarget.contains(event.relatedTarget) &&
              !event.currentTarget.matches(":hover")
            ) {
              setStackExpanded(false);
            }
          }}
          onKeyDown={(event) => {
            if (event.key !== "Escape" || !stackExpanded) return;
            event.preventDefault();
            event.stopPropagation();
            flushSync(() => setStackExpanded(false));
            peekRef.current?.focus({ preventScroll: true });
          }}
        >
          {showCollapsedStackCap && firstStackedItem ? (
            <ComposerBanner.Peek
              ref={peekRef}
              variant={firstStackedItem.variant}
              aria-label={t("composerView.showOtherNotices")}
              aria-expanded={stackExpanded}
              aria-controls={expandedItemsId}
              aria-hidden={stackExpanded || undefined}
              tabIndex={stackExpanded ? -1 : 0}
              onClick={(event) => {
                event.currentTarget.focus({ preventScroll: true });
                expandAndFocusNotice();
              }}
              className={cn(stackExpanded && "pointer-events-none invisible opacity-0")}
            />
          ) : null}
          <div
            id={expandedItemsId}
            ref={expandedItemsRef}
            role="group"
            aria-label={t("composerView.otherNotices")}
            tabIndex={-1}
            data-composer-banner-stack-expanded-items="true"
            className={cn(
              "grid transition-[grid-template-rows] duration-150 ease-out focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring",
              stackExpanded ? "grid-rows-[1fr]" : "grid-rows-[0fr]",
            )}
          >
            {/* Horizontal clipping shaves the right border at fractional widths. */}
            <div className="min-h-0 overflow-y-clip">
              <div
                className={cn(
                  // The GPU layer is held only while expanded: collapsed, the stack is invisible at once (visibility does
                  // not animate here), so a layer kept for it drew nothing and only cost GPU memory.
                  "space-y-2 pb-2 transition-[opacity,transform] duration-150 ease-out",
                  stackExpanded
                    ? "pointer-events-auto visible translate-y-0 opacity-100 transform-gpu will-change-transform"
                    : "pointer-events-none invisible translate-y-1 opacity-0",
                )}
              >
                {stackedItems.map((item) => (
                  <div
                    key={item.id}
                    className={cn(
                      "transition-[opacity,translate] duration-220 ease-in",
                      exitingItemId === item.id
                        ? "pointer-events-none translate-y-28 opacity-0"
                        : "opacity-100",
                    )}
                  >
                    <ComposerBannerStackAlert
                      item={item}
                      attached={false}
                      exiting={exitingItemId === item.id}
                      onDismissRequest={() => requestDismiss(item)}
                    />
                  </div>
                ))}
              </div>
            </div>
          </div>
        </div>
      ) : null}
      {attachedAbove}
      <ComposerBanner.Attachment
        className={className}
        data-composer-banner-drawer="true"
        data-chat-composer-collapsed-controls="true"
      >
        <div
          key={frontItem.id}
          className={cn(
            "relative z-10 transition-[opacity,translate] duration-220 ease-in",
            exitingItemId === frontItem.id
              ? "pointer-events-none translate-y-16 opacity-0"
              : "opacity-100",
          )}
          onPointerDownCapture={() => {
            setStackExpanded(false);
            const activeElement = document.activeElement;
            if (
              activeElement instanceof HTMLElement &&
              noticesRef.current?.contains(activeElement)
            ) {
              activeElement.blur();
            }
          }}
        >
          <ComposerBannerStackAlert
            item={frontItem}
            attached
            exiting={exitingItemId === frontItem.id}
            onDismissRequest={() => requestDismiss(frontItem)}
          />
        </div>
      </ComposerBanner.Attachment>
    </>
  );
}

const SUBPIXEL_ROUNDING = 0.001;
const DETAILS_HIDE_HYSTERESIS_PX = 1;

function measureDetailsRecovery(details: HTMLButtonElement | null): number {
  if (!details) return 0;
  let container = details.parentElement;
  while (container && getComputedStyle(container).display === "contents") {
    container = container.parentElement;
  }
  const gap = container ? Number.parseFloat(getComputedStyle(container).columnGap) : 0;
  const raw = details.getBoundingClientRect().width + (Number.isFinite(gap) ? gap : 0);
  // Keep 1px of hide hysteresis while the details trigger is mounted so subpixel rounding
  // or non-16px root font scaling cannot toggle the button on/off in a ResizeObserver loop.
  return Math.max(0, raw - DETAILS_HIDE_HYSTERESIS_PX);
}

export function NoticeText({
  children,
  className,
  detailsLabel,
}: {
  readonly children: ReactNode;
  readonly className: string;
  readonly detailsLabel: string;
}) {
  const t = useWebT();
  const textRef = useRef<HTMLSpanElement>(null);
  const detailsRef = useRef<HTMLButtonElement>(null);
  const [showDetails, setShowDetails] = useState(false);

  useLayoutEffect(() => {
    const text = textRef.current;
    if (!text) return;
    const range = document.createRange();
    const measure = () => {
      // Ignore the space taken by the details button itself so it cannot
      // sustain its own overflow after the text would otherwise fit.
      const recoveredWidth = measureDetailsRecovery(detailsRef.current);
      const hidden = getComputedStyle(text).position === "absolute";
      setShowDetails(
        hidden ||
          [text, ...text.querySelectorAll("*")].some((element) => {
            // A range spans laid-out content only; scrollWidth also counts positioned layers
            // such as a link's touch hit area, which overflow without cutting any text.
            // The two rects can disagree by float rounding (~0.00001px on phones); real
            // overflow is at least one layout unit, 1/64 of a device pixel.
            range.selectNodeContents(element);
            return (
              range.getBoundingClientRect().width >
              element.getBoundingClientRect().width + recoveredWidth + SUBPIXEL_ROUNDING
            );
          }),
      );
    };
    measure();
    const stopObserving = observeResize(text, measure);
    const mutations = new MutationObserver(measure);
    mutations.observe(text, { childList: true, subtree: true, characterData: true });
    return () => {
      stopObserving();
      mutations.disconnect();
    };
  }, []);

  return (
    <span className="contents">
      <span ref={textRef} className={className}>
        {children}
      </span>
      {showDetails ? (
        <Popover>
          <PopoverTrigger
            openOnHover
            render={
              <Button
                ref={detailsRef}
                size="icon-xs"
                variant="ghost-muted"
                aria-label={detailsLabel}
                className="flex-none self-center"
              />
            }
          >
            <InfoIcon />
          </PopoverTrigger>
          <PopoverPopup
            aria-label={t("composerView.noticeDetails")}
            tooltipStyle
            side="top"
            className="max-w-[min(30rem,calc(100vw-2rem))] whitespace-normal wrap-anywhere [--inline-button-text-align:start] [--inline-button-white-space:normal] [&_[data-slot=inline-button]]:max-w-full"
          >
            <ComposerBanner.Scroll className="max-h-[min(var(--available-height),24rem,40dvh)]">
              {children}
            </ComposerBanner.Scroll>
          </PopoverPopup>
        </Popover>
      ) : null}
    </span>
  );
}

function isElementOverflowing(
  element: HTMLElement,
  range: Range,
  recoveredWidth: number,
): boolean {
  if (getComputedStyle(element).position === "absolute") return true;
  return [element, ...element.querySelectorAll("*")].some((node) => {
    // A range spans laid-out content only; scrollWidth also counts positioned layers
    // such as a link's touch hit area, which overflow without cutting any text.
    // The two rects can disagree by float rounding (~0.00001px on phones); real
    // overflow is at least one layout unit, 1/64 of a device pixel.
    range.selectNodeContents(node);
    return (
      range.getBoundingClientRect().width >
      node.getBoundingClientRect().width + recoveredWidth + SUBPIXEL_ROUNDING
    );
  });
}

function NoticeContent({
  title,
  description,
}: {
  readonly title: ReactNode;
  readonly description?: ReactNode;
}) {
  const t = useWebT();
  const titleRef = useRef<HTMLSpanElement>(null);
  const descriptionRef = useRef<HTMLSpanElement>(null);
  const detailsRef = useRef<HTMLButtonElement>(null);
  const [showDetails, setShowDetails] = useState(false);

  useLayoutEffect(() => {
    const titleEl = titleRef.current;
    const descEl = descriptionRef.current;
    const targets = [titleEl, descEl].filter((el): el is HTMLSpanElement => el !== null);
    if (targets.length === 0) return;
    const range = document.createRange();
    const measure = () => {
      // Ignore the space taken by the single details button itself so it cannot
      // sustain its own overflow after the text would otherwise fit.
      const recoveredWidth = measureDetailsRecovery(detailsRef.current);
      setShowDetails(targets.some((el) => isElementOverflowing(el, range, recoveredWidth)));
    };
    measure();
    const stopObserving = observeResize(targets, measure);
    const mutations = new MutationObserver(measure);
    for (const target of targets) {
      mutations.observe(target, { childList: true, subtree: true, characterData: true });
    }
    return () => {
      stopObserving();
      mutations.disconnect();
    };
  }, [Boolean(description)]);

  return (
    <span className="contents">
      <span ref={titleRef} className="min-w-0 truncate font-medium leading-7 sm:leading-6">
        {title}
      </span>
      {description ? (
        <span
          ref={descriptionRef}
          className="w-0 min-w-0 grow truncate text-muted-foreground @max-[400px]:sr-only"
        >
          {description}
        </span>
      ) : null}
      {showDetails ? (
        <Popover>
          <PopoverTrigger
            openOnHover
            render={
              <Button
                ref={detailsRef}
                size="icon-xs"
                variant="ghost-muted"
                aria-label={description ? t("composerView.showNoticeDetails") : t("composerView.showTitleDetails")}
                className="flex-none self-center"
              />
            }
          >
            <InfoIcon />
          </PopoverTrigger>
          <PopoverPopup
            aria-label={t("composerView.noticeDetails")}
            tooltipStyle
            side="top"
            className="max-w-[min(30rem,calc(100vw-2rem))] whitespace-normal wrap-anywhere [--inline-button-text-align:start] [--inline-button-white-space:normal] [&_[data-slot=inline-button]]:max-w-full"
          >
            <ComposerBanner.Scroll className="max-h-[min(var(--available-height),24rem,40dvh)]">
              <div className="font-medium">{title}</div>
              {description ? <div className="mt-0.5 text-muted-foreground">{description}</div> : null}
            </ComposerBanner.Scroll>
          </PopoverPopup>
        </Popover>
      ) : null}
    </span>
  );
}

function ComposerBannerStackAlert({
  item,
  attached,
  exiting,
  onDismissRequest,
}: {
  readonly item: ComposerBannerStackEntry;
  readonly attached: boolean;
  readonly exiting: boolean;
  readonly onDismissRequest: () => void;
}) {
  const t = useWebT();
  if ("content" in item) {
    return (
      <ComposerBanner.Root
        density="comfortable"
        placement={attached ? "attached" : "floating"}
        variant={item.variant}
      >
        {item.content}
      </ComposerBanner.Root>
    );
  }
  return (
    <ComposerBanner.Root
      role="alert"
      placement={attached ? "attached" : "floating"}
      variant={item.variant}
      density="comfortable"
    >
      <ComposerBanner.Row layout={item.priority === "activity" ? "inline" : "wrap-actions"}>
        <ComposerBanner.Icon className="h-(--composer-banner-icon-column) self-start">
          {item.icon}
        </ComposerBanner.Icon>
        <ComposerBanner.Content className="whitespace-nowrap">
          <NoticeContent title={item.title} description={item.description} />
        </ComposerBanner.Content>
        {item.actions || item.onDismiss ? (
          <ComposerBanner.Actions>
            {item.actions}
            {item.onDismiss ? (
              <ComposerBanner.Dismiss
                aria-label={item.dismissLabel ?? t("composerView.dismissWarning")}
                disabled={exiting}
                onClick={onDismissRequest}
              />
            ) : null}
          </ComposerBanner.Actions>
        ) : null}
      </ComposerBanner.Row>
      {item.children ? <ComposerBanner.Children>{item.children}</ComposerBanner.Children> : null}
    </ComposerBanner.Root>
  );
}
