// Reuse captured favicons only from tabs in this thread with the same page origin.
import type { ScopedThreadRef } from "@goat2/contracts";
import { type ReactNode, useState } from "react";

import { BrowserMockup } from "./BrowserMockup";
import { cn } from "../../lib/utils";
import { useGoat2ThreadBrowser } from "../../previewStateStore";

export function FaviconImage(props: {
  sources: ReadonlyArray<string | null | undefined>;
  fallback: ReactNode;
  className?: string | undefined;
}) {
  const sources = props.sources.filter((source): source is string => Boolean(source));
  return (
    <FaviconImageAttempt
      key={sources.join("\0")}
      sources={sources}
      fallback={props.fallback}
      className={props.className}
    />
  );
}

function FaviconImageAttempt(props: {
  sources: ReadonlyArray<string>;
  fallback: ReactNode;
  className?: string | undefined;
}) {
  const [failed, setFailed] = useState<ReadonlySet<string>>(() => new Set());
  const source = props.sources.find((candidate) => !failed.has(candidate));
  if (!source) return props.fallback;
  return (
    <img
      src={source}
      alt=""
      aria-hidden="true"
      draggable={false}
      className={props.className}
      onError={() => setFailed((current) => new Set(current).add(source))}
    />
  );
}

function originOf(url: string): string | null {
  try {
    return new URL(url).origin;
  } catch {
    return null;
  }
}

function useFaviconForThreadUrl(threadRef: ScopedThreadRef, url: string): string | null {
  const tabs = useGoat2ThreadBrowser(threadRef).tabs;
  const origin = originOf(url);
  if (origin === null) return null;
  for (const tab of Object.values(tabs)) {
    if (tab.favicon && originOf(tab.favicon.pageUrl) === origin) return tab.favicon.dataUrl;
  }
  return null;
}

export function PreviewFaviconIcon(props: {
  threadRef: ScopedThreadRef;
  url: string;
  className?: string | undefined;
}) {
  const source = useFaviconForThreadUrl(props.threadRef, props.url);
  const fallback = <BrowserMockup className={cn("size-7 shrink-0", props.className)} />;
  return (
    <FaviconImage
      sources={[source]}
      fallback={fallback}
      className={cn("size-7 shrink-0 rounded object-contain", props.className)}
    />
  );
}
