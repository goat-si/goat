// The recent deliveries of one webhook routine and the drawer that shows them.
import { useRef, useState } from "react";
import type { RoutinesCopy } from "./copy.ts";
import type { RoutinesMutationResult, WebhookDeliveriesListResult } from "./types.ts";
import type { WebhookDeliveryRecord } from "./webhookPresets.ts";

export function useWebhookDeliveries({
  routineId,
  copy,
  onListDeliveries,
  onGetDelivery,
  onReplayDelivery,
}: {
  readonly routineId: string;
  readonly copy: RoutinesCopy;
  readonly onListDeliveries?: ((id: string, limit?: number) => Promise<WebhookDeliveriesListResult>) | undefined;
  readonly onGetDelivery?:
    | ((id: string, deliveryId: string) => Promise<RoutinesMutationResult<WebhookDeliveryRecord>>)
    | undefined;
  readonly onReplayDelivery?:
    | ((id: string, deliveryId: string) => Promise<RoutinesMutationResult<WebhookDeliveryRecord>>)
    | undefined;
}) {
  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [deliveries, setDeliveries] = useState<readonly WebhookDeliveryRecord[]>([]);
  // A newer load, test event or replay makes an older load's answer stale.
  const sequenceRef = useRef(0);
  const justOpenedRef = useRef(false);
  const triggerRef = useRef<HTMLButtonElement | null>(null);

  const load = async () => {
    if (!onListDeliveries) {
      setError(copy.webhook.deliveriesError);
      return;
    }
    const sequence = ++sequenceRef.current;
    setLoading(true);
    setError(null);
    await (async () => {
      try {
        const result = await onListDeliveries(routineId, 20);
        if (sequence !== sequenceRef.current) return;
        if (result.ok) {
          setDeliveries(result.deliveries);
        } else {
          setError(result.message || copy.webhook.deliveriesError);
        }
      } catch {
        if (sequence !== sequenceRef.current) return;
        setError(copy.webhook.deliveriesError);
      }
    })().finally(() => {
      if (sequence === sequenceRef.current) {
        setLoading(false);
      }
    });
  };

  const record = (delivery: WebhookDeliveryRecord) => {
    sequenceRef.current += 1;
    setLoading(false);
    setDeliveries((prev) => [delivery, ...prev.filter((item) => item.deliveryId !== delivery.deliveryId)]);
  };

  const reloadIfOpen = () => {
    if (open && onListDeliveries) void load();
  };

  const toggle = () => {
    if (open) {
      setOpen(false);
      return;
    }
    justOpenedRef.current = true;
    setOpen(true);
    void load();
  };

  const close = () => {
    setOpen(false);
    triggerRef.current?.focus();
  };

  const focusOnOpen = (node: HTMLElement | null) => {
    if (node && justOpenedRef.current) {
      justOpenedRef.current = false;
      node.focus();
    }
  };

  const loadPayload = async (
    deliveryId: string,
  ): Promise<{ readonly ok: boolean; readonly hasPayload?: boolean; readonly message?: string }> => {
    if (!onGetDelivery) {
      return { ok: false, message: copy.webhook.deliveryLoadPayloadError };
    }
    const result = await onGetDelivery(routineId, deliveryId);
    if (!result.ok || !result.routine) {
      return { ok: false, message: result.ok ? copy.webhook.deliveryLoadPayloadError : result.message };
    }
    const detailed = result.routine;
    setDeliveries((prev) =>
      prev.map((item) => (item.deliveryId === detailed.deliveryId ? detailed : item)),
    );
    return { ok: true, hasPayload: detailed.payloadPreview !== null };
  };

  const replay = async (
    deliveryId: string,
  ): Promise<{ readonly ok: boolean; readonly message?: string }> => {
    if (!onReplayDelivery) {
      return { ok: false, message: copy.webhook.deliveryReplayError };
    }
    const result = await onReplayDelivery(routineId, deliveryId);
    if (result.ok) {
      const replayed = result.routine;
      if (replayed) {
        record(replayed);
        if (!replayed.ok || replayed.status === "failed" || replayed.status === "filtered") {
          return { ok: false, message: replayed.reason || copy.webhook.deliveryReplayError };
        }
      }
      return { ok: true, message: copy.webhook.deliveryReplaySuccess };
    }
    return { ok: false, message: result.message || copy.webhook.deliveryReplayError };
  };

  return {
    open,
    loading,
    error,
    deliveries,
    triggerRef,
    focusOnOpen,
    load,
    record,
    reloadIfOpen,
    toggle,
    close,
    replay,
    loadPayload,
  };
}
