import type { RoutineEntry, RoutinesStorePort } from "./types.ts";
import { extractEventTypeFromJson } from "./webhookHostCodec.ts";
import {
  classifyWebhookDeliverySource,
  maskWebhookSecret,
  type WebhookCapturedSample,
  type WebhookDeliveryRecord,
} from "./webhookPresets.ts";

export interface TransientWebhookCredentials {
  readonly secret: string | null;
  readonly bearerToken: string | null;
  readonly secretPreview: string | null;
  readonly webhookUrl: string | null;
}

export function seedTransientCredentialsInMap(
  map: Map<string, TransientWebhookCredentials>,
  id: string,
  creds: TransientWebhookCredentials,
): void {
  if (creds.secret !== null || creds.bearerToken !== null) {
    map.set(id, creds);
  } else {
    map.delete(id);
  }
}

export function seedRoutineTransientCredentialsInMap(
  map: Map<string, TransientWebhookCredentials>,
  item: RoutineEntry,
): void {
  if (item.schedule.type !== "webhook") {
    map.delete(item.id);
    return;
  }
  const secret = item.schedule.secret ?? null;
  const bearerToken = item.schedule.bearerToken ?? null;
  const secretPreview =
    item.schedule.secretPreview ?? (secret ? maskWebhookSecret(secret) : null);
  seedTransientCredentialsInMap(map, item.id, {
    secret,
    bearerToken,
    secretPreview,
    webhookUrl: item.schedule.webhookUrl ?? null,
  });
}

export function reconcileWebhookRoutineState(
  item: RoutineEntry,
  credentialsMap: Map<string, TransientWebhookCredentials>,
  rotatingTaskIds: Set<string>,
  capturedSamplesMap: Map<string, WebhookCapturedSample>,
): RoutineEntry {
  if (item.schedule.type !== "webhook") {
    credentialsMap.delete(item.id);
    capturedSamplesMap.delete(item.id);
    return item;
  }

  let nextSchedule = item.schedule;
  if (nextSchedule.capturedSample) {
    capturedSamplesMap.set(item.id, nextSchedule.capturedSample);
  } else {
    const cachedSample = capturedSamplesMap.get(item.id);
    if (cachedSample) {
      nextSchedule = { ...nextSchedule, capturedSample: cachedSample };
    }
  }

  if (rotatingTaskIds.has(item.id)) {
    credentialsMap.delete(item.id);
    return {
      ...item,
      schedule: {
        ...nextSchedule,
        webhookUrl: null,
        secret: null,
        bearerToken: null,
      },
    };
  }

  const saved = credentialsMap.get(item.id);
  if (!saved) {
    return nextSchedule === item.schedule ? item : { ...item, schedule: nextSchedule };
  }

  // If the server now reports a different URL, secretPreview, plaintext secret, or bearerToken,
  // the cached one-time credentials belong to an older generation and must be cleared immediately
  // so obsolete secrets or bearers can never resurface on later masked responses.
  const urlChanged =
    saved.webhookUrl !== null &&
    nextSchedule.webhookUrl !== undefined &&
    nextSchedule.webhookUrl !== null &&
    nextSchedule.webhookUrl !== saved.webhookUrl;
  const previewChanged =
    saved.secretPreview !== null &&
    nextSchedule.secretPreview !== undefined &&
    nextSchedule.secretPreview !== null &&
    nextSchedule.secretPreview !== saved.secretPreview;
  const serverReplacedSecret =
    typeof nextSchedule.secret === "string" && nextSchedule.secret !== saved.secret;
  const serverReplacedBearer =
    typeof nextSchedule.bearerToken === "string" && nextSchedule.bearerToken !== saved.bearerToken;
  if (urlChanged || previewChanged || serverReplacedSecret || serverReplacedBearer) {
    credentialsMap.delete(item.id);
    return nextSchedule === item.schedule ? item : { ...item, schedule: nextSchedule };
  }

  return {
    ...item,
    schedule: {
      ...nextSchedule,
      ...(nextSchedule.secret == null && saved.secret !== null ? { secret: saved.secret } : {}),
      ...(nextSchedule.bearerToken == null && saved.bearerToken !== null
        ? { bearerToken: saved.bearerToken }
        : {}),
      ...(nextSchedule.secretPreview == null && saved.secretPreview !== null
        ? { secretPreview: saved.secretPreview }
        : {}),
    },
  };
}

