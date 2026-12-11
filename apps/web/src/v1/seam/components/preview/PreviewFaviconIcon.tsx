// Seam (P3-W tab frame, P3-B slice 1): replaces v1 apps/web/src/components/preview/PreviewFaviconIcon.tsx @916b5ccc1b2.
// FaviconImage is copied verbatim from v1 PreviewFaviconIcon.tsx:9-41 (pure: tries each source, then the fallback).
// PreviewFaviconIcon (the address bar's suggestion icon) keeps v1's markup and BrowserMockup fallback (:43-58); v1 looks
// the icon up in browserFaviconStore (favicons captured per project/host, synced over its server). GOAT 2 keeps captured
// favicons in the thread's Browser tab registry (seam/previewStateStore.ts), so the icon is the one captured for a tab
// of this thread on the same origin. docs/PROVENANCE.md bridge table.
import type { ScopedThreadRef } from "@goat2/contracts";
import { type ReactNode, useState } from "react";

import { BrowserMockup } from "../../../components/preview/BrowserMockup";
import { cn } from "../../../lib/utils";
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
