// The container of Settings › machine › Direct connection (Part 8 TS-4): reads the paired Pen machine, the path its
// sessions took (penPaths), the device network, this phone's Tailscale presence and the computer's host_status, and
// hands them to DirectConnectionView. Shown only for a machine paired over Pen 2.
import {
  MAX_MANUAL_DIRECT_ROUTES,
  classifyDirectCandidate,
  diagnoseDirect,
  directModeOf,
  parseManualDirectRoute,
} from "@goat2/client";
import type { LanConnectionsStatus } from "@goat2/client";
import type { EnvironmentId } from "@goat/contracts";
import { AsyncResult } from "effect/reactivity";
import * as Network from "expo-network";
import { useCallback, useEffect, useState, useSyncExternalStore } from "react";

import { MAX_MANUAL_DIRECT_NAMES, penMachineDirect, type PenMachine } from "../../connection/penMachines";
import { getMobilePenMachines } from "../../connection/penPairingPlatform";
import { penPaths } from "../../connection/penPaths";
import { useSafeGT } from "../../i18n/safeGT";
import { readHostLanConnectionsCommand } from "../../state/hostLanConnections";
import { useAtomCommand } from "../../state/use-atom-command";
import { DirectConnectionView, type DirectRoute, type RouteRefusal } from "./DirectConnectionView";

const NO_NODE = () => () => {};

/** The port a typed route without one gets: the port the machine's paired addresses use, else Pen's (Dev: 47022). */
function defaultPort(machine: PenMachine): number {
  for (const route of penMachineDirect(machine)) {
    const port = Number(route.slice(route.lastIndexOf(":") + 1));
    if (Number.isInteger(port) && port > 0) return port;
  }
  return 47021;
}

export function DirectConnectionSection(props: {
  readonly environmentId: EnvironmentId;
  readonly machineLabel: string;
  readonly connected: boolean;
  readonly onReconnect: () => void;
}) {
  const gt = useSafeGT();
  const [machine, setMachine] = useState<PenMachine | null>(null);
  const [hostLan, setHostLan] = useState<LanConnectionsStatus | null | undefined>(undefined);
  const [phoneTailnet, setPhoneTailnet] = useState<boolean | null>(null);
  const [tryingDirect, setTryingDirect] = useState(false);
  const network = Network.useNetworkState();
  const readLan = useAtomCommand(readHostLanConnectionsCommand, { reportFailure: false });
  const nodeId = machine?.nodeId ?? null;
  const path = useSyncExternalStore(
    nodeId === null ? NO_NODE : penPaths.subscribe,
    () => (nodeId === null ? null : penPaths.get(nodeId)),
  );

  const loadMachine = useCallback(async () => {
    const machines = await getMobilePenMachines();
    const found = (await machines.list()).find((entry) => entry.environmentId === props.environmentId) ?? null;
    setMachine(found);
  }, [props.environmentId]);
  useEffect(() => {
    void loadMachine().catch(() => setMachine(null));
  }, [loadMachine]);

  // The computer's mode and this phone's Tailscale presence, read again whenever the path changes.
  const pathAt = path?.at ?? 0;
  useEffect(() => {
    let live = true;
    if (props.connected) {
      void readLan({ environmentId: props.environmentId, input: {} }).then(
        (result) => {
          if (!live) return;
          const value = AsyncResult.isSuccess(result) ? result.value : { known: false as const };
          setHostLan(value.known ? value.lan : undefined);
        },
        () => live && setHostLan(undefined),
      );
    } else {
      setHostLan(undefined);
    }
    void import("@goat/mobile-pen-native")
      .then((Pen) => Pen.localTailnet())
      .then(
        (value) => live && setPhoneTailnet(value),
        () => live && setPhoneTailnet(null),
      );
    return () => {
      live = false;
    };
  }, [props.connected, props.environmentId, pathAt, readLan]);

  if (machine === null || path === null) return null;
  const candidates = penMachineDirect(machine);
  const diagnosis = diagnoseDirect({
    deviceOnline: network.isConnected ?? null,
    connected: props.connected && path.connected,
    path: path.path,
    candidates,
    hasRelays: machine.relays.length > 0,
    phoneTailnet,
    hostMode: directModeOf(hostLan ?? null),
    failure: path.failure,
  });
  const manual = machine.manualDirect ?? [];
  const routes: DirectRoute[] = candidates.map((route) => ({ route, added: manual.includes(route) }));

  const save = async (next: readonly string[]): Promise<RouteRefusal | null> => {
    try {
      const machines = await getMobilePenMachines();
      setMachine(await machines.setManualDirect(machine.nodeId, next));
      return null;
    } catch {
      return "save";
    }
  };
  const onAddRoute = async (input: string): Promise<RouteRefusal | null> => {
    const parsed = parseManualDirectRoute(input, defaultPort(machine));
    if (!parsed.ok) return parsed.reason;
    if (candidates.includes(parsed.route)) return "duplicate";
    const names = manual.filter((route) => classifyDirectCandidate(route) === "magicdns").length;
    if (manual.length >= MAX_MANUAL_DIRECT_ROUTES || (parsed.kind === "magicdns" && names >= MAX_MANUAL_DIRECT_NAMES)) return "limit";
    return save([...manual, parsed.route]);
  };
  const onTryDirect = () => {
    setTryingDirect(true);
    void import("@goat/mobile-pen-native")
      .then((Pen) => Pen.forgetNodeRelayWinner(machine.nodeId))
      .catch(() => undefined)
      .then(() => {
        setTryingDirect(false);
        props.onReconnect();
      });
  };

  return (
    <DirectConnectionView
      gt={gt}
      machine={props.machineLabel}
      diagnosis={diagnosis}
      hostLan={hostLan}
      routes={routes}
      canTryDirect={props.connected && path.connected && path.path === "relay" && candidates.length > 0}
      tryingDirect={tryingDirect}
      onTryDirect={onTryDirect}
      onAddRoute={onAddRoute}
      onRemoveRoute={(route) => void save(manual.filter((entry) => entry !== route))}
    />
  );
}
