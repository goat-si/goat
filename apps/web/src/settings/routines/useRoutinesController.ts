import { useEffect, useRef, useState } from "react";
import { visibleInterval } from "../../lib/visibleInterval.ts";
import { useLatestRef } from "../../lib/useLatest.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { useWebLocale, webT } from "../../i18n/index.ts";
import { getRoutinesCopy } from "./copy.ts";
import { createHostRoutinesStore } from "./hostAdapter.ts";
import type { RoutineStarterTemplate } from "./starterTemplates.ts";
import {
  filterRoutines,
  summarizeRoutines,
  type CreateRoutineInput,
  type RoutineComputerStatus,
  type RoutineEntry,
  type RoutinesListResult,
  type RoutinesMutationResult,
  type RoutinesStorePort,
  type RoutineStatusFilter,
  type RoutineSummaryCounts,
  type UpdateRoutineInput,
  type WebhookDeliveriesListResult,
} from "./types.ts";
import {
  type WebhookCapturedSample,
  type WebhookDeliveryRecord,
  type WebhookSecretRotateResult,
  type WebhookTestEventResult,
} from "./webhookPresets.ts";
import { keptPlace, readKept, useKeptText } from "../../ui-state/keptText.ts";
import { routineFormPlace } from "./routineFormPlace.ts";
import { createWebhookControllerActions } from "./webhookControllerActions.ts";
import {
  fetchLatestCapturedSampleForTask,
  reconcileWebhookRoutineList,
  reconcileWebhookRoutineState,
  seedRoutineTransientCredentialsInMap,
  seedTransientCredentialsInMap,
  type TransientWebhookCredentials,
} from "./webhookControllerState.ts";

/** How often an open Routines page lists its routines again while one shows Running (#5704): the host sends no
 * routine frame, so a run that ends is seen only by asking. */
export const ROUTINE_RUNNING_REFRESH_MS = 5_000;

export type RoutinesLoadState =
  | { readonly kind: "loading" }
  | { readonly kind: "ready"; readonly routines: readonly RoutineEntry[]; readonly timeZone?: string | null; readonly computers?: readonly RoutineComputerStatus[] }
  | { readonly kind: "disconnected"; readonly message?: string }
  | { readonly kind: "unavailable"; readonly message?: string }
  | { readonly kind: "error"; readonly message?: string };

export interface UseRoutinesControllerOptions {
  readonly store?: RoutinesStorePort;
  readonly draftBotThreadId?: string | null;
  readonly onDraftDone?: () => void;
  /** When true (top-level RoutinesMode), creating a routine selects it in the sidebar/detail view. */
  readonly selectOnCreate?: boolean;
}

export interface RoutinesController {
  readonly loadState: RoutinesLoadState;
  readonly routines: readonly RoutineEntry[];
  readonly filteredRoutines: readonly RoutineEntry[];
  readonly summary: RoutineSummaryCounts;
  readonly statusFilter: RoutineStatusFilter;
  readonly searchQuery: string;
  readonly selectedRoutineId: string | null;
  readonly selectedRoutine: RoutineEntry | null;
  readonly createOpen: boolean;
  readonly selectedTemplate: RoutineStarterTemplate | null;
  readonly canCreate: boolean;
  readonly statusNotice: string | null;
  readonly setStatusFilter: (next: RoutineStatusFilter) => void;
  readonly setSearchQuery: (next: string) => void;
  readonly selectRoutine: (id: string | null) => void;
  readonly openCreate: () => void;
  readonly openCreateWithTemplate: (template: RoutineStarterTemplate) => void;
  readonly closeCreate: () => void;
  readonly toggleCreate: () => void;
  readonly clearFilters: () => void;
  readonly retry: () => void;
  readonly setStatusNotice: (next: string | null) => void;
  readonly handleCreateRoutine: (input: CreateRoutineInput) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly handleChangeBot: (id: string, input: UpdateRoutineInput) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly handleToggleEnabled: (id: string, enabled: boolean) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly handleRunNow: (id: string) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly handleDelete: (id: string) => Promise<RoutinesMutationResult>;
  readonly handleRotateWebhookSecret: (
    id: string,
  ) => Promise<RoutinesMutationResult<WebhookSecretRotateResult>>;
  readonly handleReplaceWebhookSigningSecret: (
    id: string,
    secret: string,
  ) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly handleToggleCaptureMode: (
    id: string,
    captureMode: boolean,
  ) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly handleTestGateScript: NonNullable<RoutinesStorePort["testGateScript"]>;
  readonly handleSendWebhookTestEvent: (
    id: string,
  ) => Promise<RoutinesMutationResult<WebhookTestEventResult>>;
  readonly handleListWebhookDeliveries: (
    id: string,
    limit?: number,
  ) => Promise<WebhookDeliveriesListResult>;
  readonly handleGetWebhookDelivery: (
    id: string,
    deliveryId: string,
  ) => Promise<RoutinesMutationResult<WebhookDeliveryRecord>>;
  readonly handleReplayWebhookDelivery: (
    id: string,
    deliveryId: string,
  ) => Promise<RoutinesMutationResult<WebhookDeliveryRecord>>;
}

