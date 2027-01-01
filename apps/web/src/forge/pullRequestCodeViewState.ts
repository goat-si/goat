import { useRef, useSyncExternalStore } from "react";
import type { CodeViewHandle } from "@pierre/diffs/react";
import type { DiffFoldOverride } from "../components/pullRequest/pullRequestDiff.logic";
import { useStableCallback } from "../hooks/useStableCallback";
import { useCodeViewScrollRestore } from "../components/diffs/useCodeViewScrollRestore";

export interface PullRequestCodeViewState {
  readonly ignoreWhitespace: boolean;
  readonly foldOverride: DiffFoldOverride;
  readonly foldChoices: ReadonlyMap<string, boolean>;
}

const DEFAULT_PR_CODE_VIEW_STATE: PullRequestCodeViewState = {
  ignoreWhitespace: false,
  foldOverride: null,
  foldChoices: new Map(),
};
const MAX_PR_CODE_VIEW_SCOPES = 64;
const prCodeViewStateByScope = new Map<string, PullRequestCodeViewState>();
const prCodeViewListeners = new Set<() => void>();

function subscribePrCodeViewState(listener: () => void): () => void {
  prCodeViewListeners.add(listener);
  return () => {
    prCodeViewListeners.delete(listener);
  };
}

export function readPrCodeViewState(scope: string): PullRequestCodeViewState {
  return prCodeViewStateByScope.get(scope) ?? DEFAULT_PR_CODE_VIEW_STATE;
}

export function updatePrCodeViewState(
  scope: string,
  updater: (current: PullRequestCodeViewState) => PullRequestCodeViewState,
): void {
  const current = readPrCodeViewState(scope);
  const next = updater(current);
  if (next === current) return;
  prCodeViewStateByScope.delete(scope);
  prCodeViewStateByScope.set(scope, next);
  while (prCodeViewStateByScope.size > MAX_PR_CODE_VIEW_SCOPES) {
    const oldest = prCodeViewStateByScope.keys().next().value;
    if (oldest === undefined) break;
    prCodeViewStateByScope.delete(oldest);
  }
  for (const listener of [...prCodeViewListeners]) listener();
}

export function usePullRequestCodeViewState(scope: string) {
  const viewState = useSyncExternalStore(
    subscribePrCodeViewState,
    () => readPrCodeViewState(scope),
    () => DEFAULT_PR_CODE_VIEW_STATE,
  );
  const setIgnoreWhitespace = (next: boolean) =>
    updatePrCodeViewState(scope, (current) =>
      current.ignoreWhitespace === next ? current : { ...current, ignoreWhitespace: next },
    );
  const setFoldOverride = (next: DiffFoldOverride) =>
    updatePrCodeViewState(scope, (current) =>
      current.foldOverride === next ? current : { ...current, foldOverride: next },
    );
  const setFoldChoices = (
    next:
      | ReadonlyMap<string, boolean>
      | ((choices: ReadonlyMap<string, boolean>) => ReadonlyMap<string, boolean>),
  ) =>
    updatePrCodeViewState(scope, (current) => {
      const resolved = typeof next === "function" ? next(current.foldChoices) : next;
      return resolved === current.foldChoices ? current : { ...current, foldChoices: resolved };
    });
  return {
    ...viewState,
    setIgnoreWhitespace,
    setFoldOverride,
    setFoldChoices,
  };
}

export function usePullRequestCodeViewerBindings<TAnnotation>(options: {
  readonly scope: string;
  readonly settled: boolean;
  readonly loadMore: (() => void) | null;
  readonly reveal: {
    readonly attach: (handle: CodeViewHandle<TAnnotation, undefined> | null) => void;
    readonly flush: () => void;
  };
}) {
  const scroll = useCodeViewScrollRestore(options.scope, options.settled, options.loadMore);
  const viewerHandleRef = useRef<CodeViewHandle<TAnnotation, undefined> | null>(null);
  const attachViewer = useStableCallback(
    (handle: CodeViewHandle<TAnnotation, undefined> | null) => {
      viewerHandleRef.current = handle;
      scroll.attach(handle);
      options.reveal.attach(handle);
    },
  );
  const handleCodeScroll = useStableCallback((scrollTop: number, source: object) => {
    const instance = viewerHandleRef.current?.getInstance();
    if (instance && instance.getHeight() === 0) return;
    scroll.onScroll(scrollTop, source);
  });
  const flushViewer = useStableCallback(() => {
    scroll.flush();
    options.reveal.flush();
  });
  return { scroll, attachViewer, handleCodeScroll, flushViewer };
}
