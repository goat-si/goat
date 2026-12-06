import {
  DecisionItem as V1DecisionItem,
  EnvironmentId,
  OrchestratorMcpFailure,
  pendingDecisionId,
  WS_METHODS,
  type DecisionAnswerInput,
  type DecisionFeed,
  type DecisionGetInput,
  type DecisionListInput,
  type DecisionListResult,
  type OrchestratorMcpFailureCode,
  type ProviderRequestKind,
} from "@goat/contracts";
import type {
  DecisionItem as Goat2DecisionItem,
  InboxUnreadable,
  JsonValue,
  UserInputQuestion,
} from "@goat2/contracts-rs";
import { Data, Effect, Option, Schema, Stream } from "effect";
import type { CommandBody } from "./frames.ts";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2SubscriptionError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";

export type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

type InboxSnapshot = {
  readonly items: ReadonlyArray<Goat2DecisionItem>;
  readonly unreadable?: InboxUnreadable;
  readonly environmentId: string;
};
type InboxSnapshotCache = { activeSubscribers: number; snapshot: InboxSnapshot | null };
type PartialInboxSnapshot = { readonly snapshotId: string; nextIndex: number; readonly items: Goat2DecisionItem[] };

class InboxResyncError extends Data.TaggedError("InboxResyncError")<{ readonly message: string }> {}

const MAX_CONSECUTIVE_RESUBSCRIBES = 8;
const ONE_SHOT_MAX_RESUBSCRIBES = 5;
const RESUBSCRIBE_BACKOFF_MS: ReadonlyArray<number> = [10, 25, 50, 100, 200, 250];
const FOREIGN_HOST_MESSAGE = "Host is not connected on this GOAT 2 session.";

const wireInboxCache = new WeakMap<Wire, InboxSnapshotCache>();

const trimNonEmpty = (value: unknown): string | undefined => {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
};

const clampApprovalKind = (kind: string): ProviderRequestKind => {
  switch (kind) {
    case "command":
    case "file-read":
    case "file-change":
    case "mcp-elicitation":
    case "permission":
      return kind;
    default:
      return "permission";
  }
};

const SIGNIN_DECISION_OPTIONS = [
  { id: "accept", label: "Continue", consequence: "" },
  { id: "cancel", label: "Cancel", consequence: "" },
] as const;

const SINGLE_CALL_DECISION_OPTIONS = [
  { id: "accept", label: "Allow once", consequence: "" },
  { id: "decline", label: "Decline", consequence: "" },
] as const;

const CUA_RESUME_DECISION_OPTIONS = [
  { id: "accept", label: "Resume", consequence: "" },
  { id: "decline", label: "Keep paused", consequence: "" },
] as const;

const CUA_PERMISSION_DECISION_OPTIONS = [
  { id: "accept", label: "Check again", consequence: "" },
  { id: "cancel", label: "Not now", consequence: "" },
] as const;

const SINGLE_CALL_APPROVAL_DECISION_IDS: ReadonlySet<string> = new Set([
  "accept",
  "decline",
  "cancel",
]);
const SINGLE_CALL_APPROVAL_TEXT_PATTERN =
  /this\s+exact\s+single\s+call\s+only|code[\s_-]*cell|goat_run/i;
const CUA_HUMAN_PAUSE_PATTERN =
  /paused,\s*you\s+used\s+the\s+screen|stopped\s+sending\s+input\s+to\s+apps\s+when\s+you\s+used\s+the\s+mouse\s+or\s+keyboard/i;
