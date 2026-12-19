import type { Dispatch, MutableRefObject, SetStateAction } from "react";
import type { RoutinesCopy } from "./copy.ts";
import type {
  RoutineEntry,
  RoutinesMutationResult,
  RoutinesStorePort,
  WebhookDeliveriesListResult,
} from "./types.ts";
import type { RoutinesLoadState } from "./useRoutinesController.ts";
import type { TransientWebhookCredentials } from "./webhookControllerState.ts";
import {
  maskWebhookSecret,
  type WebhookCapturedSample,
  type WebhookDeliveryRecord,
  type WebhookSecretRotateResult,
  type WebhookTestEventResult,
} from "./webhookPresets.ts";

export interface TaskMutationToken {
  readonly hadOtherInFlight: boolean;
  readonly startGen: number;
}

export interface WebhookControllerActionsContext {
  readonly activeStore: RoutinesStorePort;
  readonly copy: RoutinesCopy;
  readonly latestRoutinesRef: MutableRefObject<readonly RoutineEntry[]>;
  readonly rotationGenerationRef: MutableRefObject<Map<string, number>>;
  readonly rotatingTaskIdsRef: MutableRefObject<Set<string>>;
  readonly transientCredentialsRef: MutableRefObject<Map<string, TransientWebhookCredentials>>;
  readonly capturedSamplesRef: MutableRefObject<Map<string, WebhookCapturedSample>>;
  readonly isSameSession: (epoch: number) => boolean;
  readonly beginTaskMutation: (id: string) => TaskMutationToken;
  readonly endTaskMutation: (id: string, token: TaskMutationToken, epoch: number) => boolean;
  readonly seedTransientCredentials: (id: string, creds: TransientWebhookCredentials) => void;
  readonly reconcileRoutineCredentials: (item: RoutineEntry) => RoutineEntry;
  readonly runDedupedWebhookMutation: <T>(
    key: string,
    run: (epoch: number) => Promise<T>,
  ) => Promise<T>;
  readonly setLoadState: Dispatch<SetStateAction<RoutinesLoadState>>;
  readonly setStatusNotice: Dispatch<SetStateAction<string | null>>;
}