export function reconcileWebhookRoutineList(
  items: readonly RoutineEntry[],
  credentialsMap: Map<string, TransientWebhookCredentials>,
  rotatingTaskIds: Set<string>,
  capturedSamplesMap: Map<string, WebhookCapturedSample>,
): readonly RoutineEntry[] {
  const activeIds = new Set(items.map((item) => item.id));
  for (const storedId of credentialsMap.keys()) {
    if (!activeIds.has(storedId)) credentialsMap.delete(storedId);
  }
  for (const storedId of capturedSamplesMap.keys()) {
    if (!activeIds.has(storedId)) capturedSamplesMap.delete(storedId);
  }
  if (
    credentialsMap.size === 0 &&
    rotatingTaskIds.size === 0 &&
    capturedSamplesMap.size === 0
  ) {
    return items;
  }
  return items.map((item) =>
    reconcileWebhookRoutineState(item, credentialsMap, rotatingTaskIds, capturedSamplesMap),
  );
}

export function capturedSampleFromDeliveryRecord(
  delivery: WebhookDeliveryRecord,
): WebhookCapturedSample {
  const source = delivery.source ?? classifyWebhookDeliverySource(delivery.deliveryId);
  return {
    receivedAt: delivery.receivedAt,
    verified: delivery.signatureVerified ?? (source === "external" ? delivery.ok : false),
    source,
    reason: delivery.reason,
    eventType: delivery.eventType ?? extractEventTypeFromJson(delivery.payloadPreview),
    headers: null,
    payload: delivery.payloadPreview ?? "",
  };
}

export interface FetchCapturedSampleOptions {
  readonly isCurrent: () => boolean;
  readonly resolveDeliveryDetail?: (deliveryId: string) => Promise<WebhookDeliveryRecord | null>;
}

/**
 * Fetches the newest `captured` delivery for `taskId`, hydrating its full request body via
 * W1-A's single-delivery detail query (`list_webhook_deliveries({ scheduledTaskId, deliveryId })`)
 * when list summaries omit the body.
 */
export async function fetchLatestCapturedSampleForTask(
  store: RoutinesStorePort,
  taskId: string,
  options?: FetchCapturedSampleOptions,
): Promise<{ readonly deliveryId: string; readonly sample: WebhookCapturedSample } | null> {
  if (!store.listWebhookDeliveries) return null;
  const listed = await store.listWebhookDeliveries(taskId, 20);
  if (!listed.ok || (options && !options.isCurrent())) return null;
  const captured = listed.deliveries.find((row) => row.status === "captured");
  if (!captured) return null;
  if (captured.payloadPreview === null) {
    const getDetail = store.getWebhookDelivery;
    const detailRecord = options?.resolveDeliveryDetail
      ? await options.resolveDeliveryDetail(captured.deliveryId)
      : getDetail
        ? await getDetail(taskId, captured.deliveryId).then((detail) =>
            detail.ok && detail.routine ? detail.routine : null,
          )
        : null;
    if (options && !options.isCurrent()) return null;
    if (detailRecord) {
      return {
        deliveryId: captured.deliveryId,
        sample: capturedSampleFromDeliveryRecord(detailRecord),
      };
    }
  }
  if (options && !options.isCurrent()) return null;
  return {
    deliveryId: captured.deliveryId,
    sample: capturedSampleFromDeliveryRecord(captured),
  };
}