const CUA_PERMISSION_TEXT_PATTERN =
  /accessibility|screen\s*(?:&|and)?\s*(?:system\s+audio\s+)?recording|computer[\s-]use\s+permission|helper\s+(?:did\s+not|didn't)\s+(?:answer|respond)|wayland[_\s-]*portal|desktop\s+portal|at[\s_-]*spi|toolkit-accessibility|uac[_\s-]*secure[_\s-]*desktop|secure\s+desktop|session[\s_-]*0|uia[_\s-]*helper|ui\s+automation/i;

function normalizePendingRequestOptions(
  item: Goat2DecisionItem,
  options: Array<{ readonly id: string; readonly label: string; readonly consequence: string }>,
): Array<{ readonly id: string; readonly label: string; readonly consequence: string }> {
  if (item.kind === "signin") {
    return [...SIGNIN_DECISION_OPTIONS];
  }
  if (item.source !== "pending_request") return options;
  const requestId = item.pending?.requestId ?? "";
  const combined = `${item.title ?? ""} ${item.context ?? ""} ${item.pending?.approval?.prompt ?? ""}`;
  const isCuaId = requestId.startsWith("cua_");
  if (isCuaId && CUA_HUMAN_PAUSE_PATTERN.test(combined)) {
    return [...CUA_RESUME_DECISION_OPTIONS];
  }
  if (
    item.kind === "computer_use_permission" ||
    item.kind === "permission_needed" ||
    ((isCuaId || item.pending?.approval?.kind === "permission") &&
      CUA_PERMISSION_TEXT_PATTERN.test(combined))
  ) {
    return [...CUA_PERMISSION_DECISION_OPTIONS];
  }
  const hasCodeCellMeta =
    (item as { readonly codeCellApproval?: unknown }).codeCellApproval !== undefined ||
    (item.pending as { readonly codeCellApproval?: unknown } | undefined)?.codeCellApproval !==
      undefined ||
    (item.pending?.approval as { readonly codeCellApproval?: unknown } | undefined)
      ?.codeCellApproval !== undefined;
  const isSingleCallApproval =
    hasCodeCellMeta ||
    ((item.kind === "approval" || item.pending?.approval !== undefined) &&
      SINGLE_CALL_APPROVAL_TEXT_PATTERN.test(combined));
  if (isSingleCallApproval) {
    if (options.length > 0) {
      const filtered = options.filter((opt) => SINGLE_CALL_APPROVAL_DECISION_IDS.has(opt.id));
      return filtered.length > 0
        ? filtered
        : [{ id: "cancel", label: "Dismiss", consequence: "" }];
    }
    return [...SINGLE_CALL_DECISION_OPTIONS];
  }
  return options;
}

const isInboxDecisionItem = (item: Goat2DecisionItem): boolean =>
  item.kind !== "usage_limit";

const remoteMachineHost = (item: Goat2DecisionItem): string | undefined =>
  trimNonEmpty(item.machine?.nodeId) ?? trimNonEmpty(item.machine?.name);

const matchesRemoteMachine = (item: Goat2DecisionItem, host: string): boolean => {
  if (item.machine === undefined) return false;
  const nodeId = trimNonEmpty(item.machine.nodeId);
  const name = trimNonEmpty(item.machine.name);
  return nodeId === host || name === host;
};

const matchesRequestedHost = (
  item: Goat2DecisionItem,
  host: string,
  localEnvironmentId: string,
): boolean =>
  item.machine === undefined
    ? host === localEnvironmentId
    : matchesRemoteMachine(item, host);

const snapshotHasRemoteHost = (
  items: ReadonlyArray<Goat2DecisionItem>,
  host: string,
): boolean => items.some((item) => isInboxDecisionItem(item) && matchesRemoteMachine(item, host));

const findInboxDecision = (
  items: ReadonlyArray<Goat2DecisionItem>,
  id: string,
  requestedHost: string | undefined,
  localEnvironmentId: string,
): Goat2DecisionItem | undefined => {
  if (requestedHost !== undefined) {
    return items.find(
      (item) =>
        isInboxDecisionItem(item) &&
        matchesRequestedHost(item, requestedHost, localEnvironmentId) &&
        matchesDecisionId(item, id),
    );
  }
  const localMatch = items.find(
    (item) => isInboxDecisionItem(item) && item.machine === undefined && matchesDecisionId(item, id),
  );
  if (localMatch !== undefined) return localMatch;
  return items.find((item) => isInboxDecisionItem(item) && matchesDecisionId(item, id));
};

const resync = (message: string): Stream.Stream<never, InboxResyncError> =>
  Stream.fail(new InboxResyncError({ message }));

const foreignHostFailure = (host: string) =>
  new OrchestratorMcpFailure({
    code: "host_unavailable",
    message: `Host ${host} is not connected on this GOAT 2 session.`,
  });

const sanitizeQuestion = (question: UserInputQuestion, index: number) => {
  const id = trimNonEmpty(question.id) ?? `question-${index + 1}`;
  const headerText = trimNonEmpty(question.header);
  const questionText = trimNonEmpty(question.question);
  const options = Array.isArray(question.options)
    ? question.options.flatMap((option) => {
        const label =
          trimNonEmpty(option.label) ?? trimNonEmpty(option.value) ?? trimNonEmpty(option.description);
        if (label === undefined) return [];
        const description = trimNonEmpty(option.description) ?? label;
        return [
          {
            label,
            description,
            ...(typeof option.value === "string" ? { value: option.value } : {}),
            ...(typeof option.preview === "string" ? { preview: option.preview } : {}),
          },
        ];
      })
    : [];
  return {
    id,
    header: headerText ?? questionText ?? "Question",
    question: questionText ?? headerText ?? "Question",
    options,
    ...(typeof question.multiSelect === "boolean" ? { multiSelect: question.multiSelect } : {}),
    ...(typeof question.allowCustomAnswer === "boolean" ? { allowCustomAnswer: question.allowCustomAnswer } : {}),
    ...(typeof question.initialAnswer === "string" ? { initialAnswer: question.initialAnswer } : {}),
    ...(typeof question.required === "boolean" ? { required: question.required } : {}),
  };
};

export function projectGoat2DecisionItem(
  item: Goat2DecisionItem,
  environmentId: string,
): V1DecisionItem | null {
  if (!isInboxDecisionItem(item)) return null;
  try {
    const rawFrom = item.from;
    const threadId = trimNonEmpty(rawFrom.threadId);
    const parentThreadId = trimNonEmpty(rawFrom.parentThreadId);
    const host = remoteMachineHost(item);
    const from = {
      environmentId: EnvironmentId.make(environmentId),
      ...(host !== undefined ? { host } : {}),
      ...(threadId !== undefined ? { threadId } : {}),
      ...(typeof rawFrom.threadTitle === "string" ? { threadTitle: rawFrom.threadTitle } : {}),
      ...(parentThreadId !== undefined ? { parentThreadId } : {}),
      ...(typeof rawFrom.parentThreadTitle === "string" ? { parentThreadTitle: rawFrom.parentThreadTitle } : {}),
    };
    const rawOptions = Array.isArray(item.options)
      ? item.options.flatMap((option) => {
          const id = trimNonEmpty(option.id);
          const label = trimNonEmpty(option.label);
          if (id === undefined || label === undefined) return [];
          return [{ id, label, consequence: typeof option.consequence === "string" ? option.consequence : "" }];
        })
      : [];
    const options = normalizePendingRequestOptions(item, rawOptions);
    const pendingApproval =
      item.pending?.approval !== undefined
        ? {
            kind: clampApprovalKind(item.pending.approval.kind),
            ...(typeof item.pending.approval.prompt === "string"
              ? { prompt: item.pending.approval.prompt }
              : {}),
          }
        : item.kind === "signin" && item.pending !== undefined
          ? {
              kind: "permission" as const,
              prompt: trimNonEmpty(item.context) ?? trimNonEmpty(item.title) ?? "Sign in required",
            }
          : undefined;
    const pending =
      item.pending === undefined
        ? undefined
        : {
            threadId: item.pending.threadId,
            requestId: item.pending.requestId,
            questions: Array.isArray(item.pending.questions)
              ? item.pending.questions.map((question, index) => sanitizeQuestion(question, index))
              : [],
            ...(pendingApproval !== undefined ? { approval: pendingApproval } : {}),
          };

    return Schema.decodeUnknownSync(V1DecisionItem)({
      id: item.id,
      source: item.source,
      from,
      title: trimNonEmpty(item.title) ?? "Request",
      context: typeof item.context === "string" ? item.context : "",
      options,
      recommended: typeof item.recommended === "string" ? item.recommended : null,
      requiredProfile: item.humanRequired ? "person" : "agent",
      expiresAt: typeof item.expiresAt === "string" ? item.expiresAt : null,
      status: item.status,
      answer: typeof item.answer === "string" ? item.answer : null,
      answeredBy: typeof item.answeredBy === "string" ? item.answeredBy : null,
      ...(typeof item.answeredByLabel === "string" ? { answeredByLabel: item.answeredByLabel } : {}),
      createdAt: item.createdAt,
      updatedAt: item.updatedAt,
      humanRequired: Boolean(item.humanRequired),
      ...(item.routedTo === "parent" || item.routedTo === "person" ? { routedTo: item.routedTo } : {}),
      ...(item.escalation !== undefined ? { escalation: item.escalation } : {}),
      ...(pending !== undefined ? { pending } : {}),
    });
  } catch (error) {
    console.warn(`GOAT 2 decision skipped invalid item ${String(item.id)}`, error);
    return null;
  }
}

const projectOpenDecisions = (
  items: ReadonlyArray<Goat2DecisionItem>,
  environmentId: string,
  requestedHosts?: ReadonlyArray<string>,
): Array<V1DecisionItem> => {
  const projected: Array<V1DecisionItem> = [];
  const hasHostFilter = requestedHosts !== undefined && requestedHosts.length > 0;
  for (const item of items) {
    if (!isInboxDecisionItem(item) || item.status !== "open") continue;
    if (
      hasHostFilter &&
      !requestedHosts.some((host) => matchesRequestedHost(item, host, environmentId))
    ) {
      continue;
    }
    const decoded = projectGoat2DecisionItem(item, environmentId);
    if (decoded !== null) projected.push(decoded);
  }
  return projected;
};

const getOrCreateCache = (wire: Wire): InboxSnapshotCache => {
  let entry = wireInboxCache.get(wire);
  if (entry === undefined) {
    entry = { activeSubscribers: 0, snapshot: null };
    wireInboxCache.set(wire, entry);
  }
  return entry;
};

const commitSnapshot = (
  wire: Wire,
  environmentId: string,
  items: ReadonlyArray<Goat2DecisionItem>,
  unreadable: InboxUnreadable | undefined,
): InboxSnapshot => {
  const snapshot: InboxSnapshot = {
    items,
    environmentId,
    ...(unreadable !== undefined ? { unreadable } : {}),
  };
  getOrCreateCache(wire).snapshot = snapshot;
  return snapshot;
};

const getWarmSnapshot = (wire: Wire): InboxSnapshot | null => {
  const entry = wireInboxCache.get(wire);
  return entry !== undefined && entry.activeSubscribers > 0 ? entry.snapshot : null;
};

const isRecoverableInboxError = (error: unknown): boolean =>
  error instanceof InboxResyncError ||
  (error instanceof Goat2SubscriptionError && error.code === "store_error");

const backoffDelayMs = (attempt: number): number =>
  RESUBSCRIBE_BACKOFF_MS[Math.min(attempt - 1, RESUBSCRIBE_BACKOFF_MS.length - 1)] ?? 250;

const singleInboxSnapshotStream = (wire: Wire, environmentId: string): Stream.Stream<InboxSnapshot, unknown> =>
  Stream.suspend(() => {
    let partial: PartialInboxSnapshot | null = null;
    return wire.subscribe({ type: "subscribe_inbox", acceptParts: true }).pipe(
      Stream.flatMap((frame): Stream.Stream<InboxSnapshot, InboxResyncError> => {
        if (frame.type !== "inbox") return Stream.empty;
        if (frame.part === undefined) {
          if (partial !== null) {
            partial = null;
            return resync("Received whole inbox frame during an incomplete split snapshot.");
          }
          return Stream.succeed(commitSnapshot(wire, environmentId, frame.items, frame.unreadable));
        }

        const { part } = frame;
        if (!part.last && frame.unreadable !== undefined) {
          partial = null;
          return resync("Received unreadable metadata on a non-last inbox part.");
        }
        if (typeof part.snapshotId !== "string" || part.snapshotId.length === 0) {
          partial = null;
          return resync("Received inbox part without a valid snapshotId.");
        }

        if (partial === null) {
          if (part.index !== 0) return resync(`Expected first inbox part index 0, received ${part.index}.`);
          if (part.last) {
            return Stream.succeed(commitSnapshot(wire, environmentId, frame.items, frame.unreadable));
          }
          partial = { snapshotId: part.snapshotId, nextIndex: 1, items: [...frame.items] };
          return Stream.empty;
        }

        if (part.snapshotId !== partial.snapshotId || part.index !== partial.nextIndex) {
          partial = null;
          return resync(`Out-of-order inbox part ${part.snapshotId}#${part.index}; resubscribing.`);
        }

        partial.items.push(...frame.items);
        partial.nextIndex += 1;
        if (!part.last) return Stream.empty;

        const completedItems = partial.items;
        partial = null;
        return Stream.succeed(commitSnapshot(wire, environmentId, completedItems, frame.unreadable));
      }),
    );
  });

const resilientInboxSnapshots = (
  wire: Wire,
  environmentId: string,
  maxConsecutiveRetries = MAX_CONSECUTIVE_RESUBSCRIBES,
): Stream.Stream<InboxSnapshot, unknown> => {
  const loop = (initialFailures: number): Stream.Stream<InboxSnapshot, unknown> => {
    let consecutiveFailures = initialFailures;
    return singleInboxSnapshotStream(wire, environmentId).pipe(
      Stream.tap(() => Effect.sync(() => { consecutiveFailures = 0; })),
      Stream.catch((error) => {
        if (!isRecoverableInboxError(error)) return Stream.fail(error);
        const nextAttempt = consecutiveFailures + 1;
        if (nextAttempt > maxConsecutiveRetries) return Stream.fail(error);
        const delayMs = backoffDelayMs(nextAttempt);
        const detail =
          error instanceof InboxResyncError || error instanceof Goat2SubscriptionError
            ? error.message
            : "inbox resync";
        return Stream.unwrap(
          Effect.gen(function* () {
            yield* Effect.logWarning(`GOAT 2 inbox resubscribing (attempt ${nextAttempt}): ${detail}`);
            const closed = yield* Effect.race(
              Effect.flip(wire.closed),
              Effect.sleep(`${delayMs} millis`).pipe(Effect.as(null)),
            );
            return closed !== null ? Stream.fail(closed) : loop(nextAttempt);
          }),
        );
      }),
    );
  };
  return loop(0);
};

const readInboxSnapshot = (wire: Wire): Effect.Effect<InboxSnapshot, unknown> =>
  Effect.gen(function* () {
    const hello = yield* wire.hello;
    const warm = getWarmSnapshot(wire);
    if (warm !== null) return warm;
    const head = yield* resilientInboxSnapshots(
      wire,
      hello.environmentId,
      ONE_SHOT_MAX_RESUBSCRIBES,
    ).pipe(Stream.take(1), Stream.runHead);
    if (Option.isNone(head)) {
      return yield* Effect.fail(
        new OrchestratorMcpFailure({
          code: "host_unavailable",
          message: "Inbox stream ended before delivering a snapshot.",
        }),
      );
    }
    return head.value;
  });

const matchesDecisionId = (raw: Goat2DecisionItem, targetId: string): boolean => {
  if (raw.id === targetId || raw.id.trim() === targetId) return true;
  if (raw.pending !== undefined && pendingDecisionId(raw.pending.threadId, raw.pending.requestId) === targetId) {
    return true;
  }
  return raw.dock !== undefined && pendingDecisionId(raw.dock.threadId, raw.dock.requestId) === targetId;
};

const parsePrefixedDecisionId = (
  id: string,
): { readonly threadId: string; readonly requestId: string } | null => {
  const isDecision = id.startsWith("decision:");
  const isPending = !isDecision && id.startsWith("pending:");
  if (!isDecision && !isPending) return null;
  const rest = id.slice(isDecision ? "decision:".length : "pending:".length);
  const sep = rest.indexOf(":");
  if (sep <= 0 || sep === rest.length - 1) return null;
  const rawThread = rest.slice(0, sep);
  const rawRequest = rest.slice(sep + 1);
  try {
    const threadId = trimNonEmpty(isPending ? decodeURIComponent(rawThread) : rawThread);
    const requestId = trimNonEmpty(isPending ? decodeURIComponent(rawRequest) : rawRequest);
    return threadId !== undefined && requestId !== undefined ? { threadId, requestId } : null;
  } catch {
    return null;
  }
};

const resolveRequestTarget = (
  raw: Goat2DecisionItem | undefined,
  inputId: string,
): { readonly threadId: string; readonly requestId: string } | null => {
  for (const source of [raw?.dock, raw?.pending]) {
    if (source === undefined) continue;
    const threadId = trimNonEmpty(source.threadId);
    const requestId = trimNonEmpty(source.requestId);
    if (threadId !== undefined && requestId !== undefined) return { threadId, requestId };
  }
  return parsePrefixedDecisionId(inputId) ?? (raw !== undefined ? parsePrefixedDecisionId(raw.id) : null);
};

const mapCommandErrorCode = (code: string): OrchestratorMcpFailureCode => {
  switch (code) {
    case "not_found": return "not_found";
    case "invalid_request": return "invalid_request";
    case "permission_denied": return "capability_denied";
    case "conflict": return "conflict";
    case "unavailable": return "host_unavailable";
    default: return "orchestration_error";
  }
};

const mapAnswerWireError = (error: unknown): OrchestratorMcpFailure => {
  if (error instanceof OrchestratorMcpFailure) return error;
  if (error instanceof Goat2CommandError) {
    return new OrchestratorMcpFailure({ code: mapCommandErrorCode(error.code), message: error.message });
  }
  if (error instanceof Goat2ResultUnknownError) {
    return new OrchestratorMcpFailure({
      code: "orchestration_error",
      reason: "outcome_unknown",
      mayHaveStarted: true,
      message: "Decision answer outcome is unknown after disconnect.",
    });
  }
  if (error instanceof Goat2WireClosedError) {
    return new OrchestratorMcpFailure({ code: "host_unavailable", message: error.reason || "Host connection is closed." });
  }
  if (error instanceof Goat2WireError) {
    return new OrchestratorMcpFailure({ code: "orchestration_error", message: error.message });
  }
  return new OrchestratorMcpFailure({
    code: "orchestration_error",
    message: error instanceof Error ? error.message : String(error),
  });
};

export function subscribeGoat2Decisions(wire: Wire, _input: unknown): Stream.Stream<DecisionFeed, unknown> {
  return Stream.unwrap(
    Effect.map(wire.hello, (hello) => {
      const entry = getOrCreateCache(wire);
      entry.activeSubscribers += 1;
      return resilientInboxSnapshots(wire, hello.environmentId).pipe(
        Stream.map((snapshot): DecisionFeed => ({
          items: projectOpenDecisions(snapshot.items, snapshot.environmentId),
        })),
        Stream.ensuring(Effect.sync(() => { entry.activeSubscribers = Math.max(0, entry.activeSubscribers - 1); })),
      );
    }),
  );
}

export function listGoat2Decisions(
  wire: Wire,
  input: DecisionListInput,
): Effect.Effect<DecisionListResult, unknown> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const requestedHosts: string[] = [];
    const seenHosts = new Set<string>();
    const addHost = (host: string | undefined) => {
      const trimmed = trimNonEmpty(host);
      if (trimmed !== undefined && !seenHosts.has(trimmed)) {
        seenHosts.add(trimmed);
        requestedHosts.push(trimmed);
      }
    };
    addHost(input.host);
    if (input.hosts !== undefined) for (const host of input.hosts) addHost(host);

    if (input.status !== undefined && input.status !== "open") {
      if (requestedHosts.length === 0) {
        return { items: [], unavailableHosts: [], truncated: false };
      }
      const snapshot = yield* readInboxSnapshot(wire);
      const unavailableHosts = requestedHosts
        .filter((host) => host !== hello.environmentId && !snapshotHasRemoteHost(snapshot.items, host))
        .map((host) => ({ host, code: "host_unavailable", message: FOREIGN_HOST_MESSAGE }));
      return { items: [], unavailableHosts, truncated: false };
    }

    const snapshot = yield* readInboxSnapshot(wire);
    // Note: without a fleet roster feed on this wire, remote host presence is inferred from forwarded inbox items.
    const unavailableHosts = requestedHosts
      .filter((host) => host !== hello.environmentId && !snapshotHasRemoteHost(snapshot.items, host))
      .map((host) => ({ host, code: "host_unavailable", message: FOREIGN_HOST_MESSAGE }));
    const filtered = projectOpenDecisions(snapshot.items, snapshot.environmentId, requestedHosts);
    const items = input.limit !== undefined ? filtered.slice(0, input.limit) : filtered;
    const truncated = input.limit !== undefined && filtered.length > input.limit;
    return { items, unavailableHosts, truncated };
  });
}