export function createWebhookControllerActions(ctx: WebhookControllerActionsContext) {
  const {
    activeStore,
    copy,
    latestRoutinesRef,
    rotationGenerationRef,
    rotatingTaskIdsRef,
    transientCredentialsRef,
    capturedSamplesRef,
    isSameSession,
    beginTaskMutation,
    endTaskMutation,
    seedTransientCredentials,
    reconcileRoutineCredentials,
    runDedupedWebhookMutation,
    setLoadState,
    setStatusNotice,
  } = ctx;

  const handleRotateWebhookSecret = async (
    id: string,
  ): Promise<RoutinesMutationResult<WebhookSecretRotateResult>> => {
    if (!activeStore.rotateWebhookSecret) {
      return { ok: false, message: copy.webhook.rotateTokenError, code: "unavailable" };
    }
    const rotate = activeStore.rotateWebhookSecret;
    return runDedupedWebhookMutation(`rotate:${id}`, async (epoch) => {
      const rotateGen = (rotationGenerationRef.current.get(id) ?? 0) + 1;
      rotationGenerationRef.current.set(id, rotateGen);
      rotatingTaskIdsRef.current.add(id);
      const taskMutation = beginTaskMutation(id);
      const beforeItem = latestRoutinesRef.current.find((item) => item.id === id);
      const previousUrl =
        beforeItem?.schedule.type === "webhook" ? (beforeItem.schedule.webhookUrl ?? null) : null;
      // Invalidate any prior one-time copyable credentials and path-token URL while rotation is in flight.
      transientCredentialsRef.current.delete(id);
      setStatusNotice(null);
      setLoadState((prev) => {
        if (prev.kind !== "ready") return prev;
        return {
          ...prev,
          routines: prev.routines.map((item) => {
            if (item.id !== id || item.schedule.type !== "webhook") return item;
            return {
              ...item,
              schedule: {
                ...item.schedule,
                webhookUrl: null,
                secret: null,
                bearerToken: null,
              },
            };
          }),
        };
      });
      const restoreUrlOnFailure = () => {
        if (previousUrl !== null) {
          setLoadState((prev) => {
            if (prev.kind !== "ready") return prev;
            return {
              ...prev,
              routines: prev.routines.map((item) => {
                if (item.id !== id || item.schedule.type !== "webhook") return item;
                if (item.schedule.webhookUrl !== null && item.schedule.webhookUrl !== undefined) {
                  return item;
                }
                return {
                  ...item,
                  schedule: {
                    ...item.schedule,
                    webhookUrl: previousUrl,
                  },
                };
              }),
            };
          });
        }
      };
      let result: RoutinesMutationResult<WebhookSecretRotateResult>;
      try {
        result = await rotate(id);
      } catch (error) {
        endTaskMutation(id, taskMutation, epoch);
        if (isSameSession(epoch) && rotationGenerationRef.current.get(id) === rotateGen) {
          rotatingTaskIdsRef.current.delete(id);
          rotationGenerationRef.current.set(id, rotateGen + 1);
          restoreUrlOnFailure();
        }
        throw error;
      }
      endTaskMutation(id, taskMutation, epoch);
      if (!isSameSession(epoch) || rotationGenerationRef.current.get(id) !== rotateGen) {
        return result;
      }
      rotatingTaskIdsRef.current.delete(id);
      rotationGenerationRef.current.set(id, rotateGen + 1);
      if (result.ok && result.routine) {
        const rotated = result.routine;
        const nextSecret = rotated.secret ?? null;
        const nextBearerToken = rotated.bearerToken ?? null;
        const nextPreview =
          rotated.secretPreview ?? (nextSecret ? maskWebhookSecret(nextSecret) : null);
        const nextUrl = rotated.webhookUrl ?? previousUrl;
        seedTransientCredentials(id, {
          secret: nextSecret,
          bearerToken: nextBearerToken,
          secretPreview: nextPreview,
          webhookUrl: nextUrl,
        });
        setLoadState((prev) => {
          if (prev.kind !== "ready") return prev;
          return {
            ...prev,
            routines: prev.routines.map((item) => {
              if (item.id !== id || item.schedule.type !== "webhook") return item;
              return {
                ...item,
                schedule: {
                  ...item.schedule,
                  ...(nextUrl !== null ? { webhookUrl: nextUrl } : {}),
                  secret: nextSecret,
                  secretPreview: nextPreview,
                  bearerToken: nextBearerToken,
                },
              };
            }),
          };
        });
        setStatusNotice(copy.webhook.rotateTokenSuccessNotice);
      } else {
        restoreUrlOnFailure();
      }
      return result;
    });
  };

  const handleReplaceWebhookSigningSecret = async (
    id: string,
    secret: string,
  ): Promise<RoutinesMutationResult<RoutineEntry>> => {
    if (!activeStore.replaceWebhookSigningSecret) {
      return { ok: false, message: copy.webhook.replaceSecretError, code: "unavailable" };
    }
    const existing = latestRoutinesRef.current.find((item) => item.id === id);
    if (!existing || existing.schedule.type !== "webhook") {
      return { ok: false, message: copy.webhook.replaceSecretError, code: "invalid_request" };
    }
    const existingSchedule = existing.schedule;
    const replaceSecret = activeStore.replaceWebhookSigningSecret;
    return runDedupedWebhookMutation(`replace-secret:${id}`, async (epoch) => {
      const rotateGen = (rotationGenerationRef.current.get(id) ?? 0) + 1;
      rotationGenerationRef.current.set(id, rotateGen);
      const taskMutation = beginTaskMutation(id);
      transientCredentialsRef.current.delete(id);
      let result: RoutinesMutationResult<RoutineEntry>;
      try {
        result = await replaceSecret(id, secret, existingSchedule);
      } catch (error) {
        endTaskMutation(id, taskMutation, epoch);
        if (isSameSession(epoch) && rotationGenerationRef.current.get(id) === rotateGen) {
          rotationGenerationRef.current.set(id, rotateGen + 1);
        }
        throw error;
      }
      const overlapped = endTaskMutation(id, taskMutation, epoch);
      if (!isSameSession(epoch) || rotationGenerationRef.current.get(id) !== rotateGen) {
        return result;
      }
      rotationGenerationRef.current.set(id, rotateGen + 1);
      if (result.ok) {
        const reconciled =
          !overlapped && result.routine ? reconcileRoutineCredentials(result.routine) : null;
        setLoadState((prev) => {
          if (prev.kind !== "ready") return prev;
          return {
            ...prev,
            routines: prev.routines.map((item) => {
              if (item.id !== id) return item;
              if (reconciled) return reconciled;
              if (item.schedule.type !== "webhook") return item;
              return {
                ...item,
                schedule: {
                  ...item.schedule,
                  signatureSet: true,
                  secret: null,
                  secretPreview: null,
                },
              };
            }),
          };
        });
        setStatusNotice(copy.webhook.replaceSecretSuccessNotice);
      }
      return result;
    });
  };

  const handleToggleCaptureMode = async (
    id: string,
    captureMode: boolean,
  ): Promise<RoutinesMutationResult<RoutineEntry>> => {
    if (!activeStore.setWebhookCaptureMode) {
      return { ok: false, message: copy.webhook.captureModeError, code: "unavailable" };
    }
    const existing = latestRoutinesRef.current.find((item) => item.id === id);
    const existingSchedule =
      existing?.schedule.type === "webhook" ? existing.schedule : undefined;
    const setCapture = activeStore.setWebhookCaptureMode;
    return runDedupedWebhookMutation(`capture:${id}`, async (epoch) => {
      const startRotateGen = rotationGenerationRef.current.get(id) ?? 0;
      const startedDuringRotation = rotatingTaskIdsRef.current.has(id);
      const taskMutation = beginTaskMutation(id);
      let result: RoutinesMutationResult<RoutineEntry>;
      try {
        result = await setCapture(id, captureMode, existingSchedule);
      } catch (error) {
        endTaskMutation(id, taskMutation, epoch);
        throw error;
      }
      const overlapped = endTaskMutation(id, taskMutation, epoch);
      if (!isSameSession(epoch)) return result;
      if (result.ok) {
        const rotationAdvanced =
          startedDuringRotation || (rotationGenerationRef.current.get(id) ?? 0) !== startRotateGen;
        const confirmedCaptureMode =
          result.routine?.schedule.type === "webhook"
            ? (result.routine.schedule.captureMode ?? captureMode)
            : captureMode;
        const reconciled =
          !overlapped && !rotationAdvanced && result.routine
            ? reconcileRoutineCredentials(result.routine)
            : null;
        setLoadState((prev) => {
          if (prev.kind !== "ready") return prev;
          return {
            ...prev,
            routines: prev.routines.map((item) => {
              if (item.id !== id) return item;
              if (reconciled) return reconciled;
              if (item.schedule.type !== "webhook") return item;
              return {
                ...item,
                schedule: {
                  ...item.schedule,
                  captureMode: confirmedCaptureMode,
                },
              };
            }),
          };
        });
      }
      return result;
    });
  };

  const handleSendWebhookTestEvent = async (
    id: string,
  ): Promise<RoutinesMutationResult<WebhookTestEventResult>> => {
    if (!activeStore.sendWebhookTestEvent) {
      return { ok: false, message: copy.webhook.testEventError, code: "unavailable" };
    }
    const sendTest = activeStore.sendWebhookTestEvent;
    return runDedupedWebhookMutation(`test:${id}`, async (epoch) => {
      const taskMutation = beginTaskMutation(id);
      let result: RoutinesMutationResult<WebhookTestEventResult>;
      try {
        result = await sendTest(id);
      } catch (error) {
        endTaskMutation(id, taskMutation, epoch);
        throw error;
      }
      endTaskMutation(id, taskMutation, epoch);
      if (!isSameSession(epoch)) return result;
      if (result.ok && result.routine) {
        const capturedSample = result.routine.capturedSample;
        if (capturedSample) {
          capturedSamplesRef.current.set(id, capturedSample);
          setLoadState((prev) => {
            if (prev.kind !== "ready") return prev;
            return {
              ...prev,
              routines: prev.routines.map((item) => {
                if (item.id !== id || item.schedule.type !== "webhook") return item;
                return {
                  ...item,
                  schedule: {
                    ...item.schedule,
                    capturedSample,
                  },
                };
              }),
            };
          });
        }
        const delivery = result.routine.delivery;
        const isOwnerTest =
          delivery !== null &&
          ((delivery.source !== undefined && delivery.source !== "external") ||
            delivery.signatureVerified === false);
        setStatusNotice(
          result.routine.message ??
            (isOwnerTest ? copy.webhook.testEventOwnerSuccess : copy.webhook.testEventSuccess),
        );
      }
      return result;
    });
  };

  const handleListWebhookDeliveries = async (
    id: string,
    limit = 20,
  ): Promise<WebhookDeliveriesListResult> => {
    if (!activeStore.listWebhookDeliveries) {
      return { ok: false, message: copy.webhook.deliveriesError, code: "unavailable" };
    }
    return activeStore.listWebhookDeliveries(id, limit);
  };

  const handleGetWebhookDelivery = async (
    id: string,
    deliveryId: string,
  ): Promise<RoutinesMutationResult<WebhookDeliveryRecord>> => {
    if (!activeStore.getWebhookDelivery) {
      return { ok: false, message: copy.webhook.deliveryLoadPayloadError, code: "unavailable" };
    }
    return activeStore.getWebhookDelivery(id, deliveryId);
  };

  const handleReplayWebhookDelivery = async (
    id: string,
    deliveryId: string,
  ): Promise<RoutinesMutationResult<WebhookDeliveryRecord>> => {
    if (!activeStore.replayWebhookDelivery) {
      return { ok: false, message: copy.webhook.deliveryReplayError, code: "unavailable" };
    }
    const replay = activeStore.replayWebhookDelivery;
    return runDedupedWebhookMutation(`replay:${id}:${deliveryId}`, () => replay(id, deliveryId));
  };

  return {
    handleRotateWebhookSecret,
    handleReplaceWebhookSigningSecret,
    handleToggleCaptureMode,
    handleSendWebhookTestEvent,
    handleListWebhookDeliveries,
    handleGetWebhookDelivery,
    handleReplayWebhookDelivery,
  };
}
