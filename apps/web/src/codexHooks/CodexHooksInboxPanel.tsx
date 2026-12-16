// Decision Inbox detail for the Codex engine's hook trust notice (engine/hook_trust.rs): the hooks Codex skips until
// the person approves them, on this machine or another one (the detail header opens the thread). Approval goes through the same codex_hooks update as the
// composer banner and Settings (pinned to the hashes shown); the notice itself only takes "Not now", which closes it.
import { Suspense, lazy, useState } from "react";
import {
  codexHookSourceGroup,
  isCodexHooksApproval,
  type CodexHooksCommandScope,
} from "@goat2/client";
import type { CodexHookMetadata, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button";
import { ShieldIcon } from "../components/solar";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { decisionAge } from "../inbox/inboxModel";
import { useCodexHooks } from "./store.ts";

const LazyCodexHookReviewModal = lazy(() => import("./CodexHookReviewModal.tsx"));

const GROUP_LABEL_KEYS: Readonly<Record<ReturnType<typeof codexHookSourceGroup>, WebTranslationKey>> = {
  projects: "codexHooks.source.projects",
  config: "codexHooks.source.config",
  plugins: "codexHooks.source.plugins",
  other: "codexHooks.source.other",
};

export interface CodexHooksInboxTarget {
  readonly scope: CodexHooksCommandScope;
  /** The notice's own request id when it is known ("Not now" answers it), else null. */
  readonly requestId: string | null;
}

/** An open approval of the selected thread as the dock lists it (raw request kind, never narrowed). */
export interface CodexHooksInboxApproval {
  readonly requestId: string;
  readonly requestKind: string;
}

/** The thread's Codex driver the way the composer resolves it (card engine ref, else the instance id). */
function cardDriver(card: ThreadCard | undefined): string | null {
  if (!card) return null;
  const driver = card.engineRef?.driver;
  if (typeof driver === "string") return driver;
  return driver === undefined ? card.engine.providerInstanceId : null;
}

/**
 * The hook notice behind an Inbox approval, or null for any other approval. The request's own kind decides whenever
 * it is known (the thread's live requests or this machine's feed). Another machine's feed shortens its items to a
 * title, so a shortened Codex approval titled with the notice's summary counts only when the thread's live requests
 * hold exactly one open approval and it is the `codex-hooks` notice; otherwise it keeps the plain approval card.
 */
export function codexHooksInboxTarget(input: {
  readonly threadId: string;
  readonly machine: MachineRef | undefined;
  readonly card: ThreadCard | undefined;
  readonly requestId: string;
  readonly hostRequestKind: string | null | undefined;
  readonly liveApprovals: ReadonlyArray<CodexHooksInboxApproval>;
  readonly summary: string | null | undefined;
  readonly truncated: boolean;
}): CodexHooksInboxTarget | null {
  const own = input.liveApprovals.find((approval) => approval.requestId === input.requestId);
  const ownKind = own?.requestKind ?? input.hostRequestKind ?? null;
  let requestId: string | null;
  if (ownKind !== null) {
    if (!isCodexHooksApproval({ requestKind: ownKind })) return null;
    requestId = own?.requestId ?? (input.truncated ? null : input.requestId);
  } else {
    const summary = input.summary?.trim() ?? null;
    if (!input.truncated || !isCodexHooksApproval({ summary, driver: cardDriver(input.card) })) return null;
    // The shortened item names no request: it is the hook notice only when that notice is the thread's one open
    // approval. With any other approval open the association is ambiguous and the plain card stays.
    const [live, ...others] = input.liveApprovals;
    if (!live || others.length > 0 || !isCodexHooksApproval({ requestKind: live.requestKind })) return null;
    requestId = live.requestId;
  }
  const rawThreadId = input.card?.id ?? threadKeyParts(input.threadId)?.threadId ?? input.threadId;
  return {
    scope: {
      instanceId: input.card?.engine.providerInstanceId ?? "codex",
      threadId: rawThreadId,
      machine: input.machine ?? null,
    },
    requestId,
  };
}

function HookRow({ hook }: { readonly hook: CodexHookMetadata }) {
  const t = useWebT();
  const group = codexHookSourceGroup(hook.source);
  const source = hook.pluginId ?? t(GROUP_LABEL_KEYS[group]);
  return (
    <li data-codex-hooks-inbox-hook={hook.hookId} className="goat2-inbox-hook-row">
      <span className="goat2-inbox-hook-event">{hook.eventName}</span>
      <span className="goat2-inbox-hook-source">{source}</span>
      <span className="goat2-inbox-kind-pill" data-trust={hook.trustStatus}>
        {hook.trustStatus === "modified" ? t("codexHooks.status.modified") : t("codexHooks.status.untrusted")}
      </span>
    </li>
  );
}

export function CodexHooksInboxPanel({
  target,
  requestId,
  createdAt,
  nowMs,
  submitting,
  onDecline,
}: {
  readonly target: CodexHooksInboxTarget;
  readonly requestId: string;
  readonly createdAt: string;
  readonly nowMs: number;
  readonly submitting: boolean;
  readonly onDecline: () => void;
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const hooks = useCodexHooks(client, target.scope, client !== null);
  const [reviewOpen, setReviewOpen] = useState(false);
  const { snapshot, pendingReviewHooks } = hooks;
  const busy = snapshot.busyAction !== null || submitting;
  const loading = snapshot.result === null && snapshot.loadState !== "error";
  const failed = snapshot.result === null && snapshot.loadState === "error";

  return (
    <section data-inbox-approval-card={requestId} data-codex-hooks-inbox="" className="goat2-inbox-card">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span className="inline-flex size-6 shrink-0 items-center justify-center rounded-md border border-border bg-muted/40 text-foreground/80">
            <ShieldIcon className="size-3.5" aria-hidden />
          </span>
          <span className="text-sm font-semibold text-foreground">{t("inbox.approval.codexHooks")}</span>
        </div>
        <time dateTime={createdAt} className="text-xs text-muted-foreground tabular-nums">
          {decisionAge(createdAt, t, nowMs)}
        </time>
      </div>

      <p className="m-0 text-xs leading-relaxed text-muted-foreground">{t("codexHooks.inbox.description")}</p>

      {loading ? (
        <div role="status" aria-busy="true" className="flex flex-col gap-2">
          <span className="text-sm text-muted-foreground">{t("codexHooks.settings.loading")}</span>
          <span className="goat2-skeleton-bar h-3.5 w-4/5" aria-hidden="true" />
        </div>
      ) : failed ? (
        <div role="alert" data-codex-hooks-inbox-error="" className="flex flex-wrap items-center gap-2 text-xs text-destructive">
          <span>{snapshot.error ?? t("codexHooks.notice.loadFailed")}</span>
          <Button type="button" size="sm" variant="outline" onClick={() => void hooks.reload()}>
            {t("codexHooks.banner.retry")}
          </Button>
        </div>
      ) : pendingReviewHooks.length === 0 ? (
        <p data-codex-hooks-inbox-clear="" className="m-0 text-sm text-foreground/85">
          {t("codexHooks.inbox.allTrusted")}
        </p>
      ) : (
        <ul aria-label={t("codexHooks.inbox.listAria")} className="goat2-inbox-hook-list">
          {pendingReviewHooks.map((hook) => (
            <HookRow key={hook.hookId} hook={hook} />
          ))}
        </ul>
      )}

      {snapshot.result?.status === "conflict" ? (
        <p role="alert" className="m-0 text-xs text-destructive">{t("codexHooks.notice.conflict")}</p>
      ) : snapshot.result?.status === "overridden" ? (
        <p role="alert" className="m-0 text-xs text-destructive">{t("codexHooks.notice.overridden")}</p>
      ) : snapshot.result !== null && snapshot.error ? (
        <p role="alert" className="m-0 text-xs text-destructive">{snapshot.error}</p>
      ) : null}

      <div
        data-inbox-approval-actions=""
        className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-3"
      >
        <div className="flex flex-wrap items-center gap-2">
          {target.requestId !== null ? (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              data-codex-hooks-inbox-not-now=""
              disabled={busy}
              onClick={onDecline}
            >
              {t("codexHooks.banner.notNow")}
            </Button>
          ) : null}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            size="sm"
            variant="outline"
            data-codex-hooks-inbox-review=""
            disabled={busy || pendingReviewHooks.length === 0}
            onClick={() => setReviewOpen(true)}
          >
            {t("codexHooks.banner.review")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="default"
            data-codex-hooks-inbox-approve-all=""
            disabled={busy || pendingReviewHooks.length === 0}
            onClick={() => void hooks.trustAll(pendingReviewHooks)}
          >
            {snapshot.busyAction === "trust-all"
              ? t("codexHooks.banner.trusting")
              : t("codexHooks.inbox.approveAll", { count: String(pendingReviewHooks.length) })}
          </Button>
        </div>
      </div>

      {reviewOpen && pendingReviewHooks.length > 0 ? (
        <Suspense fallback={null}>
          <LazyCodexHookReviewModal
            open={reviewOpen}
            hooks={pendingReviewHooks}
            status={snapshot.result?.status ?? null}
            busyAction={snapshot.busyAction}
            error={snapshot.error}
            onTrustAll={async (shown) => {
              const updated = await hooks.trustAll(shown);
              if (updated?.status === "ok") setReviewOpen(false);
            }}
            onTrustSelected={async (selected) => {
              const updated = await hooks.trustSelected(selected);
              if (updated?.status === "ok" && selected.size >= pendingReviewHooks.length) setReviewOpen(false);
            }}
            onClose={() => setReviewOpen(false)}
          />
        </Suspense>
      ) : null}
    </section>
  );
}

