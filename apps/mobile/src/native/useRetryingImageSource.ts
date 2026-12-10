import { useEffect, useLayoutEffect, useMemo, useRef } from "react";
import type { MarkdownImageOccurrence, MarkdownImageSource } from "react-native-enriched-markdown";
import type { MarkdownImageSourceResolver } from "./SelectableMarkdownText.types";

const TRANSIENT_RETRY_DELAYS_MS = [400, 1200] as const;

export class NonRetryableMarkdownImageError extends Error {
  readonly nonRetryable = true as const;
}

export class OfflineMarkdownImageError extends Error {
  readonly waitForReconnect = true as const;
}

function isNonRetryableError(error: unknown): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    "nonRetryable" in error &&
    (error as { nonRetryable?: unknown }).nonRetryable === true
  );
}

function isOfflineReconnectError(error: unknown): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    "waitForReconnect" in error &&
    (error as { waitForReconnect?: unknown }).waitForReconnect === true
  );
}

interface PendingImageRetry {
  readonly retry: () => void;
  readonly cancel: () => void;
}

/**
 * Enriched asks about each image once and reads `resolveImageSource` like an
 * event handler, so a failed image would keep its placeholder until remount.
 *
 * - Terminal errors (`NonRetryableMarkdownImageError`) settle `undefined` immediately.
 * - Offline/reconnecting errors (`OfflineMarkdownImageError`) wait until a new resolver
 *   replaces the current one (or settle `undefined` on unmount).
 * - Other transient errors retry with bounded backoff (`400ms`, `1200ms`) and immediately
 *   when `resolve` changes, settling `undefined` once retries are exhausted or on unmount.
 */
export function useRetryingImageSource(resolve: MarkdownImageSourceResolver | undefined) {
  const latestRef = useRef(resolve);
  const mountedRef = useRef(true);
  const pendingRef = useRef(new Set<PendingImageRetry>());

  useLayoutEffect(() => {
    latestRef.current = resolve;
    const pending = [...pendingRef.current];
    pendingRef.current.clear();
    for (const entry of pending) entry.retry();
  }, [resolve]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      const pending = [...pendingRef.current];
      pendingRef.current.clear();
      for (const entry of pending) entry.cancel();
    };
  }, []);

  const enabled = resolve !== undefined;
  return useMemo(() => {
    if (!enabled) return undefined;
    return (image: MarkdownImageOccurrence) =>
      new Promise<MarkdownImageSource | undefined>((settle) => {
        const request = { href: image.url, alt: image.altText || null, title: image.title || null };
        let settled = false;
        let transientAttempts = 0;
        let timer: ReturnType<typeof setTimeout> | null = null;

        const clearTimer = () => {
          if (timer !== null) {
            clearTimeout(timer);
            timer = null;
          }
        };

        const finish = (value: MarkdownImageSource | undefined) => {
          if (settled) return;
          settled = true;
          clearTimer();
          pendingRef.current.delete(entry);
          settle(value);
        };

        const entry: PendingImageRetry = {
          retry: () => {
            if (settled) return;
            clearTimer();
            transientAttempts = 0;
            attempt();
          },
          cancel: () => finish(undefined),
        };

        const attempt = () => {
          if (settled || !mountedRef.current) {
            finish(undefined);
            return;
          }
          const current = latestRef.current;
          if (!current) {
            finish(undefined);
            return;
          }
          Promise.resolve()
            .then(() => current(request))
            .then(
              (source) => finish(source ?? undefined),
              (error: unknown) => {
                if (settled || !mountedRef.current) {
                  finish(undefined);
                  return;
                }
                if (isNonRetryableError(error)) {
                  finish(undefined);
                  return;
                }
                if (latestRef.current !== current) {
                  transientAttempts = 0;
                  attempt();
                  return;
                }
                if (isOfflineReconnectError(error)) {
                  pendingRef.current.add(entry);
                  return;
                }
                const delay = TRANSIENT_RETRY_DELAYS_MS[transientAttempts];
                if (delay === undefined) {
                  finish(undefined);
                  return;
                }
                transientAttempts += 1;
                pendingRef.current.add(entry);
                timer = setTimeout(() => {
                  timer = null;
                  pendingRef.current.delete(entry);
                  attempt();
                }, delay);
              },
            );
        };
        attempt();
      });
  }, [enabled]);
}
