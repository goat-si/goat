import { Goat2MachineIdentity } from "@goat/client-runtime/goat2/machine-identity";
import * as Crypto from "expo-crypto";
import { PenPairingBusyError } from "./penPairing";

const machines = async () => (await import("./penPairingPlatform")).getMobilePenMachines();

export const mobileGoat2MachineIdentity = Goat2MachineIdentity.of({
  completeMachineIdentity: async (nodeId, identity) => {
    await (await machines()).completeMachineIdentity(nodeId, identity);
  },
  noteMachineSession: async (nodeId, phoneKeyRef, deviceId) =>
    (await machines()).noteMachineSession(nodeId, phoneKeyRef, deviceId),
  notePushTarget: async (environmentId, phoneKeyRef, push) => {
    const { notePenPushTarget } = await import("../features/agent-awareness/penPushRuntime");
    await notePenPushTarget(environmentId, phoneKeyRef, push);
  },
  fetchHttp: async (input, init, target) => {
    const { penAwareFetch } = await import("./penHttpTunnel");
    return penAwareFetch(input, init, globalThis.fetch, { target });
  },
  isBusyError: (error) => error instanceof PenPairingBusyError,
  // Read at call time: tests mock expo-crypto without randomUUID, and the module must still load.
  newId: () => Crypto.randomUUID(),
});
