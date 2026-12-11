import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { Atom } from "effect/reactivity";
import { useEffect, useState } from "react";

import { serverEnvironment } from "../../state/server";
import { environmentSession } from "../../state/session";
import { isGoat2HostMemoryAvailable, isMemoryReachable } from "./memoryReachability.logic";

/** Same host method the phone capability state reads: phone_hello's list, with no wire frame. */
const PHONE_CAPABILITIES_METHOD = "goat2.phoneCapabilities";

type PhoneCapabilitiesClient = Partial<
  Record<typeof PHONE_CAPABILITIES_METHOD, (payload?: unknown) => Effect.Effect<unknown, unknown>>
>;

const EMPTY_CAPABILITIES: ReadonlyArray<string> = [];

const NO_CONNECTION_ATOM = Atom.make(Option.none()).pipe(
  Atom.withLabel("mobile-memory-reachability:no-connection"),
);

/**
 * Reads phone capabilities from the live GOAT 2 session, like the GOAT 2 Memory screen reaches its
 * client. A reconnect brings a new client, which is read again; until then the list is empty.
 */
function useGoat2SessionPhoneCapabilities(
  environmentId: EnvironmentId | null,
  enabled: boolean,
): ReadonlyArray<string> {
  const rpc = useAtomValue(
    enabled && environmentId !== null
      ? environmentSession.transportSessionValueAtom(environmentId)
      : NO_CONNECTION_ATOM,
  );
  const client: unknown = Option.getOrNull(rpc)?.client ?? null;
  const [read, setRead] = useState<{
    readonly client: unknown;
    readonly capabilities: ReadonlyArray<string>;
  } | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Read the capability list once per live session client.
  useEffect(() => {
    if (client === null) return;
    const method = (client as PhoneCapabilitiesClient)[PHONE_CAPABILITIES_METHOD];
    if (typeof method !== "function") {
      setRead({ client, capabilities: EMPTY_CAPABILITIES });
      return;
    }
    let active = true;
    void Effect.runPromise(
      method(undefined).pipe(
        Effect.map((value) =>
          Array.isArray(value)
            ? value.filter((item): item is string => typeof item === "string")
            : EMPTY_CAPABILITIES,
        ),
        Effect.catch(() => Effect.succeed(EMPTY_CAPABILITIES)),
      ),
    ).then((capabilities) => {
      if (active) setRead({ client, capabilities });
    });
    return () => {
      active = false;
    };
  }, [client]);
  return client !== null && read !== null && read.client === client
    ? read.capabilities
    : EMPTY_CAPABILITIES;
}

function useGoat2PhoneMemoryInput(environmentId: EnvironmentId | null) {
  const prepared = useAtomValue(
    environmentId === null
      ? NO_CONNECTION_ATOM
      : environmentSession.preparedConnectionValueAtom(environmentId),
  );
  const isGoat2Pen =
    Option.isSome(prepared) && prepared.value?.target?._tag === "Goat2PenConnectionTarget";
  // Only a GOAT 2 route reads phone capabilities; v1 hosts never call the method.
  const phoneCapabilities = useGoat2SessionPhoneCapabilities(environmentId, isGoat2Pen);
  return { isGoat2Pen, phoneCapabilities };
}

/** True when a GOAT 2 host serves memory to this phone (it advertises host_memory). */
export function useGoat2HostMemory(environmentId: EnvironmentId | null): boolean {
  return isGoat2HostMemoryAvailable(useGoat2PhoneMemoryInput(environmentId));
}

/** True when the Memory screen can be opened for this environment, on a v1 or a GOAT 2 host. */
export function useMemoryReachable(environmentId: EnvironmentId | null): boolean {
  const config = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const goat2 = useGoat2PhoneMemoryInput(environmentId);
  return isMemoryReachable({ capabilities: config?.environment.capabilities, ...goat2 });
}

/**
 * Renders nothing; reports whether one environment's GOAT 2 host serves memory. Lists that check
 * many environments mount one probe per environment instead of calling hooks in a loop.
 */
export function Goat2HostMemoryProbe({
  environmentId,
  onChange,
}: {
  readonly environmentId: EnvironmentId;
  readonly onChange: (environmentId: EnvironmentId, available: boolean) => void;
}) {
  const available = useGoat2HostMemory(environmentId);
  // oxlint-disable-next-line goat/react-effect-budget -- Report this environment to the list that mounted the probe.
  useEffect(() => {
    onChange(environmentId, available);
    return () => onChange(environmentId, false);
  }, [environmentId, available, onChange]);
  return null;
}