export function getGoat2Decision(
  wire: Wire,
  input: DecisionGetInput,
): Effect.Effect<V1DecisionItem, unknown> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const requestedHost = trimNonEmpty(input.host);
    const snapshot = yield* readInboxSnapshot(wire);
    const raw = findInboxDecision(snapshot.items, input.id, requestedHost, hello.environmentId);
    if (
      raw === undefined &&
      requestedHost !== undefined &&
      requestedHost !== hello.environmentId &&
      !snapshotHasRemoteHost(snapshot.items, requestedHost)
    ) {
      return yield* Effect.fail(foreignHostFailure(requestedHost));
    }
    const projected = raw !== undefined ? projectGoat2DecisionItem(raw, snapshot.environmentId) : null;
    if (projected === null) {
      return yield* Effect.fail(
        new OrchestratorMcpFailure({ code: "not_found", message: `Decision ${input.id} not found.` }),
      );
    }
    return projected;
  });
}

export function answerGoat2Decision(
  wire: Wire,
  input: DecisionAnswerInput,
): Effect.Effect<V1DecisionItem, unknown> {
  return Effect.gen(function* () {
    const hello = yield* wire.hello;
    const requestedHost = trimNonEmpty(input.host);
    const snapshot = yield* readInboxSnapshot(wire);
    const raw = findInboxDecision(snapshot.items, input.id, requestedHost, hello.environmentId);
    if (requestedHost !== undefined && requestedHost !== hello.environmentId && raw === undefined) {
      if (!snapshotHasRemoteHost(snapshot.items, requestedHost)) {
        return yield* Effect.fail(foreignHostFailure(requestedHost));
      }
      return yield* Effect.fail(
        new OrchestratorMcpFailure({ code: "not_found", message: `Decision ${input.id} not found.` }),
      );
    }
    if (raw?.truncated === true) {
      return yield* Effect.fail(
        new OrchestratorMcpFailure({
          code: "invalid_request",
          message: "Decision was truncated in the inbox; open its thread to answer it.",
        }),
      );
    }
    if (raw?.machine !== undefined && trimNonEmpty(raw.machine.nodeId) === undefined) {
      return yield* Effect.fail(new OrchestratorMcpFailure({
        code: "host_unavailable", message: "The remote decision has no machine node ID.",
      }));
    }

    const target = resolveRequestTarget(raw, input.id);
    if (target === null) {
      return yield* Effect.fail(
        new OrchestratorMcpFailure({
          code: "not_found",
          message: `Decision ${input.id} cannot be resolved to a thread request.`,
        }),
      );
    }

    let body: CommandBody;
    let answer: string;
    if (input.optionId !== undefined) {
      body = { type: "resolve_request", threadId: target.threadId, requestId: target.requestId, outcome: "decided", optionId: input.optionId, text: input.reason };
      answer = input.optionId;
    } else if (input.decision !== undefined) {
      body = { type: "resolve_request", threadId: target.threadId, requestId: target.requestId, outcome: input.decision, text: input.reason };
      answer = input.decision;
    } else if (input.answers !== undefined) {
      body = { type: "resolve_request", threadId: target.threadId, requestId: target.requestId, outcome: "answered", answers: input.answers as Record<string, JsonValue>, text: input.reason };
      answer = JSON.stringify(input.answers);
    } else {
      return yield* Effect.fail(
        new OrchestratorMcpFailure({
          code: "invalid_request",
          message: "Decision answer requires optionId, decision, or answers.",
        }),
      );
    }

    yield* wire.command(raw?.machine ? { ...body, machine: raw.machine } : body).pipe(Effect.mapError(mapAnswerWireError));

    const updatedAt = new Date().toISOString();
    const projected = raw !== undefined ? projectGoat2DecisionItem(raw, hello.environmentId) : null;
    if (projected !== null) {
      return { ...projected, status: "answered", answer, answeredBy: "person", updatedAt };
    }
    return Schema.decodeUnknownSync(V1DecisionItem)({
      id: input.id,
      source: input.optionId !== undefined ? "decision" : "pending_request",
      from: {
        environmentId: EnvironmentId.make(hello.environmentId),
        ...(requestedHost !== undefined && requestedHost !== hello.environmentId ? { host: requestedHost } : {}),
        threadId: target.threadId,
      },
      title: "Request",
      context: "",
      options: [],
      recommended: null,
      requiredProfile: "person",
      expiresAt: null,
      status: "answered",
      answer,
      answeredBy: "person",
      createdAt: updatedAt,
      updatedAt,
      humanRequired: true,
    });
  });
}

export const registerGoat2DecisionMethods = () => ({
  [WS_METHODS.decisionSubscribe]: (wire: Wire, input: unknown) => subscribeGoat2Decisions(wire, input),
  [WS_METHODS.decisionList]: (wire: Wire, input: unknown) => listGoat2Decisions(wire, input as DecisionListInput),
  [WS_METHODS.decisionGet]: (wire: Wire, input: unknown) => getGoat2Decision(wire, input as DecisionGetInput),
  [WS_METHODS.decisionAnswer]: (wire: Wire, input: unknown) => answerGoat2Decision(wire, input as DecisionAnswerInput),
});
