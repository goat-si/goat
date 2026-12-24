// GOAT 2 browser load-failure recovery surface (v1 apps/web/src/components/preview/PreviewUnreachable.tsx +
// errorCodeMessages.ts + previewConstants.ts @ 916b5ccc1b2).
import { useState } from "react";
import { useWebT, webT, type WebTranslationKey } from "../i18n/index";
import "../i18n/groups/desktopSandbox.ts";
import { useLatestRef, useStableCallback } from "../lib/useLatest.ts";
import {
  classifyPreviewAutoRetry,
  resetPreviewAutoRetry,
  startPreviewAutoRetry,
  type PreviewAutoRetryKind,
} from "./previewAutoRetry.ts";

import { Button } from "../components/ui/button";

/** A page the person did not allow while the app runs without a sandbox (apps/desktop/src/preview/unsandboxedPageGate.ts). */
export const SANDBOX_OFF_ERROR = "ERR_GOAT_SANDBOX_OFF";

const PREVIEW_ERROR_CODE_MESSAGES: Readonly<Record<string, WebTranslationKey>> = Object.freeze({
  [SANDBOX_OFF_ERROR]: "desktop.sandbox.pageRefused",
  ERR_NAME_NOT_RESOLVED: "browser.unreachable.dns",
  ERR_NAME_RESOLUTION_FAILED: "browser.unreachable.dns",
  ERR_CONNECTION_REFUSED: "browser.unreachable.refused",
  ERR_CONNECTION_RESET: "browser.unreachable.reset",
  ERR_CONNECTION_CLOSED: "browser.unreachable.closed",
  ERR_CONNECTION_TIMED_OUT: "browser.unreachable.timeout",
  ERR_INTERNET_DISCONNECTED: "browser.unreachable.offline",
  ERR_TIMED_OUT: "browser.unreachable.timeout",
  ERR_CERT_AUTHORITY_INVALID: "browser.unreachable.certAuthority",
  ERR_CERT_COMMON_NAME_INVALID: "browser.unreachable.certHostname",
  ERR_CERT_DATE_INVALID: "browser.unreachable.certDate",
  ERR_TOO_MANY_REDIRECTS: "browser.unreachable.redirects",
});

export function describePreviewError(description: string): string {
  const friendly = PREVIEW_ERROR_CODE_MESSAGES[description];
  if (friendly) return webT(friendly);
  if (description.length > 0) return description;
  return webT("browser.unreachable.networkError");
}

const AUTO_RETRY_STATUS_KEYS: Readonly<Record<PreviewAutoRetryKind, WebTranslationKey>> = Object.freeze({
  online: "browser.unreachable.autoRetry.online",
  server: "browser.unreachable.autoRetry.server",
  host: "browser.unreachable.autoRetry.host",
});

export interface PreviewUnreachableAutoRetry {
  readonly scopeKey: string;
  readonly active: boolean;
  readonly loading: boolean;
}

interface PreviewUnreachableProps {
  readonly url: string;
  readonly code: number;
  readonly description: string;
  readonly onReload: () => void;
  readonly autoRetry?: PreviewUnreachableAutoRetry | undefined;
}

export function PreviewUnreachable({ url, code, description, onReload, autoRetry }: PreviewUnreachableProps) {
  const t = useWebT();
  const [showDetails, setShowDetails] = useState(false);
  const [exhaustedKey, setExhaustedKey] = useState<string | null>(null);
  const host = safeHost(url) ?? url;
  const friendly = describePreviewError(description);
  const errorLabel = description.length > 0 ? description : `ERR_${Math.abs(code) || "FAILED"}`;
  const recovery = classifyPreviewAutoRetry(description);
  const failureKey = `${url}|${code}|${recovery ?? description}`;
  const exhausted = exhaustedKey === failureKey;
  const autoRetryEnabled = Boolean(autoRetry?.active) && recovery !== null && !exhausted;
  const autoRetryRunKey = autoRetry ? `${autoRetry.scopeKey}|${failureKey}` : "";

  const onReloadRef = useLatestRef(onReload);
  const loadingRef = useLatestRef(autoRetry?.loading ?? false);
  const retryContextRef = useLatestRef({
    scopeKey: autoRetry?.scopeKey ?? "",
    failureKey,
    recovery,
  });

  const autoRetryRef = useStableCallback((node: HTMLSpanElement | null) => {
    if (!node) return;
    const current = retryContextRef.current;
    if (!current.scopeKey || current.recovery === null) return;
    return startPreviewAutoRetry({
      scopeKey: current.scopeKey,
      failureKey: current.failureKey,
      recovery: current.recovery,
      isLoading: () => loadingRef.current,
      onReload: () => onReloadRef.current(),
      onExhausted: () => setExhaustedKey(current.failureKey),
    });
  });

  const handleManualReload = () => {
    if (autoRetry) {
      resetPreviewAutoRetry(autoRetry.scopeKey);
    }
    setExhaustedKey(null);
    onReload();
  };

  return (
    <div
      data-preview-unreachable=""
      className="scrollbar-gutter-both relative flex h-full min-h-0 w-full overflow-y-auto bg-background"
    >
      <div className="mx-auto flex w-full max-w-xl flex-1 flex-col px-8 py-12 sm:py-16">
        <ErrorIcon className="mb-6 size-12 text-muted-foreground/70" />
        <h1 className="mb-3 text-2xl font-semibold leading-tight text-foreground">
          {t("browser.unreachable.title")}
        </h1>
        <p className="text-sm leading-relaxed text-muted-foreground">
          <span className="font-semibold text-foreground">{host}</span>: {friendly}.
        </p>

        {showDetails ? (
          <div className="mt-6 rounded-lg border border-border bg-muted/40 p-4 text-sm">
            <p className="mb-2 font-medium text-foreground">{t("browser.unreachable.try")}</p>
            <ul className="list-disc space-y-1 pl-5 text-muted-foreground">
              <li>{t("browser.unreachable.checkConnection")}</li>
              <li>{t("browser.unreachable.checkServer")}</li>
              <li>{t("browser.unreachable.checkProxy")}</li>
            </ul>
          </div>
        ) : null}

        <div className="mt-8 text-xs uppercase tracking-wide text-muted-foreground/70">
          {errorLabel}
        </div>

        {autoRetryEnabled && recovery !== null ? (
          <>
            <span key={autoRetryRunKey} ref={autoRetryRef} aria-hidden="true" hidden />
            <p
              data-preview-auto-retry-status={recovery}
              role="status"
              aria-live="polite"
              className="mt-3 text-xs text-muted-foreground"
            >
              {t(AUTO_RETRY_STATUS_KEYS[recovery])}
            </p>
          </>
        ) : null}

        <div className="mt-auto flex items-center gap-2 pt-8">
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => setShowDetails((value) => !value)}
          >
            {showDetails ? t("browser.unreachable.hideDetails") : t("threadPr.details")}
          </Button>
          <div className="flex-1" />
          <Button type="button" size="sm" onClick={handleManualReload}>
            {t("app.reload")}
          </Button>
        </div>
      </div>
    </div>
  );
}

function ErrorIcon({ className }: { readonly className?: string }) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 64 64"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.5"
      className={className}
    >
      <path d="M16 12 L48 12 L48 52 L16 52 Z" />
      <path d="M22 22 L42 22 M22 30 L36 30 M22 38 L40 38" strokeLinecap="round" />
      <path d="M52 8 L12 56" strokeLinecap="round" />
    </svg>
  );
}

function safeHost(url: string): string | null {
  try {
    return new URL(url).host;
  } catch {
    return null;
  }
}
