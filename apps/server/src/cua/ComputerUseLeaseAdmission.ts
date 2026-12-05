import type {
  ComputerUseCallAdmission,
  ComputerUseCallReservation,
  ComputerUseControlEnd,
  ComputerUseApp,
  ThreadId,
  TurnItemId,
} from "@goat/contracts";
import * as HostProcess from "@goat/shared/HostProcess";
import { needsSpaceCheck } from "./ComputerUseSpacePolicy.ts";
import { cuaAppKey } from "@goat/shared/cuaDriverManifest";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Scheduler from "effect/Scheduler";
import type * as Semaphore from "effect/Semaphore";
import type { ComputerUseControl, ComputerUseControlState } from "./ComputerUseControl.ts";
import { type AppBusy, appNeed, makeAppLeases } from "./ComputerUseAppLeases.ts";
import { callResource, type makeCallReservations } from "./ComputerUseCallReservations.ts";
import { markActed } from "./ComputerUseControl.ts";
import { allowsForegroundCall, withCallPermissions } from "./ComputerUseLeaseCallPermissions.ts";
import { takesScreen } from "./ComputerUseScope.ts";
import { ComputerUseCallApps } from "./ComputerUseCallApps.ts";
import { deniedCallApp } from "./ComputerUseCallSafety.ts";
import type { EveryAppKind } from "./ComputerUseFullAccess.ts";
import * as ServerSettings from "../serverSettings.ts";

type AdmissionControl = ComputerUseControl & {
  readonly uses: number;
  readonly ended?: ComputerUseControlEnd;
  readonly idleEpoch?: number;
  readonly everyApp?: EveryAppKind;
};

/** The same current authority judges initial admission and the ticket held across a report. */
const callAdmissionRefusal = (input: {
  readonly call: Extract<ComputerUseCallReservation, { action: "reserve" }>;
  readonly state: ComputerUseControlState;
  readonly current: AdmissionControl | undefined;
  readonly beforeUses: number | undefined;
  readonly blocked: boolean;
  readonly interruptions: number;
  readonly now: number;
  readonly bound: (id: TurnItemId) => boolean;
  /** Another thread's app lease in this call's way (D17). */
  readonly appBusy?: AppBusy | undefined;
  /** The person's strict input guards; without them foreground and shared screens do not refuse. */
  readonly strict: boolean;
}) => {
  const { call, state, current, now } = input;
  if (state._tag === "ended") return state.reason;
  if (state._tag === "paused" || input.blocked) return "waiting_for_human";
  if (current?.idle === true && callResource(call) !== "read") return "control_idle";
  if (
    current === undefined ||
    current.controlId !== call.controlId ||
    current.ended !== undefined ||
    current.uses !== input.beforeUses ||
    input.interruptions !== call.interruptions ||
    (current.idleEpoch ?? 0) !== call.idleEpoch
  )
    return "replaced";
  if (DateTime.toEpochMillis(current.expiresAt) <= now || (state.validUntil ?? state.wakeAt) <= now)
    return "expired";
  if (input.strict && !allowsForegroundCall(call, state.foreground, now, input.bound))
    return "foreground_not_approved";
  if (input.strict && state.shared === true && takesScreen(call.name, call.args))
    return "screen_shared";
  if (input.appBusy !== undefined) return "app_busy";
  return undefined;
};

/**
 * ComputerUseLeases.callReservation: a proxy's reserve, validate, release or close, judged under
 * the lease service's admission permit so a check and the claim it allows have no yield between
 * them that another thread's reservation could use.
 */
