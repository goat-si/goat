// S5c-C2 (PRD v3 §2.4 B1-B3) on the phone: reads and sends the S5c-C1b bot model policy through the session's goat2.*
// methods (client-runtime goat2/botModelPolicyMethods.ts), the way goat2.phoneCapabilities is read. A session without
// them (a GOAT 1 server, or a GOAT 2 host before this build) reads as "no policy" and shows nothing.
import { BOT_CHAT_UNAVAILABLE, replyOverrideClientRequestId } from "@goat2/client-runtime/goatBot";
import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import {
  GOAT2_BOT_MODEL_POLICY_METHODS,
  policyThreadFacts,
  type Goat2BotBackups,
  type Goat2PolicyCommandResult,
  type Goat2ReplyOverrideInput,
  type PolicyApprovedFallback,
  type PolicyThreadFacts,
} from "@goat2/client/bot-model-policy";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { RegistryContext } from "@effect/atom-react";
import { useContext, useEffect, useState } from "react";

import { connectionAtomRuntime } from "../../connection/runtime";
import { mobileThreadBotChat } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { keepReplyOverrideOwner, releaseReplyOverrideOwner } from "./replyOverrideOwner";
import { captureThreadPoolOwner } from "./mobilePoolOwner";

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

/** Calls one goat2.botModelPolicy.* method on the environment's session; null when the session has none. */
export const callGoat2BotModelPolicyCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "bot model policy",
  execute: Effect.fn("MobileBotModelPolicy.call")(function* (input: { readonly method: string; readonly payload?: unknown }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return null;
    const method = (session.value.client as unknown as DynamicClient)[input.method];
    if (typeof method !== "function") return null;
    return yield* method(input.payload).pipe(Effect.catch(() => Effect.succeed(null)));
  }),
});

const EMPTY_FACTS: PolicyThreadFacts = policyThreadFacts([]);
const UNREACHABLE: Goat2PolicyCommandResult = { ok: false, message: "Couldn't reach the computer. Try again.", unavailable: null };

function asResult(value: unknown): Goat2PolicyCommandResult {
  if (typeof value !== "object" || value === null || !("ok" in value)) return UNREACHABLE;
  return value as Goat2PolicyCommandResult;
}

export interface MobileBotModelPolicy {
  /** host_status.botModelPolicy: null until the session answered. */
  readonly supported: boolean | null;
  readonly facts: PolicyThreadFacts;
  readonly replyOverride: (input: Goat2ReplyOverrideInput) => Promise<Goat2PolicyCommandResult>;
  readonly resend: (threadId: string, requestId: string) => Promise<Goat2PolicyCommandResult>;
}

