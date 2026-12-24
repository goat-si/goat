// Matched-geometry loading skeletons and safe wire-slug humanizer for Inbox surfaces (UX-STATE-01).
import { ChevronRightIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebT } from "../i18n/index.ts";
import "../motion/microMotion.css";

const SNAKE_SLUG_RE = /^[a-z0-9]+(?:_[a-z0-9]+)+$/;

/**
 * Formats wholly snake_case wire reason slugs (e.g. `policy_requires_approval`) into readable
 * sentence-case text while leaving natural agent/host prose untouched (running known host errors
 * through `localizeHostError`).
 */
export function humanizeInboxReason(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  if (SNAKE_SLUG_RE.test(trimmed)) {
    const words = trimmed.replaceAll("_", " ");
    return words.charAt(0).toUpperCase() + words.slice(1);
  }
  return localizeHostError(trimmed);
}

export function InboxDetailLoadingSkeleton() {
  const t = useWebT();
  return (
    <main aria-label={t("inbox.detailAria")} className="goat2-inbox-detail">
      <div
        role="status"
        aria-busy="true"
        data-inbox-detail-loading=""
        className="flex flex-1 flex-col"
      >
        <span className="sr-only">{t("inbox.loadingSr")}</span>
        <div className="goat2-inbox-detail-header" data-goat-skeleton-delay="" aria-hidden="true">
          <div className="goat2-inbox-detail-header-meta">
            {/* The header stands on --surface-page, where the usual bar fill would not show. */}
            <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar h-4 w-52 max-w-full" />
            <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar mt-1.5 h-3 w-36 max-w-full" />
          </div>
          <span style={{ backgroundColor: "var(--segment-track)" }} className="goat2-skeleton-bar h-7 w-24 shrink-0 rounded-md" />
        </div>
        <div className="goat2-inbox-detail-scroll" data-goat-skeleton-delay="" aria-hidden="true">
          <div className="goat2-inbox-detail-inner">
            <div className="goat2-inbox-card">
              <div className="flex items-center justify-between gap-2">
                <span className="goat2-skeleton-bar h-4 w-32" />
                <span className="goat2-skeleton-bar h-3 w-12" />
              </div>
              <div className="flex flex-col gap-2">
                <span className="goat2-skeleton-bar h-3.5 w-full" />
                <span className="goat2-skeleton-bar h-3.5 w-5/6" />
                <span className="goat2-skeleton-bar h-3.5 w-2/3" />
              </div>
              <div className="flex items-center justify-between border-t border-border/60 pt-3">
                <span className="goat2-skeleton-bar h-7 w-20 rounded-md" />
                <div className="flex items-center gap-2">
                  <span className="goat2-skeleton-bar h-7 w-20 rounded-md" />
                  <span className="goat2-skeleton-bar h-7 w-24 rounded-md" />
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </main>
  );
}

export function InboxInlineCardSkeleton({
  requestId,
  message,
  onOpenThread,
}: {
  readonly requestId: string;
  readonly message: string;
  readonly onOpenThread: () => void;
}) {
  const t = useWebT();
  return (
    <section
      data-inbox-question-card={requestId}
      className="goat2-inbox-card"
    >
      <div role="status" aria-busy="true" className="flex flex-col gap-3">
        <p className="m-0 text-sm text-muted-foreground">{message}</p>
        <div className="flex flex-col gap-2" data-goat-skeleton-delay="" aria-hidden="true">
          <span className="goat2-skeleton-bar h-3.5 w-full" />
          <span className="goat2-skeleton-bar h-3.5 w-4/5" />
        </div>
      </div>
      <div>
        <Button size="sm" variant="outline" onClick={onOpenThread}>
          {t("inbox.openThread")}
          <ChevronRightIcon className="size-3.5" aria-hidden />
        </Button>
      </div>
    </section>
  );
}
