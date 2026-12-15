import { useRef, useState } from "react";
import { useDeadlinePassed } from "../../hooks/useDeadline.ts";
import { isProviderReadyForSelection, resolveCatalogFreshness } from "@goat2/client";
import { buildPersistenceControlCommand, persistenceEnabled, supportsPersistence, withPersistence } from "@goat2/client/persistence";
import type { ThreadCard } from "../../host/wire.ts";
import { useWebT } from "../../i18n/index.ts";
import type { Selection } from "../../providers/defaultSelection.ts";
import type { PersistenceChoice } from "../../providers/PersistenceToggle.tsx";
import { PersistenceComposerBanner, type PersistenceBannerAction } from "../../composer/PersistenceComposerBanner.tsx";
import type { ServerProviderEntry } from "../../providers/wire.ts";
import type { ThreadColumnRun } from "./threadColumnHelpers.ts";

interface PersistenceProps {
  card: ThreadCard | null;
  selection: Selection | null;
  provider: ServerProviderEntry | undefined;
  change: ((next: Selection) => void) | null;
  locked: boolean;
  running: boolean;
  activeRunId: string | null;
  stopping: boolean;
  goalPending: boolean;
  hasQueue: boolean;
  run: ThreadColumnRun;
  stop: () => void;
}

type Pending = { action: "pause" | "resume"; scope: string; deadline: number };

export function useThreadPersistence(props: PersistenceProps) {
  const { card, selection, provider, change, locked, running, activeRunId, stopping, goalPending, hasQueue, run, stop } = props;
  const t = useWebT();
  const enabled = persistenceEnabled(selection);
  const descriptors = provider?.probe.models.find((model) => model.slug === selection?.model)?.capabilities?.optionDescriptors;
  const supported = Boolean(provider && supportsPersistence(descriptors) && provider.probe.status === "ready" &&
    isProviderReadyForSelection(provider) && resolveCatalogFreshness(provider) === "live");
  const visible = card?.kind !== "bot" && selection !== null && supported;
  const goal = goalPending || (card?.goal != null &&
    !["paused", "blocked", "usage_limited", "budget_limited", "complete"].includes(card.goal.status));
  const paused = !running && card?.persistencePausedRunId;
  const scope = JSON.stringify([card?.machine?.nodeId, card?.id, card?.epoch, activeRunId, paused, enabled]);
  const [request, setRequest] = useState<Pending | null>(null);
  const inFlight = useRef<Pending | null>(null);
  if (request && request.scope !== scope) setRequest(null);
  const current = request?.scope === scope ? request : null;
  // The command can succeed before the host updates the card. Bound that wait even on a lost reply.
  const expired = useDeadlinePassed(current?.deadline ?? null);
  const pending = expired ? null : current;
  const disabled = locked || !change || running || stopping || Boolean(card?.activeRunId || card?.archivedAt) || goalPending ||
    card?.status === "running" || card?.status === "queued" || Boolean(pending);
  const choice: PersistenceChoice | undefined = visible ? {
    enabled, supported, disabled,
    toggle: () => {
      if (!disabled && selection && change) change(withPersistence(selection, descriptors, !enabled));
    },
  } : undefined;
  if (!visible || !enabled || !card || !persistenceEnabled(card.engine.modelSelection) || card.fenced) return { choice, status: null };

  const canControl = !locked && !goal && !pending && !stopping && !card.startHold &&
    !card.archivedAt && !card.handoffPending && Boolean(card.engineRef?.id);
  const canPause = canControl && running && activeRunId === card.activeRunId;
  const canResume = canControl && card.status === "idle" && !card.activeRunId && !hasQueue && !card.needsYou &&
    !card.openAsks && !card.openResends;
  const submit = async (action: "pause" | "resume", expectedRunId: string) => {
    if (inFlight.current?.scope === scope && inFlight.current.deadline > Date.now()) return;
    const next = { action, scope, deadline: Date.now() + 15_000 };
    inFlight.current = next;
    setRequest(next);
    try {
      const result = await run(buildPersistenceControlCommand({ threadId: card.id, action, expectedRunId, machine: card.machine }));
      if (!result.ok) {
        if (inFlight.current === next) inFlight.current = null;
        setRequest((r) => r === next ? null : r);
      }
    } catch {
      if (inFlight.current === next) inFlight.current = null;
      setRequest((r) => r === next ? { ...next, deadline: 0 } : r);
    }
  };

  const state = stopping ? t("composer.actions.stoppingTooltip")
    : pending ? (pending.action === "pause" ? t("thread.persistence.pausing") : t("thread.persistence.resuming"))
    : goal ? t("thread.persistence.goal")
    : card.needsYou ? t("thread.persistence.waiting")
    : running ? t("thread.persistence.running")
    : paused ? t("thread.persistence.paused")
    : card.latestRunOutcome === "stopped_by_person" ? t("agents.status.stopped")
    : card.latestRunOutcome === "completed" ? t("thread.persistence.completed")
    : t("thread.persistence.on");
  // Same eligibility as before; the buttons keep their slots while a request is pending, so the row does not jump.
  // Built without mutation: React Compiler refuses an array that is pushed callbacks reading the request ref.
  const pauseAction: PersistenceBannerAction | null = running && !goal && activeRunId
    ? { key: "pause", label: t("thread.persistence.pause"), disabled: !canPause, onClick: () => void submit("pause", activeRunId) } : null;
  const stopAction: PersistenceBannerAction | null = running
    ? { key: "stop", label: t("thread.persistence.stop"), disabled: stopping || locked, onClick: stop } : null;
  const resumeAction: PersistenceBannerAction | null = paused && !goal && !hasQueue
    ? { key: "resume", label: t("thread.persistence.resume"), disabled: !canResume, onClick: () => void submit("resume", paused) } : null;
  const status = (
    <PersistenceComposerBanner key={card.id} label={t("thread.persistence.mode")} state={state} paused={Boolean(paused)}
      alert={expired ? t("thread.persistence.unconfirmed") : null} actions={[pauseAction, stopAction, resumeAction]} />
  );
  return { choice, status };
}