/** The policy facts of one bot thread, kept current while mounted, and the dock's two commands. */
export function useMobileBotModelPolicy(environmentId: EnvironmentId | null, threadId: string | null): MobileBotModelPolicy {
  const call = useAtomCommand(callGoat2BotModelPolicyCommand, { reportFailure: false });
  const registry = useContext(RegistryContext);
  const [supported, setSupported] = useState<boolean | null>(null);
  const [watched, setWatched] = useState<{ readonly key: string; readonly facts: PolicyThreadFacts } | null>(null);
  const key = environmentId !== null && threadId !== null ? environmentId + "\u0000" + threadId : null;
  // oxlint-disable-next-line goat/react-effect-budget -- holds the session's thread watch (goat2.botModelPolicy.watchThread) while this chat shows.
  useEffect(() => {
    if (environmentId === null || threadId === null || key === null) return;
    let live = true;
    let stop: (() => void) | null = null;
    void call({ environmentId, input: { method: GOAT2_BOT_MODEL_POLICY_METHODS.status } }).then((r) => {
      if (live) setSupported(AsyncResult.isSuccess(r) ? r.value === true : false);
    });
    void call({
      environmentId,
      input: {
        method: GOAT2_BOT_MODEL_POLICY_METHODS.watchThread,
        payload: { threadId, onChange: (facts: PolicyThreadFacts, resolvedClientRequestId?: string) => {
          if (resolvedClientRequestId) void releaseReplyOverrideOwner(threadId, resolvedClientRequestId);
          if (live) setWatched({ key, facts });
        } },
      },
    }).then((r) => {
      const handle = AsyncResult.isSuccess(r) ? (r.value as { facts: PolicyThreadFacts; stop: () => void } | null) : null;
      if (!handle) return;
      if (!live) {
        handle.stop();
        return;
      }
      stop = handle.stop;
      setWatched({ key, facts: handle.facts });
    });
    return () => {
      live = false;
      stop?.();
    };
  }, [call, environmentId, threadId, key]);
  const replyOverride = async (input: Goat2ReplyOverrideInput) => {
    if (environmentId === null) return UNREACHABLE;
    const owner = await keepReplyOverrideOwner(
      input.threadId, input.clientRequestId, captureThreadPoolOwner(environmentId),
    ).catch(() => null);
    const botChat = mobileThreadBotChat(registry, environmentId, input.threadId, owner);
    if (botChat === null) return { ok: false, message: BOT_CHAT_UNAVAILABLE, unavailable: null } as const;
    const r = await call({ environmentId, input: {
      method: GOAT2_BOT_MODEL_POLICY_METHODS.replyOverride, payload: { ...input, botChat },
    } });
    const result = AsyncResult.isSuccess(r) ? asResult(r.value) : UNREACHABLE;
    if (result.ok && input.requestId) await releaseReplyOverrideOwner(input.threadId, input.clientRequestId);
    return result;
  };
  const facts = watched !== null && watched.key === key ? watched.facts : EMPTY_FACTS;
  const resend = async (thread: string, requestId: string) => {
    if (environmentId === null) return UNREACHABLE;
    const r = await call({ environmentId, input: { method: GOAT2_BOT_MODEL_POLICY_METHODS.resend, payload: { threadId: thread, requestId } } });
    const result = AsyncResult.isSuccess(r) ? asResult(r.value) : UNREACHABLE;
    if (result.ok && threadId === thread && facts.refusal?.requestId === requestId) {
      await releaseReplyOverrideOwner(thread, replyOverrideClientRequestId(facts.refusal.runId));
    }
    return result;
  };
  return { supported, facts, replyOverride, resend };
}

export interface MobileBotBackups {
  readonly loaded: boolean;
  readonly backups: Goat2BotBackups | null;
  readonly save: (list: ReadonlyArray<PolicyApprovedFallback>) => Promise<Goat2PolicyCommandResult>;
}

/** A bot's backup models as its host keeps them, and update_bot for a new list (on a host with the policy only). */
export function useMobileBotBackups(environmentId: EnvironmentId | null, botId: string | null): MobileBotBackups {
  const call = useAtomCommand(callGoat2BotModelPolicyCommand, { reportFailure: false });
  const [read, setRead] = useState<{ readonly key: string; readonly backups: Goat2BotBackups | null } | null>(null);
  const [revision, setRevision] = useState(0);
  const key = environmentId !== null && botId !== null ? environmentId + "\u0000" + botId + "\u0000" + revision : null;
  // oxlint-disable-next-line goat/react-effect-budget -- reads the bot's backups from the session once per bot and after each save.
  useEffect(() => {
    if (environmentId === null || botId === null || key === null) return;
    let live = true;
    void call({ environmentId, input: { method: GOAT2_BOT_MODEL_POLICY_METHODS.approvedFallbacks, payload: { botId } } }).then((r) => {
      if (live) setRead({ key, backups: AsyncResult.isSuccess(r) ? (r.value as Goat2BotBackups | null) : null });
    });
    return () => {
      live = false;
    };
  }, [call, environmentId, botId, key]);
  const save = async (list: ReadonlyArray<PolicyApprovedFallback>) => {
    if (environmentId === null || botId === null) return UNREACHABLE;
    const r = await call({ environmentId, input: { method: GOAT2_BOT_MODEL_POLICY_METHODS.setApprovedFallbacks, payload: { botId, approvedFallbacks: list } } });
    const result = AsyncResult.isSuccess(r) ? asResult(r.value) : UNREACHABLE;
    if (result.ok) setRevision((n) => n + 1);
    return result;
  };
  const current = read !== null && read.key === key ? read : null;
  return { loaded: current !== null, backups: current?.backups ?? null, save };
}
