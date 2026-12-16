import { Suspense, lazy, useState, type ReactNode } from "react";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import type { ComposerBannerStackItem } from "../components/chat/ComposerBannerStack";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { codexHooksBannerItem, codexHooksLoadFailedBannerItem } from "./codexHooksBannerItem.tsx";
import { signalCodexHooksRefresh, useCodexHooks } from "./store.ts";

const LazyCodexHookReviewModal = lazy(() => import("./CodexHookReviewModal.tsx"));

/** How many hook refusals for missing approval ("hook approval required", Codex 0.178) the thread shows: each new one
 * makes the banner list again, so a plugin that changed while GOAT runs is offered for review without a reload. */
export const codexHooksRefreshSignal = (lines: ReadonlyArray<LogLine>): string =>
  String(
    lines.filter(
      (line) => line.type === "item.completed" && "message" in line.item && /hook approval required/i.test(String(line.item.message)),
    ).length,
  );

export interface CodexHooksBannerHookInput {
  /** Changes when the thread shows another Codex hook refused for missing approval: the banner lists again. */
  readonly refreshSignal: string;
  readonly threadId: string;
  readonly card: ThreadCard;
  readonly resolvedProviderDriver: string | { readonly acpRegistry: { readonly agentId: string } } | null | undefined;
  readonly fenced: boolean;
  readonly hideCodexHooksBanner?: boolean | undefined;
}

export interface CodexHooksBannerHookResult {
  readonly bannerItem: ComposerBannerStackItem | null;
  readonly modal: ReactNode;
}

/**
 * Connects a Codex thread composer to the host's `codex_hooks` discovery & atomic approval flow.
 * Automatically suppresses itself for non-Codex threads, strict-MCP/hidden threads, fenced threads,
 * older hosts without `host_status.codexHooks`, or Codex instances with `bypassHookTrust === true`.
 */
export function useCodexHooksBanner(input: CodexHooksBannerHookInput): CodexHooksBannerHookResult {
  const client = useOptionalHostClient();
  const codexHooksSupported = useHostCapability(client, "codexHooks");
  const [modalOpen, setModalOpen] = useState(false);

  const isCodexDriver = input.resolvedProviderDriver === "codex";
  const enabled =
    isCodexDriver &&
    !input.fenced &&
    input.hideCodexHooksBanner !== true &&
    codexHooksSupported === true;

  const scope = enabled
    ? {
        instanceId: input.card.engine.providerInstanceId,
        threadId: input.card.id,
        machine: input.card.machine,
      }
    : null;

  const hooksState = useCodexHooks(client, scope, enabled);
  if (client && scope) signalCodexHooksRefresh(client, scope, input.refreshSignal);
  const result = hooksState.snapshot.result;
  const shouldShow =
    enabled &&
    result !== null &&
    result.status !== "unsupported" &&
    result.bypassHookTrust !== true &&
    hooksState.pendingBannerHooks.length > 0 &&
    !hooksState.isBannerDismissed;
  const loadError = enabled && input.refreshSignal !== "0" && result === null ? hooksState.snapshot.error : null;

  const bannerItem = shouldShow
    ? codexHooksBannerItem({
        threadId: input.threadId,
        hooks: hooksState.pendingBannerHooks,
        status: result.status,
        busy: hooksState.snapshot.busyAction !== null,
        error: hooksState.snapshot.error,
        onTrustAll: () => {
          void hooksState.trustAll(hooksState.pendingBannerHooks);
        },
        onReview: () => setModalOpen(true),
        onDismiss: () => hooksState.dismissBanner(),
      })
    : loadError
      ? codexHooksLoadFailedBannerItem(input.threadId, loadError, () => void hooksState.reload())
      : null;

  const modal =
    modalOpen && hooksState.pendingReviewHooks.length > 0 ? (
      <Suspense fallback={null}>
        <LazyCodexHookReviewModal
          open={modalOpen}
          hooks={hooksState.pendingReviewHooks}
          status={result?.status ?? null}
          busyAction={hooksState.snapshot.busyAction}
          error={hooksState.snapshot.error}
          onTrustAll={async (snapshotHooks) => {
            const updated = await hooksState.trustAll(snapshotHooks);
            if (updated?.status === "ok") setModalOpen(false);
          }}
          onTrustSelected={async (selectedIds) => {
            const updated = await hooksState.trustSelected(selectedIds);
            if (updated?.status === "ok" && selectedIds.size >= hooksState.pendingReviewHooks.length) {
              setModalOpen(false);
            }
          }}
          onClose={() => setModalOpen(false)}
        />
      </Suspense>
    ) : null;

  return { bannerItem, modal };
}
