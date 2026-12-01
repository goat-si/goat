// Floating in-page Find bar mounted inside BrowserSurfaceSlot's overlay layer above the <webview>.
// Supports forward/backward stepping (Enter / Shift+Enter), match count display, and clean
// highlight dismissal on Escape, close button, tab switch, or unmount.
import type { DesktopPreviewFindResult } from "@goat/contracts";
import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { previewBridge } from "../../../components/preview/previewBridge";
import { ChevronDownIcon, ChevronUpIcon, SearchIcon, XIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import {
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

export function BrowserFindBar(props: BrowserFindBarProps) {
  const { runtimeTabId, open, focusNonce, onClose } = props;
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [query, setQuery] = useState("");
  const [result, setResult] = useState<DesktopPreviewFindResult | null>(null);

  // ratchet-allow react-effect-hooks -- subscribes to desktop or webview find-in-page match count updates while the find bar is open
  useEffect(() => {
    if (!open) return;
    return subscribeBrowserFindResult(previewBridge, runtimeTabId, (next) => {
      setResult(next);
    });
  }, [open, runtimeTabId]);

  // ratchet-allow react-effect-hooks -- focuses and selects the find input whenever Cmd+F opens or refocuses the find bar
  useEffect(() => {
    if (!open) return;
    const node = inputRef.current;
    if (!node) return;
    node.focus();
    node.select();
  }, [open, focusNonce]);

  // ratchet-allow react-effect-hooks -- clears page find highlights when the bar closes or unmounts
  useEffect(() => {
    if (!open) return;
    return () => {
      void stopBrowserFindInPage(previewBridge, runtimeTabId).catch(() => undefined);
    };
  }, [open, runtimeTabId]);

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

  const handleClose = () => {
    setResult(null);
    void stopBrowserFindInPage(previewBridge, runtimeTabId).catch(() => undefined);
    onClose();
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      handleClose();
      return;
    }
    if (event.key === "Enter") {
      if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
      event.preventDefault();
      step(!event.shiftKey);
    }
  };

  const hasQuery = query.length > 0;
  const countLabel =
    hasQuery && result !== null ? `${result.matches === 0 ? 0 : result.activeMatchOrdinal} / ${result.matches}` : null;

  return (
    <div
      role="search"
      aria-label="Find in page"
      data-browser-find-bar=""
      className="pointer-events-auto absolute top-2 right-3 z-45 flex items-center gap-1 rounded-lg border border-border/80 bg-background/95 px-2 py-1 text-foreground shadow-md backdrop-blur-sm"
    >
      <SearchIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
      <input
        ref={inputRef}
        type="text"
        value={query}
        onChange={(event) => handleQueryChange(event.target.value)}
        onKeyDown={handleKeyDown}
        placeholder="Find in page"
        aria-label="Find in page"
        data-browser-find-input=""
        className="h-6 w-44 min-w-0 bg-transparent text-xs text-foreground outline-none placeholder:text-muted-foreground"
      />
      {countLabel !== null ? (
        <span
          data-browser-find-count=""
          aria-live="polite"
          className="shrink-0 px-1 text-[11px] font-medium tabular-nums text-muted-foreground"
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
          aria-label="Previous match"
          onClick={() => step(false)}
        >
          <ChevronUpIcon className="size-3.5" />
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          disabled={!hasQuery}
          aria-label="Next match"
          onClick={() => step(true)}
        >
          <ChevronDownIcon className="size-3.5" />
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          aria-label="Close find bar"
          onClick={handleClose}
        >
          <XIcon className="size-3.5" />
        </Button>
      </div>
    </div>
  );
}
