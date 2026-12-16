import { summarizeCodexHooks } from "@goat2/client";
import type { CodexHookMetadata, CodexHooksStatus } from "@goat2/contracts-rs";
import { TriangleAlertIcon } from "~/components/solar";
import type { ComposerBannerStackItem } from "../components/chat/ComposerBannerStack";
import { Button } from "../components/ui/button";
import { webT } from "../i18n/index.ts";

export interface CodexHooksBannerInput {
  readonly threadId: string;
  readonly hooks: ReadonlyArray<CodexHookMetadata>;
  readonly status: CodexHooksStatus | null;
  readonly busy: boolean;
  readonly error: string | null;
  readonly onTrustAll: () => void;
  readonly onReview: () => void;
  readonly onDismiss: () => void;
}

function formatSourceParts(hooks: ReadonlyArray<CodexHookMetadata>): string {
  const counts = summarizeCodexHooks(hooks);
  const parts: string[] = [];
  if (counts.projects > 0) parts.push(webT("codexHooks.source.projectsCount", { count: String(counts.projects) }));
  if (counts.config > 0) parts.push(webT("codexHooks.source.configCount", { count: String(counts.config) }));
  if (counts.plugins > 0) parts.push(webT("codexHooks.source.pluginsCount", { count: String(counts.plugins) }));
  if (counts.other > 0) parts.push(webT("codexHooks.source.otherCount", { count: String(counts.other) }));
  return parts.join(", ");
}

export function codexHooksBannerItem(input: CodexHooksBannerInput): ComposerBannerStackItem | null {
  const { hooks } = input;
  if (hooks.length === 0) return null;

  const counts = summarizeCodexHooks(hooks);
  const parts = formatSourceParts(hooks);
  const title =
    counts.modifiedCount > 0 && counts.untrustedCount === 0
      ? webT("codexHooks.banner.titleModified")
      : webT("codexHooks.banner.title");
  const summary =
    hooks.length === 1
      ? webT("codexHooks.banner.descriptionSingle", { parts })
      : webT("codexHooks.banner.description", { count: String(hooks.length), parts });
  const notice =
    input.status === "conflict"
      ? webT("codexHooks.notice.conflict")
      : input.status === "overridden"
        ? webT("codexHooks.notice.overridden")
        : input.error;

  return {
    id: `codex-hooks:${input.threadId}:${hooks.length}:${input.status ?? "ok"}`,
    variant: "warning",
    priority: "urgent",
    icon: <TriangleAlertIcon />,
    title,
    description: (
      <>
        {summary}
        {notice ? (
          <>
            <br />
            <span role="alert">{notice}</span>
          </>
        ) : null}
      </>
    ),
    actions: (
      <>
        <Button
          size="xs"
          variant="default"
          disabled={input.busy}
          data-codex-hooks-banner-trust-all=""
          onClick={input.onTrustAll}
        >
          {input.busy
            ? webT("codexHooks.banner.trusting")
            : webT("codexHooks.banner.trustAll", { count: String(hooks.length) })}
        </Button>
        <Button
          size="xs"
          variant="ghost"
          disabled={input.busy}
          data-codex-hooks-banner-review=""
          onClick={input.onReview}
        >
          {webT("codexHooks.banner.review")}
        </Button>
        <Button
          size="xs"
          variant="ghost"
          disabled={input.busy}
          data-codex-hooks-banner-dismiss=""
          onClick={input.onDismiss}
        >
          {webT("codexHooks.banner.notNow")}
        </Button>
      </>
    ),
    ...(input.busy
      ? {}
      : {
          onDismiss: input.onDismiss,
          dismissLabel: webT("codexHooks.banner.dismiss"),
        }),
  };
}

export interface CodexHooksLoadFailedBannerInput {
  readonly threadId: string;
  readonly error: string;
  readonly busy: boolean;
  readonly onRetry: () => void;
}

/** Codex refused hooks for missing approval in this thread, but listing them failed: say so with Retry instead of
 * showing nothing (owner report 2026-12-16, a Windows machine whose hooks probe could not start). */
export function codexHooksLoadFailedBannerItem(input: CodexHooksLoadFailedBannerInput): ComposerBannerStackItem {
  return {
    id: `codex-hooks-load-failed:${input.threadId}`,
    variant: "warning",
    priority: "urgent",
    icon: <TriangleAlertIcon />,
    title: webT("codexHooks.banner.loadFailedTitle"),
    description: <span role="alert">{input.error}</span>,
    actions: (
      <Button
        size="xs"
        variant="default"
        disabled={input.busy}
        data-codex-hooks-banner-retry=""
        onClick={input.onRetry}
      >
        {webT("codexHooks.banner.retry")}
      </Button>
    ),
  };
}
