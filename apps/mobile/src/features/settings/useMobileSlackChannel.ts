// Settings › Channels (Slack) on the phone: reads Slack on a computer through the session's goat2.slackChannel.*
// methods, the way goat2.botModelPolicy.* is read (useMobileBotModelPolicy.ts). Nothing goes to a host whose phone
// socket does not serve slack_channel; every op answers with the connection's new state, which replaces the shown one.
import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import {
  GOAT2_SLACK_CHANNEL_METHODS,
  type Goat2SlackAvailability,
  type Goat2SlackOpResult,
} from "@goat2/client/slack-channel";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { useEffect, useState } from "react";

import { connectionAtomRuntime } from "../../connection/runtime";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironments } from "../../state/environments";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  isMobileSlackPhoneOp,
  mobileSlackAvailabilityState,
  mobileSlackReadyState,
  type MobileSlackPhoneOp,
  type MobileSlackState,
} from "./mobileSlackChannel";

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

/** Calls one goat2.slackChannel.* method on the environment's session; null when the session has none. */
export const callGoat2SlackChannelCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "slack channel",
  execute: Effect.fn("MobileSlackChannel.call")(function* (input: { readonly method: string; readonly payload?: unknown }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return null;
    const method = (session.value.client as unknown as DynamicClient)[input.method];
    if (typeof method !== "function") return null;
    return yield* method(input.payload).pipe(Effect.catch(() => Effect.succeed(null)));
  }),
});

function makeSlackUnreachable(message: string): Goat2SlackOpResult {
  return { ok: false, reason: "unreachable", message };
}

function makeSlackDesktopOnly(message: string): Goat2SlackOpResult {
  return { ok: false, reason: "desktop_only", message };
}

function asOpResult(value: unknown, unreachable: Goat2SlackOpResult): Goat2SlackOpResult {
  return typeof value === "object" && value !== null && "ok" in value ? (value as Goat2SlackOpResult) : unreachable;
}

function asAvailability(value: unknown): Goat2SlackAvailability | null {
  return value === "phone" || value === "desktop_only" || value === "unsupported" ? value : null;
}

export interface MobileSlackChannel {
  readonly state: MobileSlackState | null;
  /** Reads Slack on the computer again. */
  readonly refresh: () => void;
  /** Sends one phone-safe op; a success replaces the shown state with the connection it answers with. */
  readonly run: (op: MobileSlackPhoneOp) => Promise<Goat2SlackOpResult>;
}

/** Slack on one computer (the GOAT Bot's home), read while mounted and after each refresh. */
export function useMobileSlackChannel(environmentId: EnvironmentId | null): MobileSlackChannel {
  const gt = useSafeGT();
  const call = useAtomCommand(callGoat2SlackChannelCommand, { reportFailure: false });
  const { presentationById } = useEnvironments();
  const presentation = environmentId === null ? undefined : presentationById.get(environmentId);
  const computer =
    presentation?.entry.target.label ?? (environmentId === null ? "" : gt("Saved machine"));
  const unreachableMessage = gt("Couldn't reach the computer. Try again.");
  const desktopOnlyMessage = gt(
    "Slack tokens and Disconnect are in the GOAT desktop app: Settings › Channels › Slack.",
  );
  const connected = presentation?.connection.phase === "connected";
  const serverHasSlack = presentation?.serverConfig?.environment.capabilities.slackChannel === true;
  const [revision, setRevision] = useState(0);
  const [read, setRead] = useState<{ readonly key: string; readonly state: MobileSlackState } | null>(null);
  const key = environmentId === null ? null : environmentId + "\u0000" + String(connected) + "\u0000" + String(revision);
  // oxlint-disable-next-line goat/react-effect-budget -- reads Slack on the computer when it, its connection or a refresh changes.
  useEffect(() => {
    if (environmentId === null || key === null || !connected) return;
    let live = true;
    const unreachable = makeSlackUnreachable(unreachableMessage);
    void call({ environmentId, input: { method: GOAT2_SLACK_CHANNEL_METHODS.availability } })
      .then((availability) => {
        const next = mobileSlackAvailabilityState(
          computer,
          AsyncResult.isSuccess(availability) ? asAvailability(availability.value) : null,
          serverHasSlack,
        );
        if (next !== "read_settings") return next;
        return call({ environmentId, input: { method: GOAT2_SLACK_CHANNEL_METHODS.op, payload: { op: "get_settings" } } }).then(
          (answer): MobileSlackState => {
            const result = AsyncResult.isSuccess(answer) ? asOpResult(answer.value, unreachable) : unreachable;
            return result.ok ? mobileSlackReadyState(computer, result.result) : { kind: "error", computer, message: result.message };
          },
        );
      })
      .then((state) => {
        if (live) setRead({ key, state });
      });
    return () => {
      live = false;
    };
  }, [call, environmentId, key, connected, computer, serverHasSlack, unreachableMessage]);

  const state: MobileSlackState | null =
    environmentId === null
      ? { kind: "no_computer" }
      : !connected
        ? { kind: "offline", computer }
        : read !== null && read.key === key
          ? read.state
          : { kind: "checking", computer };

  const run = async (op: MobileSlackPhoneOp): Promise<Goat2SlackOpResult> => {
    const unreachable = makeSlackUnreachable(unreachableMessage);
    if (environmentId === null || key === null) return unreachable;
    // The phone socket refuses token ops (phone.rs slack_channel_policy); never send one, whatever the caller.
    if (!isMobileSlackPhoneOp(op)) return makeSlackDesktopOnly(desktopOnlyMessage);
    const answer = await call({ environmentId, input: { method: GOAT2_SLACK_CHANNEL_METHODS.op, payload: op } });
    const result = AsyncResult.isSuccess(answer) ? asOpResult(answer.value, unreachable) : unreachable;
    if (result.ok) setRead({ key, state: mobileSlackReadyState(computer, result.result) });
    return result;
  };

  return { state, refresh: () => setRevision((n) => n + 1), run };
}

