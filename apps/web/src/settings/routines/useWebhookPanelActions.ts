// One webhook action runs at a time: they share a lock, a pending marker, and the panel's notice and error lines.
// Copying a credential is separate from the lock but reports in the same error line.
import { useRef, useState } from "react";
import type { RoutinesMutationResult } from "./types.ts";

export type WebhookAction = "rotate" | "replace" | "capture" | "test";
export type WebhookCopyTarget = "url" | "secret" | "bearer" | "draft-secret";

interface WebhookActionRun<T> {
  /** Checked once the lock is known to be free; false stops the action before it locks. */
  readonly validate?: () => boolean;
  readonly request: () => Promise<RoutinesMutationResult<T>>;
  readonly failureMessage: string;
  readonly keepNotice?: boolean;
  readonly onSuccess?: (value: T | undefined) => void;
}

export type WebhookPanelActions = Omit<ReturnType<typeof useWebhookPanelActions>, "attachPanel">;

async function copyTextToClipboard(value: string): Promise<boolean> {
  if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(value);
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

export function useWebhookPanelActions(copyFailedMessage: string) {
  const [pending, setPending] = useState<WebhookAction | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copiedTarget, setCopiedTarget] = useState<WebhookCopyTarget | null>(null);
  const [copyError, setCopyError] = useState<string | null>(null);
  const lockRef = useRef(false);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mountedRef = useRef(true);

  const run = async <T,>(
    action: WebhookAction,
    { validate, request, failureMessage, keepNotice = false, onSuccess }: WebhookActionRun<T>,
  ) => {
    if (lockRef.current) return;
    if (validate && !validate()) return;
    lockRef.current = true;
    setPending(action);
    setError(null);
    if (!keepNotice) setNotice(null);
    await (async () => {
      try {
        const result = await request();
        if (result.ok) {
          onSuccess?.(result.routine);
        } else {
          setError(result.message || failureMessage);
        }
      } catch {
        setError(failureMessage);
      }
    })().finally(() => {
      lockRef.current = false;
      setPending(null);
    });
  };

  const markCopied = (target: WebhookCopyTarget) => {
    setCopyError(null);
    setCopiedTarget(target);
    if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
    copyTimerRef.current = setTimeout(() => {
      copyTimerRef.current = null;
      setCopiedTarget((current) => (current === target ? null : current));
    }, 1800);
  };

  const copyValue = async (target: WebhookCopyTarget, value: string | null) => {
    if (!value) return;
    const ok = await copyTextToClipboard(value);
    if (!mountedRef.current) return;
    if (ok) {
      markCopied(target);
    } else {
      setCopyError(copyFailedMessage);
    }
  };

  /** Goes on the panel's root element: ends the copy timer with the panel. */
  const attachPanel = (node: HTMLDivElement | null) => {
    mountedRef.current = node !== null;
    return () => {
      mountedRef.current = false;
      if (copyTimerRef.current) {
        clearTimeout(copyTimerRef.current);
        copyTimerRef.current = null;
      }
    };
  };

  return {
    pending,
    notice,
    error: copyError ?? error,
    copiedTarget,
    run,
    setNotice,
    clearError: () => setError(null),
    copyValue,
    attachPanel,
  };
}
