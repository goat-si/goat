import { useLatestRef } from "../lib/useLatest";
// Floating in-page Find bar mounted inside BrowserSurfaceSlot's overlay layer above the <webview>.
// Supports forward/backward stepping (Enter / Shift+Enter), localized match count display,
// automatic re-search when reopened with a retained query, Escape dismissal from any control,
// focus return to the <webview> on close, and clean highlight dismissal on close or unmount.
import type { DesktopPreviewFindResult } from "@goat2/contracts";
import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { useEscapeLayer } from "../cua/useEscapeLayer.ts";
import { useWebT } from "../i18n/index.ts";
import { escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { IME_COMMIT_ENTER_WINDOW_MS } from "../ui-state/imeForm.ts";
import { previewBridge } from "../components/preview/previewBridge";
import { ChevronDownIcon, ChevronUpIcon, SearchIcon, XIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import {
  focusBrowserWebview,
  runBrowserFindInPage,
  stopBrowserFindInPage,
  subscribeBrowserFindResult,
} from "./browserFindAdapter";

export interface BrowserFindBarProps {
  readonly runtimeTabId: string;
  readonly open: boolean;
  readonly focusNonce: number;
  readonly onClose: () => void;
}

const MAX_FIND_QUERY_LENGTH = 200;

export function BrowserFindBar(props: BrowserFindBarProps) {
  const { runtimeTabId, open, focusNonce, onClose } = props;
  const t = useWebT();
  const containerRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const compositionEndAtRef = useRef<number | null>(null);
  const [query, setQuery] = useState("");
  const queryRef = useLatestRef(query);
  const [result, setResult] = useState<DesktopPreviewFindResult | null>(null);

  const handleClose = () => {
    setResult(null);
    void stopBrowserFindInPage(previewBridge, runtimeTabId).catch(() => undefined);
    onClose();
    focusBrowserWebview(runtimeTabId);
  };

  useEscapeLayer({
    tier: "overlayPanel",
    enabled: open,
    claims: (event) => {
      if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return false;
      const container = containerRef.current;
      if (!container) return false;
      const target = event.target instanceof Node ? event.target : null;
      const inside =
        (target !== null && container.contains(target)) ||
        (typeof document !== "undefined" && document.activeElement !== null && container.contains(document.activeElement));
      return inside && !escapeOwnedAbove(event.target);
    },
    onEscape: () => {
      handleClose();
    },
  });

  // ratchet-allow react-effect-hooks -- subscribes to find-in-page match updates, restores search highlights when reopened with a retained query, and clears highlights on close/unmount
  useEffect(() => {
    if (!open) return;
    const unsubscribe = subscribeBrowserFindResult(previewBridge, runtimeTabId, (next) => {
      setResult(next);
    });
    if (queryRef.current.length > 0) {
      void runBrowserFindInPage(previewBridge, runtimeTabId, {
        text: queryRef.current,
        forward: true,
        newSession: true,
      }).catch(() => undefined);
    }
    return () => {
      unsubscribe();
      void stopBrowserFindInPage(previewBridge, runtimeTabId).catch(() => undefined);
    };
  }, [open, runtimeTabId]);

  // ratchet-allow react-effect-hooks -- focuses and selects the find input whenever Cmd+F opens or refocuses the find bar
  useEffect(() => {
    if (!open) return;
    const node = inputRef.current;
    if (!node) return;
    node.focus();
    node.select();
  }, [open, focusNonce]);

  if (!open) return null;

  const handleQueryChange = (nextQuery: string) => {
    setQuery(nextQuery);
    if (nextQuery.length === 0) {
      setResult(null);
      void stopBrowserFindInPage(previewBridge, runtimeTabId).catch(() => undefined);
      return;
    }
    void runBrowserFindInPage(previewBridge, runtimeTabId, {
      text: nextQuery,
      forward: true,
      newSession: true,
    }).catch(() => undefined);
  };

  const step = (forward: boolean) => {
    if (query.length === 0) return;
    void runBrowserFindInPage(previewBridge, runtimeTabId, {
      text: query,
      forward,
      newSession: false,
    }).catch(() => undefined);
  };

  const handleContainerKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented) return;
    if (isImeComposingEvent(event) || event.key === "Process" || event.nativeEvent?.key === "Process") return;
    if (event.key === "Escape") {
      if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
      if (escapeOwnedAbove(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      event.nativeEvent?.stopImmediatePropagation?.();
      handleClose();
    }
  };

  const handleInputKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.defaultPrevented) return;
    if (isImeComposingEvent(event) || event.key === "Process" || event.nativeEvent?.key === "Process") return;
    if (event.key === "Enter") {
      const endedAt = compositionEndAtRef.current;
      compositionEndAtRef.current = null;
      if (endedAt !== null && event.timeStamp - endedAt <= IME_COMMIT_ENTER_WINDOW_MS) {
        event.preventDefault();
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      step(!event.shiftKey);
    }
  };

  const hasQuery = query.length > 0;
  const countLabel =
    hasQuery && result !== null
      ? result.matches === 0
        ? t("browser.find.noMatches")
        : t("browser.find.matchCount", {
            current: result.activeMatchOrdinal,
            total: result.matches,
          })
      : null;

  const findLabel = t("browser.find.ariaLabel");
  const previousLabel = t("browser.find.previous");
  const nextLabel = t("browser.find.next");
  const closeLabel = t("browser.find.close");

  return (
    <div
      ref={containerRef}
      role="search"
      aria-label={findLabel}
      data-browser-find-bar=""
      onKeyDown={handleContainerKeyDown}
      className="pointer-events-auto absolute top-2 right-3 z-45 flex items-center gap-1 rounded-xl bg-popover px-2 py-1 text-popover-foreground shadow-md ring-1 ring-border"
    >
      <SearchIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
      <input
        ref={inputRef}
        type="text"
        maxLength={MAX_FIND_QUERY_LENGTH}
        value={query}
        onChange={(event) => handleQueryChange(event.target.value)}
        onCompositionEnd={(event) => {
          compositionEndAtRef.current = event.timeStamp;
        }}
        onKeyDown={handleInputKeyDown}
        placeholder={t("browser.find.placeholder")}
        aria-label={findLabel}
        data-browser-find-input=""
        className="h-6 w-44 min-w-0 rounded-lg bg-transparent px-1 text-[length:max(12px,0.75rem)] text-foreground outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring"
      />
      {countLabel !== null ? (
        <span
          data-browser-find-count=""
          aria-live="polite"
          className="shrink-0 px-1 text-[length:max(12px,0.75rem)] font-medium tabular-nums text-muted-foreground"
        >
          {countLabel}
        </span>
      ) : null}
      <div className="flex items-center gap-0.5 border-l border-border/60 pl-1">
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          disabled={!hasQuery}
          aria-label={previousLabel}
          title={previousLabel}
          onClick={() => step(false)}
        >
          <ChevronUpIcon className="size-3.5" />
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          disabled={!hasQuery}
          aria-label={nextLabel}
          title={nextLabel}
          onClick={() => step(true)}
        >
          <ChevronDownIcon className="size-3.5" />
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          aria-label={closeLabel}
          title={closeLabel}
          onClick={handleClose}
        >
          <XIcon className="size-3.5" />
        </Button>
      </div>
    </div>
  );
}
