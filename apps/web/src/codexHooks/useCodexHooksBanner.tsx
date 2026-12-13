import { Suspense, lazy, useState, type ReactNode } from "react";
import type { ThreadCard } from "@goat2/contracts-rs";
import type { ComposerBannerStackItem } from "../components/chat/ComposerBannerStack";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { codexHooksBannerItem } from "./codexHooksBannerItem.tsx";
import { useCodexHooks } from "./store.ts";

const LazyCodexHookReviewModal = lazy(() => import("./CodexHookReviewModal.tsx"));

export interface CodexHooksBannerHookInput {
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
  const result = hooksState.snapshot.result;
  const shouldShow =
    enabled &&
    result !== null &&
    result.status !== "unsupported" &&
    result.bypassHookTrust !== true &&
    hooksState.pendingBannerHooks.length > 0 &&
    !hooksState.isBannerDismissed;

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
