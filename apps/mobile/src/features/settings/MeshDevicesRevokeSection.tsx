// Paired phones & mesh computers 1-tap revocation section in Settings > Account.
// Calls `POST /api/account/devices/revoke` over Pen HTTP tunnel with confirmation dialog.
import { useAtomValue } from "@effect/atom-react";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";
import * as Option from "effect/Option";
import { useEffect, useMemo, useState } from "react";
import { Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { environmentSession } from "../../state/session";
import {
  revokeMeshDevice,
  type MobileFleetMachine as FleetMachine,
  type MobilePhoneRow as PhoneRow,
} from "../qr-approval/qrApprovalClient";
import { SettingsSection } from "./components/SettingsSection";
import { formatSettingsError } from "./components/settingsErrorCopy";

function phonePlatformLabel(platform: string, gt: SafeGTFn): string {
  switch (platform.trim().toLowerCase()) {
    case "ios":
      return gt("iOS");
    case "android":
      return gt("Android");
    default:
      return platform.trim() || gt("Mobile");
  }
}

export interface MeshDevicesRevokeDeps {
  readonly revokeMeshDevice: typeof revokeMeshDevice;
  readonly watchPhones?: (cb: (feed: { readonly phones: readonly PhoneRow[] | null }) => void) => () => void;
  readonly watchFleet?: (
    cb: (feed: { readonly snapshot: { readonly machines: readonly FleetMachine[] } | null }) => void,
  ) => () => void;
  readonly confirm?: typeof Dialog.confirm;
}

const DEFAULT_DEPS: MeshDevicesRevokeDeps = {
  revokeMeshDevice,
  confirm: Dialog.confirm,
};

export function MeshDevicesRevokeSection(props: {
  readonly environmentId: EnvironmentId;
  readonly target: Goat2PenConnectionTarget;
  readonly depsOverride?: Partial<MeshDevicesRevokeDeps>;
}) {
  const gt = useSafeGT();
  const deps = useMemo<MeshDevicesRevokeDeps>(
    () => ({ ...DEFAULT_DEPS, ...(props.depsOverride ?? {}) }),
    [props.depsOverride],
  );
  const transportSession = useAtomValue(
    environmentSession.transportSessionValueAtom(props.environmentId),
  );
  const client = Option.isSome(transportSession) ? transportSession.value.client : null;

  const [phones, setPhones] = useState<ReadonlyArray<PhoneRow>>([]);
  const [machines, setMachines] = useState<ReadonlyArray<FleetMachine>>([]);
  const [revokingKey, setRevokingKey] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    if (deps.watchPhones) {
      return deps.watchPhones((feed) => {
        if (feed.phones) setPhones(feed.phones);
      });
    }
    const candidate = client as
      | { readonly watchPhones?: (cb: (feed: { readonly phones: readonly PhoneRow[] | null }) => void) => () => void }
      | null;
    if (candidate && typeof candidate.watchPhones === "function") {
      return candidate.watchPhones((feed) => {
        if (feed.phones) setPhones(feed.phones);
      });
    }
    return undefined;
  }, [client, deps.watchPhones]);

  useEffect(() => {
    if (deps.watchFleet) {
      return deps.watchFleet((feed) => {
        if (feed.snapshot?.machines) setMachines(feed.snapshot.machines);
      });
    }
    const candidate = client as
      | {
          readonly watchFleet?: (
            cb: (feed: { readonly snapshot: { readonly machines: readonly FleetMachine[] } | null }) => void,
          ) => () => void;
        }
      | null;
    if (candidate && typeof candidate.watchFleet === "function") {
      return candidate.watchFleet((feed) => {
        if (feed.snapshot?.machines) setMachines(feed.snapshot.machines);
      });
    }
    return undefined;
  }, [client, deps.watchFleet]);

  const confirmAndRevoke = (entry: {
    readonly key: string;
    readonly name: string;
    readonly phoneId?: string;
    readonly nodeId?: string;
  }) => {
    if (revokingKey !== null) return;
    const confirmFn = deps.confirm ?? Dialog.confirm;
    confirmFn({
      title: gt("Revoke {name}", { name: entry.name }),
      message: gt(
        "Immediately revoke {name}'s keys and disconnect its active sessions? You can pair it again later if needed.",
        { name: entry.name },
      ),
      confirmText: gt("Revoke"),
      cancelText: gt("Cancel"),
      destructive: true,
      onConfirm: () => {
        setRevokingKey(entry.key);
        setError(null);
        setNotice(null);
        void deps
          .revokeMeshDevice(
            props.target,
            entry.phoneId
              ? { phoneId: entry.phoneId }
              : { nodeId: entry.nodeId, compromised: true },
          )
          .then(() => {
            if (entry.phoneId) {
              setPhones((prev) => prev.filter((p) => p.id !== entry.phoneId));
            } else if (entry.nodeId) {
              setMachines((prev) => prev.filter((m) => m.status.machine.nodeId !== entry.nodeId));
            }
            setNotice(gt("Revoked {name}.", { name: entry.name }));
          })
          .catch((err: unknown) => {
            setError(err instanceof Error ? err.message : gt("Could not revoke device."));
          })
          .finally(() => setRevokingKey(null));
      },
    });
  };

  const remoteMachines = machines.filter(
    (m) => m.status.machine.nodeId && m.status.machine.nodeId !== props.target.nodeId,
  );

  return (
    <SettingsSection title={gt("Paired devices")}>
      <View className="gap-3 p-4">
        <Text className="text-xs text-foreground-muted">
          {gt("1-tap revocation immediately removes a device and rotates account keys.")}
        </Text>

        {notice ? (
          <View className="rounded-xl border border-border bg-subtle p-3">
            <Text className="text-xs text-foreground">{notice}</Text>
          </View>
        ) : null}

        {error ? (
          <View className="border-t border-border-subtle pt-3">
            <Text accessibilityRole="alert" className="text-xs text-danger-foreground">
              {formatSettingsError(error, gt("Could not update paired devices."))}
            </Text>
          </View>
        ) : null}

        {phones.length === 0 && remoteMachines.length === 0 ? (
          <Text className="text-xs text-foreground-muted">
            {gt("No other paired phones or mesh computers listed.")}
          </Text>
        ) : (
          <View className="border-t border-border-subtle">
            {remoteMachines.map((machine, index) => {
              const nodeId = machine.status.machine.nodeId;
              const name = machine.status.machine.name.trim() || gt("Unnamed device");
              const key = `node:${nodeId}`;
              return (
                <View
                  key={key}
                  className={
                    index > 0
                      ? "flex-row items-center justify-between gap-3 border-t border-border-subtle py-3"
                      : "flex-row items-center justify-between gap-3 py-3"
                  }
                >
                  <View className="min-w-0 flex-1 gap-0.5">
                    <Text numberOfLines={1} className="font-goat-medium text-xs text-foreground">
                      {name}
                    </Text>
                    <Text numberOfLines={1} className="text-xs text-foreground-muted">
                      {gt("Mesh computer")}
                    </Text>
                  </View>
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel={gt("Revoke {name}", { name })}
                    disabled={revokingKey !== null}
                    onPress={() => confirmAndRevoke({ key, name, nodeId })}
                    className="min-h-11 items-center justify-center rounded-xl border border-danger-border bg-card px-3.5 py-2 active:opacity-75"
                  >
                    <Text className="font-goat-medium text-xs text-danger-foreground">
                      {revokingKey === key ? gt("Revoking…") : gt("Revoke")}
                    </Text>
                  </Pressable>
                </View>
              );
            })}

            {phones.map((phone, index) => {
              const key = `phone:${phone.id}`;
              const platformLabel = phonePlatformLabel(phone.platform, gt);
              return (
                <View
                  key={key}
                  className={
                    remoteMachines.length > 0 || index > 0
                      ? "flex-row items-center justify-between gap-3 border-t border-border-subtle py-3"
                      : "flex-row items-center justify-between gap-3 py-3"
                  }
                >
                  <View className="min-w-0 flex-1 gap-0.5">
                    <Text numberOfLines={1} className="font-goat-medium text-xs text-foreground">
                      {phone.name}
                    </Text>
                    <Text numberOfLines={1} className="text-xs text-foreground-muted">
                      {platformLabel + " · " + (phone.connected ? gt("Connected") : gt("Paired phone"))}
                    </Text>
                  </View>
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel={gt("Revoke {name}", { name: phone.name })}
                    disabled={revokingKey !== null}
                    onPress={() =>
                      confirmAndRevoke({ key, name: phone.name, phoneId: phone.id })
                    }
                    className="min-h-11 items-center justify-center rounded-xl border border-danger-border bg-card px-3.5 py-2 active:opacity-75"
                  >
                    <Text className="font-goat-medium text-xs text-danger-foreground">
                      {revokingKey === key ? gt("Revoking…") : gt("Revoke")}
                    </Text>
                  </Pressable>
                </View>
              );
            })}
          </View>
        )}
      </View>
    </SettingsSection>
  );
}