export const makeCallReservation = <C extends AdmissionControl, E>(deps: {
  readonly admission: Semaphore.Semaphore;
  readonly controls: Map<ThreadId, C>;
  readonly reservations: ReturnType<typeof makeCallReservations>;
  readonly changed: Effect.Effect<void>;
  readonly appCatalog: Effect.Effect<Option.Option<ReadonlyArray<ComputerUseApp>>>;
  readonly controlState: (
    threadId: ThreadId,
    controlId: string,
  ) => Effect.Effect<ComputerUseControlState, E>;
  readonly blocked: () => boolean;
  readonly interruptions: () => number;
  readonly bound: (threadId: ThreadId, controlId: string, id: TurnItemId) => boolean;
}) => {
  const { admission, controls, reservations, changed, controlState } = deps;
  /**
   * Lease streams open per control, and the controls whose last stream ended: their proxy is gone,
   * so nothing admitted for them later (a reserve that was waiting for the permit) can hold an app
   * past the grace. A stream opening again (a respawned proxy) clears it.
   */
  const streams = new Map<string, number>();
  const gone = new Set<string>();
  /** Whether this control of the thread can still start or run calls: live, not idle, not gone. */
  const canAct = (holder: ThreadId, controlId: string) => {
    const record = controls.get(holder);
    return (
      !gone.has(controlId) &&
      record?.controlId === controlId &&
      record.ended === undefined &&
      record.idle !== true
    );
  };
  // A pause is host-wide and lifts for every holder at once, so it keeps the holder's apps. A
  // lease whose call carried no app id (an older proxy) holds its process while the control does.
  const appLeases = makeAppLeases({
    holds: (threadId, controlId, app) =>
      gone.has(controlId)
        ? Effect.succeed(false)
        : controlState(threadId, controlId).pipe(
            Effect.map(
              (state) =>
                state._tag === "paused" ||
                (state._tag === "active" &&
                  state.idle !== true &&
                  (state.apps === undefined ||
                    app === undefined ||
                    state.apps.some((name) => cuaAppKey(name) === cuaAppKey(app)))),
            ),
          ),
  });
  const reserve = Effect.fn("ComputerUseLeases.callReservation")(function* (
    threadId: ThreadId,
    request: ComputerUseCallReservation,
    judge?: (
      call: Extract<ComputerUseCallReservation, { action: "reserve" }>,
    ) => Effect.Effect<boolean>,
  ): Effect.fn.Return<ComputerUseCallAdmission, E> {
    if (request.action === "release" || request.action === "close") {
      const current = controls.get(threadId);
      if (request.action === "close") appLeases.release(threadId, request.controlId);
      else appLeases.settle(threadId, request, request.reservationId, request.notSent === true);
      return reservations.release(
        threadId,
        request,
        current?.controlId === request.controlId && current.ended === undefined,
      );
    }
    const settingsBefore = yield* Effect.serviceOption(ServerSettings.ServerSettingsService);
    const policyBefore = Option.isSome(settingsBefore)
      ? yield* settingsBefore.value.getSettings.pipe(Effect.option)
      : Option.none();
    if (Option.isSome(settingsBefore) && Option.isNone(policyBefore))
      return { status: "refused", detail: "reconnecting" } as const;
    const strictBefore = Option.isNone(policyBefore) || policyBefore.value.cuaStrictInputGuards;
    const catalog =
      strictBefore && controls.get(threadId)?.nonPersonFullAccess === true
        ? yield* deps.appCatalog
        : Option.none();
    return yield* admission.withPermits(1)(
      Effect.gen(function* () {
        const call =
          request.action === "validate" ? reservations.lookup(threadId, request) : request;
        if (call === undefined) return { status: "refused", detail: "replaced" } as const;
        if (judge !== undefined && !(yield* judge(call)))
          return { status: "refused", detail: "outside_manifest" } as const;
        if (request.action === "validate" && reservations.lookup(threadId, request) !== call)
          return { status: "refused", detail: "replaced" } as const;
        if (request.action === "reserve" && markActed(controls, threadId, call)) yield* changed;
        const before = controls.get(threadId);
        const need = appNeed(call);
        // Checking another holder's lease reads its control and yields, so the caller's own
        // authority is read after it: the admission below judges what holds now (#1679 r1).
        const appBusy = yield* appLeases.busy(
          threadId,
          need,
          DateTime.toEpochMillis(yield* DateTime.now),
        );
        const state = yield* controlState(threadId, call.controlId);
        const settings = yield* Effect.serviceOption(ServerSettings.ServerSettingsService);
        const currentSettings = Option.isSome(settings)
          ? yield* settings.value.getSettings.pipe(Effect.option)
          : Option.none();
        if (Option.isSome(settings) && Option.isNone(currentSettings))
          return { status: "refused", detail: "reconnecting" } as const;
        const now = DateTime.toEpochMillis(yield* DateTime.now);
        // No settings service (a test host) keeps the guards on.
        const strict = Option.isNone(currentSettings) || currentSettings.value.cuaStrictInputGuards;
        reservations.reclaimStopped(canAct, now);
        // Release and close do not wait on admission: neither can resurrect a yielding validation.
        if (request.action === "validate" && reservations.lookup(threadId, request) !== call)
          return { status: "refused", detail: "replaced" } as const;
        // Another control's window ticket refuses below as target_busy, the narrower answer; a
        // call of another control still running in the app holds it like a lease.
        const inTheWay = reservations.targetBusy(threadId, call)
          ? undefined
          : (appBusy ?? reservations.appTicket(threadId, call, canAct, now));
        const detail = callAdmissionRefusal({
          call,
          state,
          current: controls.get(threadId),
          beforeUses: before?.uses,
          blocked: deps.blocked(),
          interruptions: deps.interruptions(),
          now,
          bound: (id) => deps.bound(threadId, call.controlId, id),
          appBusy: inTheWay,
          strict,
        });
        if (detail === "app_busy" && inTheWay !== undefined)
          return { status: "refused", detail, ...inTheWay } as const;
        if (detail !== undefined) return { status: "refused", detail } as const;
        if (state._tag !== "active") return { status: "refused", detail: "replaced" } as const;
        const checkCurrentSpace =
          Option.isSome(currentSettings) &&
          currentSettings.value.cuaKeepCurrentSpace &&
          (yield* HostProcess.Platform) === "darwin" &&
          needsSpaceCheck(call);
        if (checkCurrentSpace && call.supportsSpaceCheck !== true)
          return { status: "refused", detail: "space_switch_blocked" } as const;
        const nonPerson = controls.get(threadId)?.nonPersonFullAccess === true;
        if (strict && nonPerson && Option.isNone(catalog))
          return { status: "refused", detail: "reconnecting" } as const;
        const denied = strict
          ? deniedCallApp(
              call,
              Option.isSome(currentSettings) ? currentSettings.value.cuaDeniedApps : [],
              nonPerson,
              Option.getOrUndefined(catalog),
            )
          : undefined;
        if (denied !== undefined)
          return { status: "refused", detail: "app_not_allowed", app: denied } as const;
        if (judge !== undefined && !(yield* judge(call)))
          return { status: "refused", detail: "outside_manifest" } as const;
        if (request.action === "validate" && reservations.lookup(threadId, request) !== call)
          return { status: "refused", detail: "replaced" } as const;
        if (Option.isSome(settings) && settings.value.committedPolicy !== undefined) {
          // @effect-diagnostics-next-line runEffectInsideEffect:off -- Admission must read this Ref without yielding.
          const policy = Effect.runSync(settings.value.committedPolicy);
          if (policy._tag !== "committed" || !policy.enableCua)
            return { status: "refused", detail: "disabled" } as const;
        }
        if (strict && takesScreen(call.name, call.args)) {
          for (const other of controls.values()) {
            if (
              other.threadId !== threadId &&
              other.everyApp !== undefined &&
              other.ended === undefined &&
              other.idle !== true &&
              DateTime.toEpochMillis(other.expiresAt) > now
            )
              return { status: "refused", detail: "screen_shared" } as const;
          }
        }
        // Confirmation retains the original ticket and its conflict coverage until cleanup.
        const decision: ComputerUseCallAdmission =
          request.action === "validate"
            ? { status: "admitted", reservationId: request.reservationId }
            : reservations.reserve(threadId, call);
        if (decision.status === "admitted") {
          if (request.action === "reserve")
            (yield* ComputerUseCallApps).admitted(request.args, request.appLabel);
          // Admitted after its proxy went away: it can only be stopping, from now.
          if (gone.has(call.controlId)) reservations.markStopped(threadId, call.controlId, now);
          else
            appLeases.hold(
              threadId,
              call.controlId,
              need,
              now,
              decision.reservationId === null
                ? undefined
                : { reservationId: decision.reservationId, connectionId: call.connectionId },
            );
        }
        return withCallPermissions(decision, state, strict, checkCurrentSpace);
      }).pipe(Effect.provideService(Scheduler.PreventSchedulerYield, true)),
    );
  });
  /** The control's proxy went away without closing its driver; its app leases end at once. */
  const releaseApps = (threadId: ThreadId, controlId: string) =>
    DateTime.now.pipe(
      Effect.map((now) => {
        const open = Math.max(0, (streams.get(controlId) ?? 1) - 1);
        if (open === 0) {
          streams.delete(controlId);
          gone.add(controlId);
          appLeases.release(threadId, controlId);
          // A live sibling stream still owns the control's calls and apps.
          reservations.markStopped(threadId, controlId, DateTime.toEpochMillis(now));
        } else streams.set(controlId, open);
      }),
    );
  /** A lease stream for this control opened: its proxy is (back) there. */
  const streamOpened = (controlId: string) =>
    Effect.sync(() => {
      streams.set(controlId, (streams.get(controlId) ?? 0) + 1);
      gone.delete(controlId);
    });
  /**
   * Which other threads use which apps now, for discover. It reads without the permit and without
   * a yield, so it neither waits on admission nor changes it. An idle control still counts: one
   * held for a person reads as paused and keeps its app (ComputerUseLeases controlState).
   */
  const appHolders = (threadId: ThreadId) =>
    DateTime.now.pipe(
      Effect.map((now) => {
        const at = DateTime.toEpochMillis(now);
        const live = (holder: ThreadId, controlId: string) => {
          const record = controls.get(holder);
          return (
            !gone.has(controlId) && record?.controlId === controlId && record.ended === undefined
          );
        };
        return [
          ...appLeases.holders(threadId, at, live),
          ...reservations.ticketHolders(threadId, at),
        ];
      }),
    );
  return { reserve, releaseApps, streamOpened, appHolders };
};
