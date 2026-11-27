import { useAtomValue } from "@effect/atom-react";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { createEnvironmentRpcSubscriptionAtomFamily } from "@goat/client-runtime/state/runtime";
import { WS_METHODS } from "@goat/contracts";
import { Option } from "effect";
import { AsyncResult, Atom } from "effect/reactivity";
import { connectionAtomRuntime } from "../../connection/runtime";
import { environmentPresentations } from "../../state/presentation";

const subscribe = createEnvironmentRpcSubscriptionAtomFamily(connectionAtomRuntime, {
  label: "project Super rooms",
  tag: WS_METHODS.superRoomDirectory,
});

const directory = Atom.make((get) => {
  const configs = get(environmentPresentations.serverConfigsAtom);
  return [...configs].flatMap(([environmentId, config]) => {
    if (!config.environment.capabilities.superRoomDirectory) return [];
    const snapshot = get(subscribe({ environmentId, input: {} }));
    return (Option.getOrUndefined(AsyncResult.value(snapshot)) ?? []).map((room) => ({
      ...room,
      environmentId,
    }));
  });
});
const memberKeys = Atom.make(
  (get) =>
    new Set(
      get(directory).flatMap((room) =>
        room.memberThreadIds.map((id) => scopedThreadKey(scopeThreadRef(room.environmentId, id))),
      ),
    ),
);

export const useSuperRooms = () => useAtomValue(directory);
export const useSuperRoomMemberKeys = () => useAtomValue(memberKeys);
