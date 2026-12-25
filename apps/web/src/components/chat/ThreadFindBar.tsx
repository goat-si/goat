import {
  useEffect,
  useRef,
  useState,
  type ChangeEvent,
  type CompositionEvent,
  type KeyboardEvent,
  type ReactNode,
  type RefCallback,
} from "react";
import { ChevronDownIcon, ChevronUpIcon, XIcon } from "~/components/solar";
import { Button } from "../ui/button";
import { InputGroup, InputGroupAddon, InputGroupInput } from "../ui/input-group";
import { cn } from "~/lib/utils";
import {
  formatThreadFindCount,
  nextThreadFindAnnouncement,
  type ThreadFindAnnouncement,
} from "./threadFind";
import { THREAD_DETAILS_CARD_GAP } from "./threadDetailsCardLayout";
import "../../i18n/groups/threadView.ts";
import { useWebT } from "../../i18n/index.ts";

interface ThreadFindBarProps {
  /** Attached while the bar is shown. */
  readonly attach?: RefCallback<HTMLDivElement> | undefined;
  readonly open: boolean;
  readonly query: string;
  readonly matchCount: number;
  readonly counting?: boolean;
  readonly status: "loading" | "error" | null;
  readonly onRetry: () => void;
  readonly activeIndex: number;
  /** Bumped by each user search or step; background refreshes keep it. */
  readonly navigationId: number;
  /** Whether the label shows the outcome of `navigationId`: a count or a failure. */
  readonly settled: boolean;
  readonly focusRequestId: number;
  readonly onQueryChange: (query: string) => void;
  readonly onNext: () => void;
  readonly onPrevious: () => void;
  readonly onClose: () => void;
  /** GOAT 2: extra controls before Close (the Search history button). */
  readonly actions?: ReactNode;
}

export const THREAD_FIND_BAR_RESERVED_HEIGHT = 36 + THREAD_DETAILS_CARD_GAP;

export function ThreadFindBar({ attach, ...props }: ThreadFindBarProps) {
  const t = useWebT();
  const inputRef = useRef<HTMLInputElement | null>(null);
  // An IME syllable being composed is shown but not searched: find searches it
  // once the composition commits, so each intermediate step does not repaint
  // matches and move the timeline.
  const [composing, setComposing] = useState<string | null>(null);
  const commit = (value: string) => {
    setComposing(null);
    if (value !== props.query) props.onQueryChange(value);
  };
  const handleChange = (event: ChangeEvent<HTMLInputElement>) => {
    const native = event.nativeEvent as InputEvent;
    if (native.isComposing || composing !== null) setComposing(event.target.value);
    else commit(event.target.value);
  };
  const handleCompositionEnd = (event: CompositionEvent<HTMLInputElement>) =>
    commit(event.currentTarget.value);

  useEffect(() => {
    if (!props.open) return;
    inputRef.current?.focus();
    inputRef.current?.select();
  }, [
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Each find shortcut bumps the request id, so an already-open bar refocuses and reselects its query.
    props.focusRequestId,
    props.open,
  ]);

  const hasQuery = props.query.trim().length > 0;
  const noResults = hasQuery && !props.status && props.matchCount === 0;
  let label = "";
  if (hasQuery) {
    label = props.counting ? "1/…" : formatThreadFindCount(props.activeIndex, props.matchCount);
  }
  if (props.status === "loading") label = t("composer.pastedTextSearching");
  if (props.status === "error") label = t("threadView.findFailed");
  const [storedAnnouncement, setAnnouncement] = useState<ThreadFindAnnouncement | null>(null);
  const announcement = nextThreadFindAnnouncement(storedAnnouncement, {
    navigationId: props.navigationId,
    text: label,
    settled: props.settled || props.status === "loading",
    provisional: props.status !== null,
  });
  if (announcement !== storedAnnouncement) setAnnouncement(announcement);

  if (!props.open) {
    if (composing !== null) setComposing(null);
    return null;
  }

  const navigationDisabled =
    props.matchCount === 0 || props.status === "loading" || props.counting === true;
  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
    if (event.key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      if (event.shiftKey) props.onPrevious();
      else props.onNext();
    }
  };

  return (
    <div
      ref={attach}
      data-thread-find-bar
      className="absolute top-3 right-3 z-40 w-[min(var(--thread-details-panel-width),calc(100%-1.5rem))] transition-opacity duration-150 ease-out starting:opacity-0 motion-reduce:transition-none"
    >
      <InputGroup
        variant="popover"
        size="lg"
        onContextMenu={(event) => event.stopPropagation()}
        role="search"
        aria-label={t("threadView.find")}
        aria-busy={props.status === "loading" || props.counting === true}
        className="w-full"
      >
        <InputGroupInput
          ref={inputRef}
          type="search"
          size="sm"
          className="min-w-0 flex-1"
          value={composing ?? props.query}
          aria-label={t("threadView.find")}
          placeholder={t("threadView.find")}
          maxLength={200}
          spellCheck={false}
          autoComplete="off"
          onChange={handleChange}
          onCompositionStart={(event) => setComposing(event.currentTarget.value)}
          onCompositionEnd={handleCompositionEnd}
          onKeyDown={handleKeyDown}
        />
        <InputGroupAddon align="inline-end" inset="pill">
          <span aria-live="polite" className="sr-only">
            {announcement.text}
          </span>
          <span
            aria-hidden
            data-thread-find-count=""
            className={cn(
              "min-w-10 shrink-0 whitespace-nowrap px-1 text-center text-xs tabular-nums",
              noResults ? "text-destructive" : "text-muted-foreground",
            )}
          >
            {label}
          </span>
          {props.status === "error" ? (
            <Button size="xs" variant="ghost" onClick={props.onRetry}>
              {t("status.action.retry")}
            </Button>
          ) : null}
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("browser.find.previous")}
            disabled={navigationDisabled}
            onClick={props.onPrevious}
          >
            <ChevronUpIcon />
          </Button>
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("browser.find.next")}
            disabled={navigationDisabled}
            onClick={props.onNext}
          >
            <ChevronDownIcon />
          </Button>
          {props.actions}
          <Button size="icon-xs" variant="ghost" aria-label={t("threadView.findClose")} onClick={props.onClose}>
            <XIcon />
          </Button>
        </InputGroupAddon>
      </InputGroup>
    </div>
  );
}