export function useRoutinesController({
  store,
  draftBotThreadId = null,
  onDraftDone,
  selectOnCreate = false,
}: UseRoutinesControllerOptions = {}): RoutinesController {
  const locale = useWebLocale();
  const copy = getRoutinesCopy(locale);
  const hostClient = useOptionalHostClient();

  const [loadState, setLoadState] = useState<RoutinesLoadState>({ kind: "loading" });
  const [reloadNonce, setReloadNonce] = useState(0);
  const [statusFilter, setStatusFilterState] = useState<RoutineStatusFilter>("active");
  const [searchQuery, setSearchQueryState] = useState("");
  const [selectedRoutineId, setSelectedRoutineId] = useState<string | null>(null);
  // The form that was open when the page was left: with something in it, it is open again on return.
  const [leftForm, setLeftForm] = useKeptText<{ readonly template: RoutineStarterTemplate | null }>(keptPlace("open-routine-form"));
  const [reopen] = useState(() => draftBotThreadId === null && leftForm !== undefined && readKept(hostClient, routineFormPlace(null, leftForm.template?.id ?? null)) !== undefined);
  const [createOpen, setCreateOpen] = useState(draftBotThreadId !== null || reopen);
  const [selectedTemplate, setSelectedTemplate] = useState<RoutineStarterTemplate | null>(reopen ? leftForm?.template ?? null : null);
  const [statusNotice, setStatusNotice] = useState<string | null>(null);

  // The draft's bot can resolve after mount (reload restores Routines before bots load): open the form bound to it.
  const [seenDraft, setSeenDraft] = useState(draftBotThreadId);
  if (seenDraft !== draftBotThreadId) {
    setSeenDraft(draftBotThreadId);
    if (draftBotThreadId !== null) {
      setSelectedTemplate(null);
      setCreateOpen(true);
    }
  }

  const closeCreate = () => {
    setCreateOpen(false);
    setSelectedTemplate(null);
    setLeftForm(undefined);
    if (draftBotThreadId !== null) onDraftDone?.();
  };

  const openCreate = () => {
    setStatusNotice(null);
    setSelectedTemplate(null);
    setCreateOpen(true);
    setLeftForm({ template: null });
  };

  const openCreateWithTemplate = (template: RoutineStarterTemplate) => {
    setStatusNotice(null);
    setSelectedTemplate(template);
    setCreateOpen(true);
    setLeftForm({ template });
  };

  const toggleCreate = () => {
    setStatusNotice(null);
    if (createOpen) closeCreate();
    else openCreate();
  };

  const activeStore = store ?? createHostRoutinesStore(hostClient);
  const latestStoreRef = useLatestRef(store);
  const latestHostClientRef = useLatestRef(hostClient);
  const latestRoutinesRef = useLatestRef(loadState.kind === "ready" ? loadState.routines : []);
  // Monotonic store/session epoch bumped on every store/hostClient/reloadNonce change and cleanup so
  // in-flight mutations from a previous store can never mutate the newly active store's state or cache.
  const storeEpochRef = useRef(0);
  // Per-task monotonic rotation generation bumped when starting a new rotation so obsolete rotation
  // or pre-rotation mutation replies cannot overwrite newer credentials.
  const rotationGenerationRef = useRef<Map<string, number>>(new Map());
  // Tasks currently undergoing a secret rotation; while present, periodic polls strip prior
  // copyable credentials and URLs so obsolete secrets/path-tokens cannot re-enable mid-rotation.
  const rotatingTaskIdsRef = useRef<Set<string>>(new Set());
  // Per-task monotonic mutation generation and in-flight counter across ALL task mutations
  // (bot owner, enabled toggle, run now, capture mode, rotate, test event) so an older overlapping
  // task snapshot can never overwrite a newer confirmed field on the same routine.
  const taskMutationGenRef = useRef<Map<string, number>>(new Map());
  const taskInFlightCountRef = useRef<Map<string, number>>(new Map());
  const isSameSession = (
    epoch: number,
    capturedStore: RoutinesStorePort | undefined,
    capturedHostClient: ReturnType<typeof useOptionalHostClient>,
  ): boolean =>
    epoch === storeEpochRef.current &&
    latestStoreRef.current === capturedStore &&
    latestHostClientRef.current === capturedHostClient;
  const beginTaskMutation = (id: string) => {
    const prevCount = taskInFlightCountRef.current.get(id) ?? 0;
    taskInFlightCountRef.current.set(id, prevCount + 1);
    const startGen = (taskMutationGenRef.current.get(id) ?? 0) + 1;
    taskMutationGenRef.current.set(id, startGen);
    return { hadOtherInFlight: prevCount > 0, startGen };
  };
  const endTaskMutation = (
    id: string,
    token: { readonly hadOtherInFlight: boolean; readonly startGen: number },
    epoch: number,
    capturedStore: RoutinesStorePort | undefined,
    capturedHostClient: ReturnType<typeof useOptionalHostClient>,
  ): boolean => {
    if (!isSameSession(epoch, capturedStore, capturedHostClient)) return true;
    const nextCount = Math.max(0, (taskInFlightCountRef.current.get(id) ?? 1) - 1);
    if (nextCount === 0) taskInFlightCountRef.current.delete(id);
    else taskInFlightCountRef.current.set(id, nextCount);
    const currentGen = taskMutationGenRef.current.get(id) ?? token.startGen;
    const overlapped = token.hadOtherInFlight || currentGen !== token.startGen;
    taskMutationGenRef.current.set(id, currentGen + 1);
    return overlapped;
  };
  // Moves at the start and the end of every create, update, toggle, run and delete: a refresh that was out across
  // either point answers with routines older than that mutation's, so it is dropped (#5704).
  const mutationGeneration = useRef(0);
  const mutate = <T>(run: () => Promise<T>): Promise<T> => {
    mutationGeneration.current += 1;
    const pending = run();
    const settled = () => {
      mutationGeneration.current += 1;
    };
    // Registered before the caller awaits, so the generation moves before the caller applies its answer.
    pending.then(settled, settled);
    return pending;
  };
  const hasRunning = useLatestRef(
    loadState.kind === "ready" &&
      loadState.routines.some(
        (item) =>
          item.lastRunStatus === "running" ||
          (item.schedule.type === "webhook" && item.schedule.captureMode === true),
      ),
  );
  // Survives card unmount/remount within the same store epoch so switching away and back cannot
  // double-fire in-flight webhook mutations. Keys are scoped as `${epoch}:${key}`.
  const inFlightWebhookRef = useRef<Map<string, Promise<unknown>>>(new Map());
  // Scoped one-time credentials returned by create/rotate so polling refreshes and same-generation
  // masked task updates do not wipe copyable secrets until replaced, invalidated, deleted, or unmounted.
  const transientCredentialsRef = useRef<Map<string, TransientWebhookCredentials>>(new Map());
  // Session-scoped hydrated captured samples fetched via list_webhook_deliveries + detail lookup so
  // W1-A list refreshes (which omit capturedSample on ScheduledTaskView) do not wipe samples.
  const capturedSamplesRef = useRef<Map<string, WebhookCapturedSample>>(new Map());
  // Monotonic per-task hydration generation + in-flight detail promise map keyed by
  // `${effectEpoch}:${taskId}:${deliveryId}` so armed->disarmed transitions immediately invalidate
  // slow older detail fetches and never suppress a newer deliveryId.
  const captureHydrationGenRef = useRef<Map<string, number>>(new Map());
  const inFlightCaptureDetailRef = useRef<Map<string, Promise<WebhookDeliveryRecord | null>>>(
    new Map(),
  );
  const seedTransientCredentials = (id: string, creds: TransientWebhookCredentials) => {
    seedTransientCredentialsInMap(transientCredentialsRef.current, id, creds);
  };
  const seedRoutineTransientCredentials = (item: RoutineEntry) => {
    seedRoutineTransientCredentialsInMap(transientCredentialsRef.current, item);
  };
  const reconcileRoutineCredentials = (item: RoutineEntry): RoutineEntry =>
    reconcileWebhookRoutineState(
      item,
      transientCredentialsRef.current,
      rotatingTaskIdsRef.current,
      capturedSamplesRef.current,
    );
  const reconcileRoutineList = (items: readonly RoutineEntry[]): readonly RoutineEntry[] =>
    reconcileWebhookRoutineList(
      items,
      transientCredentialsRef.current,
      rotatingTaskIdsRef.current,
      capturedSamplesRef.current,
    );
  const hydrateCapturedSamplesForTasks = (
    resolvedStore: RoutinesStorePort,
    effectEpoch: number,
    taskIds: readonly string[],
  ) => {
    if (!resolvedStore.listWebhookDeliveries || taskIds.length === 0) return;
    const getDetail = resolvedStore.getWebhookDelivery;
    for (const taskId of taskIds) {
      const myGen = (captureHydrationGenRef.current.get(taskId) ?? 0) + 1;
      captureHydrationGenRef.current.set(taskId, myGen);
      const isCurrent = () =>
        effectEpoch === storeEpochRef.current &&
        captureHydrationGenRef.current.get(taskId) === myGen;
      const resolveDeliveryDetail = (
        deliveryId: string,
      ): Promise<WebhookDeliveryRecord | null> => {
        if (!getDetail) return Promise.resolve(null);
        const detailKey = `${effectEpoch}:${taskId}:${deliveryId}`;
        const existing = inFlightCaptureDetailRef.current.get(detailKey);
        if (existing) return existing;
        const pending = getDetail(taskId, deliveryId)
          .then((detail) => (detail.ok && detail.routine ? detail.routine : null))
          .catch(() => null);
        inFlightCaptureDetailRef.current.set(detailKey, pending);
        const clear = () => {
          if (inFlightCaptureDetailRef.current.get(detailKey) === pending) {
            inFlightCaptureDetailRef.current.delete(detailKey);
          }
        };
        pending.then(clear, clear);
        return pending;
      };
      void fetchLatestCapturedSampleForTask(resolvedStore, taskId, {
        isCurrent,
        resolveDeliveryDetail,
      })
        .then((hydrated) => {
          if (!hydrated || !isCurrent()) return;
          capturedSamplesRef.current.set(taskId, hydrated.sample);
          setLoadState((prev) => {
            if (prev.kind !== "ready") return prev;
            return {
              ...prev,
              routines: prev.routines.map((item) => {
                if (item.id !== taskId || item.schedule.type !== "webhook") return item;
                return {
                  ...item,
                  schedule: {
                    ...item.schedule,
                    capturedSample: hydrated.sample,
                  },
                };
              }),
            };
          });
        })
        .catch(() => {});
    }
  };
  const runDedupedWebhookMutation = <T,>(
    key: string,
    run: (epoch: number) => Promise<T>,
  ): Promise<T> => {
    const epoch = storeEpochRef.current;
    const scopedKey = `${epoch}:${key}`;
    const existing = inFlightWebhookRef.current.get(scopedKey);
    if (existing) return existing as Promise<T>;
    const pending = mutate(() => run(epoch));
    inFlightWebhookRef.current.set(scopedKey, pending);
    const clear = () => {
      if (inFlightWebhookRef.current.get(scopedKey) === pending) {
        inFlightWebhookRef.current.delete(scopedKey);
      }
    };
    pending.then(clear, clear);
    return pending;
  };

  // oxlint-disable-next-line goat/react-effect-budget -- loads scheduled routines from the injected or host store on mount and retry, and lists them again while one runs (#5704)
  useEffect(() => {
    let active = true;
    const effectEpoch = storeEpochRef.current + 1;
    storeEpochRef.current = effectEpoch;
    const resolvedStore = store ?? createHostRoutinesStore(hostClient);
    setLoadState({ kind: "loading" });
    void resolvedStore
      .listRoutines()
      .then((result) => {
        if (!active || effectEpoch !== storeEpochRef.current) return;
        if (result.ok) {
          const reconciled = reconcileRoutineList(result.routines);
          setLoadState({
            kind: "ready",
            routines: reconciled,
            ...(result.timeZone ? { timeZone: result.timeZone } : {}),
            ...(result.computers ? { computers: result.computers } : {}),
          });
          const initialHydrateIds = reconciled
            .filter((item) => item.schedule.type === "webhook" && item.schedule.capturedSample == null)
            .map((item) => item.id);
          hydrateCapturedSamplesForTasks(resolvedStore, effectEpoch, initialHydrateIds);
        } else {
          setLoadState({
            kind: result.kind,
            ...(result.message ? { message: result.message } : {}),
          });
        }
      })
      .catch((error: unknown) => {
        if (!active || effectEpoch !== storeEpochRef.current) return;
        const message = error instanceof Error ? error.message : undefined;
        setLoadState({ kind: "error", ...(message ? { message } : {}) });
      });
    // #5704: the host sends no routine frame, so while a listed routine runs the page asks again, one request at a time;
    // an answer that was out across a mutation is older than that mutation's and is dropped.
    let refreshing = false;
    const stopRefresh = visibleInterval(() => {
      if (!hasRunning.current || refreshing) return;
      refreshing = true;
      const generation = mutationGeneration.current;
      const settle = (result: RoutinesListResult | null) => {
        refreshing = false;
        if (
          !active ||
          effectEpoch !== storeEpochRef.current ||
          !result?.ok ||
          generation !== mutationGeneration.current
        ) {
          return;
        }
        const prevArmedCaptureIds = new Set(
          latestRoutinesRef.current
            .filter((item) => item.schedule.type === "webhook" && item.schedule.captureMode === true)
            .map((item) => item.id),
        );
        const disarmedIds = result.routines
          .filter(
            (item) =>
              item.schedule.type === "webhook" &&
              prevArmedCaptureIds.has(item.id) &&
              item.schedule.captureMode !== true &&
              item.schedule.capturedSample == null,
          )
          .map((item) => item.id);
        for (const item of result.routines) {
          if (item.schedule.type === "webhook" && item.schedule.capturedSample != null) {
            captureHydrationGenRef.current.set(
              item.id,
              (captureHydrationGenRef.current.get(item.id) ?? 0) + 1,
            );
          }
        }
        setLoadState((prev) =>
          prev.kind === "ready"
            ? {
                ...prev,
                routines: reconcileRoutineList(result.routines),
                ...(result.timeZone ? { timeZone: result.timeZone } : {}),
                ...(result.computers ? { computers: result.computers } : {}),
              }
            : prev,
        );
        hydrateCapturedSamplesForTasks(resolvedStore, effectEpoch, disarmedIds);
      };
      void resolvedStore.listRoutines().then(settle, () => settle(null));
    }, ROUTINE_RUNNING_REFRESH_MS);
    return () => {
      active = false;
      stopRefresh();
      storeEpochRef.current += 1;
      transientCredentialsRef.current.clear();
      capturedSamplesRef.current.clear();
      captureHydrationGenRef.current.clear();
      inFlightCaptureDetailRef.current.clear();
      inFlightWebhookRef.current.clear();
      rotationGenerationRef.current.clear();
      rotatingTaskIdsRef.current.clear();
      taskMutationGenRef.current.clear();
      taskInFlightCountRef.current.clear();
    };
  }, [store, hostClient, reloadNonce]);

  const handleCreateRoutine = async (
    input: CreateRoutineInput,
  ): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const epoch = storeEpochRef.current;
    const capturedStore = store;
    const capturedHostClient = hostClient;
    const result = await mutate(() => activeStore.createRoutine(input));
    if (!isSameSession(epoch, capturedStore, capturedHostClient)) return result;
    if (result.ok) {
      if (result.routine) {
        const created = result.routine;
        seedRoutineTransientCredentials(created);
        setLoadState((prev) =>
          prev.kind === "ready"
            ? {
                ...prev,
                routines: [created, ...prev.routines.filter((item) => item.id !== created.id)],
              }
            : { kind: "ready", routines: [created] },
        );
        if (!filterRoutines([created], statusFilter, searchQuery).length) {
          setSearchQueryState("");
          setStatusFilterState(created.enabled ? "active" : "paused");
        }
        if (selectOnCreate) {
          setSelectedRoutineId(created.id);
        }
      } else {
        setReloadNonce((n) => n + 1);
      }
      closeCreate();
      setStatusNotice(copy.statusCreated(input.title));
    }
    return result;
  };

  const handleChangeBot = async (
    id: string,
    input: UpdateRoutineInput,
  ): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const epoch = storeEpochRef.current;
    const startRotateGen = rotationGenerationRef.current.get(id) ?? 0;
    const startedDuringRotation = rotatingTaskIdsRef.current.has(id);
    const taskMutation = beginTaskMutation(id);
    const capturedStore = store;
    const capturedHostClient = hostClient;
    let result: RoutinesMutationResult<RoutineEntry>;
    try {
      result = await mutate(() => activeStore.updateRoutine(id, input));
    } catch (error) {
      endTaskMutation(id, taskMutation, epoch, capturedStore, capturedHostClient);
      throw error;
    }
    const overlapped = endTaskMutation(id, taskMutation, epoch, capturedStore, capturedHostClient);
    if (!isSameSession(epoch, capturedStore, capturedHostClient)) return result;
    if (result.ok) {
      const rotationAdvanced =
        startedDuringRotation || (rotationGenerationRef.current.get(id) ?? 0) !== startRotateGen;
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
            return (
              reconciled ?? {
                ...item,
                ...(input.boundThreadId !== undefined
                  ? { boundThreadId: result.routine?.boundThreadId ?? input.boundThreadId }
                  : {}),
                ...(input.notificationPolicy
                  ? { notificationPolicy: result.routine?.notificationPolicy ?? input.notificationPolicy }
                  : {}),
                ...(input.gateScript !== undefined
                  ? { gateScript: result.routine?.gateScript ?? input.gateScript }
                  : {}),
                ...(input.gateTimeoutMs !== undefined
                  ? { gateTimeoutMs: result.routine?.gateTimeoutMs ?? input.gateTimeoutMs }
                  : {}),
              }
            );
          }),
        };
      });
    }
    return result;
  };

  const handleToggleEnabled = async (
    id: string,
    enabled: boolean,
  ): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const epoch = storeEpochRef.current;
    const startRotateGen = rotationGenerationRef.current.get(id) ?? 0;
    const startedDuringRotation = rotatingTaskIdsRef.current.has(id);
    const taskMutation = beginTaskMutation(id);
    const capturedStore = store;
    const capturedHostClient = hostClient;
    let result: RoutinesMutationResult<RoutineEntry>;
    try {
      result = await mutate(() => activeStore.setRoutineEnabled(id, enabled));
    } catch (error) {
      endTaskMutation(id, taskMutation, epoch, capturedStore, capturedHostClient);
      throw error;
    }
    const overlapped = endTaskMutation(id, taskMutation, epoch, capturedStore, capturedHostClient);
    if (!isSameSession(epoch, capturedStore, capturedHostClient)) return result;
    if (result.ok) {
      const rotationAdvanced =
        startedDuringRotation || (rotationGenerationRef.current.get(id) ?? 0) !== startRotateGen;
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
            return reconciled ?? { ...item, enabled: result.routine?.enabled ?? enabled };
          }),
        };
      });
    }
    return result;
  };

  const handleRunNow = async (id: string): Promise<RoutinesMutationResult<RoutineEntry>> => {
    const epoch = storeEpochRef.current;
    const startRotateGen = rotationGenerationRef.current.get(id) ?? 0;
    const startedDuringRotation = rotatingTaskIdsRef.current.has(id);
    const taskMutation = beginTaskMutation(id);
    const capturedStore = store;
    const capturedHostClient = hostClient;
    const existing = loadState.kind === "ready" ? loadState.routines.find((item) => item.id === id) : undefined;
    let result: RoutinesMutationResult<RoutineEntry>;
    try {
      result = await mutate(() => activeStore.runRoutineNow(id));
    } catch (error) {
      endTaskMutation(id, taskMutation, epoch, capturedStore, capturedHostClient);
      throw error;
    }
    const overlapped = endTaskMutation(id, taskMutation, epoch, capturedStore, capturedHostClient);
    if (!isSameSession(epoch, capturedStore, capturedHostClient)) return result;
    if (result.ok) {
      const rotationAdvanced =
        startedDuringRotation || (rotationGenerationRef.current.get(id) ?? 0) !== startRotateGen;
      const reconciled =
        !overlapped && !rotationAdvanced && result.routine
          ? reconcileRoutineCredentials(result.routine)
          : null;
      const startedTitle = reconciled?.title ?? result.routine?.title ?? existing?.title ?? id;
      setLoadState((prev) => {
        if (prev.kind !== "ready") return prev;
        return {
          ...prev,
          routines: prev.routines.map((item) => {
            if (item.id !== id) return item;
            return (
              reconciled ?? {
                ...item,
                lastRunStatus: result.routine?.lastRunStatus ?? "running",
                ...(result.routine?.lastRunAt !== undefined ? { lastRunAt: result.routine.lastRunAt } : {}),
                ...(result.routine?.lastRunThreadId !== undefined
                  ? { lastRunThreadId: result.routine.lastRunThreadId }
                  : {}),
              }
            );
          }),
        };
      });
      setStatusNotice(copy.statusRunStarted(startedTitle));
    }
    return result;
  };

  const handleDelete = async (id: string): Promise<RoutinesMutationResult> => {
    const epoch = storeEpochRef.current;
    const capturedStore = store;
    const capturedHostClient = hostClient;
    const existing = loadState.kind === "ready" ? loadState.routines.find((item) => item.id === id) : undefined;
    const result = await mutate(() => activeStore.deleteRoutine(id));
    if (!isSameSession(epoch, capturedStore, capturedHostClient)) return result;
    if (result.ok) {
      transientCredentialsRef.current.delete(id);
      capturedSamplesRef.current.delete(id);
      rotationGenerationRef.current.delete(id);
      rotatingTaskIdsRef.current.delete(id);
      taskMutationGenRef.current.delete(id);
      taskInFlightCountRef.current.delete(id);
      const deletedTitle = existing?.title ?? id;
      setLoadState((prev) => {
        if (prev.kind !== "ready") return prev;
        return {
          ...prev,
          routines: prev.routines.filter((item) => item.id !== id),
        };
      });
      if (selectedRoutineId === id) {
        setSelectedRoutineId(null);
      }
      setStatusNotice(copy.statusDeleted(deletedTitle));
    }
    return result;
  };

  const getWebhookActions = () =>
    createWebhookControllerActions({
      activeStore,
      copy,
      latestRoutinesRef,
      rotationGenerationRef,
      rotatingTaskIdsRef,
      transientCredentialsRef,
      capturedSamplesRef,
      isSameSession: (epoch) => isSameSession(epoch, store, hostClient),
      beginTaskMutation,
      endTaskMutation: (id, token, epoch) => endTaskMutation(id, token, epoch, store, hostClient),
      seedTransientCredentials,
      reconcileRoutineCredentials,
      runDedupedWebhookMutation,
      setLoadState,
      setStatusNotice,
    });

  const handleRotateWebhookSecret = (id: string) =>
    getWebhookActions().handleRotateWebhookSecret(id);
  const handleReplaceWebhookSigningSecret = (id: string, secret: string) =>
    getWebhookActions().handleReplaceWebhookSigningSecret(id, secret);
  const handleToggleCaptureMode = (id: string, captureMode: boolean) =>
    getWebhookActions().handleToggleCaptureMode(id, captureMode);
  const handleTestGateScript: RoutinesController["handleTestGateScript"] = async (id, input) =>
    (await activeStore.testGateScript?.(id, input))
    ?? { ok: false, message: webT("settings.routines.gate.testError"), code: "unavailable" };
  const handleSendWebhookTestEvent = (id: string) =>
    getWebhookActions().handleSendWebhookTestEvent(id);
  const handleListWebhookDeliveries = (id: string, limit?: number) =>
    getWebhookActions().handleListWebhookDeliveries(id, limit);
  const handleGetWebhookDelivery = (id: string, deliveryId: string) =>
    getWebhookActions().handleGetWebhookDelivery(id, deliveryId);
  const handleReplayWebhookDelivery = (id: string, deliveryId: string) =>
    getWebhookActions().handleReplayWebhookDelivery(id, deliveryId);

  const routines = loadState.kind === "ready" ? loadState.routines : [];
  const summary = summarizeRoutines(routines);
  const filteredRoutines = filterRoutines(routines, statusFilter, searchQuery);
  const canCreate = loadState.kind === "ready";
  const selectedRoutine =
    selectedRoutineId !== null
      ? filteredRoutines.find((item) => item.id === selectedRoutineId) ?? null
      : null;

  // A refresh or toggle can move a selected routine out of the current results.
  // Do not reopen stale detail on a later filter change.
  if (loadState.kind === "ready" && selectedRoutineId !== null && !selectedRoutine) {
    setSelectedRoutineId(null);
  }

  const selectRoutine = (id: string | null) => {
    setSelectedRoutineId(id);
    if (id !== null && createOpen) {
      closeCreate();
    }
  };

  const setStatusFilter = (next: RoutineStatusFilter) => {
    setSelectedRoutineId(null);
    setStatusFilterState(next);
  };

  const setSearchQuery = (next: string) => {
    setSearchQueryState(next);
  };

  const clearFilters = () => {
    setStatusFilter("all");
    setSearchQueryState("");
  };

  const retry = () => {
    setReloadNonce((n) => n + 1);
  };

  return {
    loadState,
    routines,
    filteredRoutines,
    summary,
    statusFilter,
    searchQuery,
    selectedRoutineId: selectedRoutine ? selectedRoutine.id : null,
    selectedRoutine,
    createOpen,
    selectedTemplate,
    canCreate,
    statusNotice,
    setStatusFilter,
    setSearchQuery,
    selectRoutine,
    openCreate,
    openCreateWithTemplate,
    closeCreate,
    toggleCreate,
    clearFilters,
    retry,
    setStatusNotice,
    handleCreateRoutine,
    handleChangeBot,
    handleToggleEnabled,
    handleRunNow,
    handleDelete,
    handleRotateWebhookSecret,
    handleReplaceWebhookSigningSecret,
    handleToggleCaptureMode,
    handleTestGateScript,
    handleSendWebhookTestEvent,
    handleListWebhookDeliveries,
    handleGetWebhookDelivery,
    handleReplayWebhookDelivery,
  };
}
