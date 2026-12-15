// Settings › machine › Direct connection (Part 8 TS-4): how this phone reaches a paired GOAT 2 computer without a relay.
// The five classes of @goat2/client diagnoseDirect, the computer's own direct mode as its host_status reports it (read
// only: the phone router refuses update_settings, and a phone choosing Off could cut its own only path), and the routes
// this phone dials, with the ones a person adds here. Web parity: TS-2 DirectModeRow (apps/web/src/settings/machines).
import {
  DIRECT_MODES,
  classifyDirectCandidate,
  directModeNotes,
  directModeOf,
  type DirectDiagnosis,
  type DirectMode,
  type DirectModeNote,
  type LanConnectionsStatus,
  type ManualRouteRefusal,
} from "@goat2/client";

import { useState } from "react";
import { Pressable, View } from "react-native";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import type { ZeroDirectCause } from "../../connection/zeroDirectCause";
import type { SafeGTFn } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { SettingsSection } from "./components/SettingsSection";

export interface DirectRoute {
  readonly route: string;
  readonly added: boolean;
}

/** Why a route was not taken: a parse refusal, a duplicate, the limits, or a failed save. */
export type RouteRefusal = ManualRouteRefusal | "duplicate" | "limit" | "save";

export interface DirectConnectionViewProps {
  readonly gt: SafeGTFn;
  readonly machine: string;
  readonly diagnosis: DirectDiagnosis | null;
  /** The computer's lanConnections: undefined while unknown (not connected or no status yet), null without the switch. */
  readonly hostLan: LanConnectionsStatus | null | undefined;
  readonly routes: ReadonlyArray<DirectRoute>;
  readonly canTryDirect: boolean;
  readonly tryingDirect: boolean;
  readonly onTryDirect: () => void;
  /** Saves a typed route; answers why it was refused, or null once saved. */
  readonly onAddRoute: (input: string) => Promise<RouteRefusal | null>;
  readonly onRemoveRoute: (route: string) => void;
  /** Why no direct path was found, when the phone can tell (zeroDirectCause). */
  readonly zeroDirect?: ZeroDirectCause | null;
  /** The live session's path; null while none is live or native cannot tell. */
  readonly activePath?: "direct" | "relay" | null;
  /** The relay hosts this phone dials for the machine (which one carries the session is not known). */
  readonly relays?: ReadonlyArray<string>;
}

const DIAGNOSIS_ICON: Record<DirectDiagnosis["kind"], AppSymbolName> = {
  direct: "bolt",
  "relay-only": "cloud",
  "tailnet-unreachable": "point.3.connected.trianglepath.dotted",
  "auth-mismatch": "lock.shield",
  offline: "wifi.slash",
};

function diagnosisTitle(gt: SafeGTFn, diagnosis: DirectDiagnosis | null): string {
  switch (diagnosis?.kind) {
    case "direct":
      return gt("Connected directly");
    case "relay-only":
      return gt("Through a relay");
    case "tailnet-unreachable":
      return gt("Tailnet not reachable");
    case "auth-mismatch":
      return gt("Not accepted by this computer");
    case "offline":
      return gt("Offline");
    default:
      return gt("Checking the connection…");
  }
}

function diagnosisDetail(gt: SafeGTFn, diagnosis: DirectDiagnosis | null, machine: string): string | null {
  switch (diagnosis?.reason) {
    case "direct":
      return gt("This phone reaches {machine} over your tailnet or local network, without a relay.", { machine });
    case "no-candidates":
      return gt("{machine} gave this phone no direct address. Add a direct address below, or turn on direct connections on the computer.", { machine });
    case "host-off":
      return gt("{machine} has direct connections off (relay only).", { machine });
    case "phone-tailnet-off":
      return gt("This phone shows no Tailscale address. Turn on Tailscale on this phone to connect directly.");
    case "relay-first":
      return gt("The relay answered first. Try a direct connection now, or wait for the next network change.");
    case "machine-silent":
      return gt("{machine} did not answer on its tailnet addresses. Check that Tailscale runs on both devices and that GOAT is open on {machine}.", { machine });
    case "not-listed":
      return gt("{machine} no longer lists this phone. Pair it again from Settings › Machines › Devices that can connect › Pair a device on {machine}.", { machine });
    case "not-admitted":
      return gt("{machine} refused this phone. GOAT there may not be running, or this phone is no longer listed.", { machine });
    case "phone-offline":
      return gt("This phone has no network connection.");
    case "goat-not-running":
      return gt("GOAT is not running on {machine} right now (it quit, or is updating or restarting).", { machine });
    case "machine-offline":
      return gt("{machine} is not connected to its relay, and no direct address answered.", { machine });
    case "machine-unreachable":
      return gt("No path reached {machine}. Check that both devices are on the same network or tailnet.", { machine });
    default:
      return null;
  }
}

function modeLabel(gt: SafeGTFn, mode: DirectMode): string {
  if (mode === "off") return gt("Off (relay only)");
  if (mode === "tailnet") return gt("Tailnet direct");
  return gt("LAN + Tailnet");
}

function zeroDirectText(gt: SafeGTFn, cause: ZeroDirectCause, machine: string): string {
  switch (cause) {
    case "lan_mode_off":
      return gt("{machine} has LAN connections off, so this phone cannot reach it on the local network. Choose LAN + Tailnet on {machine}.", { machine });
    case "permission_denied":
      return gt("GOAT cannot look for {machine} on this network: Local Network access is off. Turn it on in iOS Settings › GOAT.", { machine });
    case "mdns_not_found":
      return gt("This phone did not find {machine} on this network. Check that both are on the same Wi-Fi and that GOAT is open on {machine}.", { machine });
    case "timeout":
      return gt("This phone found {machine} on this network, but it did not answer in time.", { machine });
  }
}

function noteText(gt: SafeGTFn, note: DirectModeNote, machine: string): string {
  switch (note.kind) {
    case "relay-only":
      return gt("Windows is relay only.");
    case "relayless":
      return gt("No relay can reach this computer, so other machines and phones reach it directly.");
    case "leased":
      return gt("Open while Add a machine is open on {machine}.", { machine });
    case "failed":
      return gt("The direct listener failed: {message}", { message: note.message });
    case "listening":
      return gt("Listening on {address}", { address: note.address });
  }
}

function routeKind(gt: SafeGTFn, route: string): string {
  switch (classifyDirectCandidate(route)) {
    case "tailnet":
      return gt("Tailnet");
    case "magicdns":
      return gt("MagicDNS");
    default:
      return gt("LAN");
  }
}

export function routeRefusalText(gt: SafeGTFn, refusal: RouteRefusal): string {
  switch (refusal) {
    case "empty":
      return gt("Enter an address.");
    case "format":
    case "name":
      return gt("Use an IP address such as 100.101.1.2 or a name such as studio.tailnet.ts.net.");
    case "port":
      return gt("The port must be 1 to 65535.");
    case "zone":
      return gt("Leave out the interface (%).");
    case "duplicate":
      return gt("This address is already listed.");
    case "limit":
      return gt("A machine keeps at most four added addresses and two names.");
    case "save":
      return gt("Could not save the address.");
    default:
      return gt("This phone dials only private, Tailscale and MagicDNS addresses.");
  }
}

function HostMode({ gt, machine, hostLan }: { gt: SafeGTFn; machine: string; hostLan: LanConnectionsStatus | null | undefined }) {
  if (hostLan === undefined) {
    return <Text className="p-4 text-sm text-foreground-muted">{gt("Connect to {machine} to see its direct mode.", { machine })}</Text>;
  }
  const mode = directModeOf(hostLan);
  if (hostLan === null || mode === null) {
    return <Text className="p-4 text-sm text-foreground-muted">{gt("{machine} does not report its direct mode.", { machine })}</Text>;
  }
  const notes = directModeNotes(hostLan, mode);
  return (
    <View className="gap-3 p-4">
      <View accessibilityRole="radiogroup" className="flex-row gap-1 rounded-xl bg-subtle p-1">
        {DIRECT_MODES.map((option) => {
          const selected = option === mode;
          return (
            <View
              key={option}
              accessibilityRole="radio"
              accessibilityState={{ checked: selected, disabled: true }}
              className={cn("min-h-11 flex-1 items-center justify-center rounded-lg px-2", selected ? "bg-card" : "")}
            >
              <Text
                numberOfLines={2}
                className={cn("text-center text-sm", selected ? "font-goat-semibold text-foreground" : "text-foreground-muted")}
              >
                {modeLabel(gt, option)}
              </Text>
            </View>
          );
        })}
      </View>
      {notes.map((note) => (
        <Text key={note.kind} className="text-sm text-foreground-muted">
          {noteText(gt, note, machine)}
        </Text>
      ))}
      <Text className="text-xs text-foreground-muted">
        {gt("Change this on {machine}: Settings › Machines › Direct connections.", { machine })}
      </Text>
    </View>
  );
}

/**
 * The list is "Direct addresses", apart from the connection Routes card on the same page (#4776). A refusal shows
 * above the address field: the keyboard scrolls the field into view, and a line under it would stay covered (#4775).
 */
export function DirectConnectionView(props: DirectConnectionViewProps) {
  const { gt, machine } = props;
  const [draft, setDraft] = useState("");
  const [refusal, setRefusal] = useState<RouteRefusal | null>(null);
  const [saving, setSaving] = useState(false);
  const detail = diagnosisDetail(gt, props.diagnosis, machine);
  const add = async () => {
    if (saving) return;
    setSaving(true);
    const result = await props.onAddRoute(draft);
    setSaving(false);
    setRefusal(result);
    if (result === null) setDraft("");
  };
  return (
    <>
      <SettingsSection title={gt("Direct connection")}>
        <View className="gap-3 p-4">
          <View className="flex-row items-center gap-3">
            <SymbolView
              name={props.diagnosis === null ? "arrow.clockwise" : DIAGNOSIS_ICON[props.diagnosis.kind]}
              size={20}
              tintColorClassName={props.diagnosis?.kind === "auth-mismatch" ? "accent-danger-foreground" : "accent-foreground"}
            />
            <Text className="min-w-0 flex-1 text-base font-goat-semibold text-foreground">{diagnosisTitle(gt, props.diagnosis)}</Text>
          </View>
          {detail === null ? null : <Text className="text-sm text-foreground-muted">{detail}</Text>}
          {props.zeroDirect == null ? null : (
            <View className="gap-1">
              <Text className="text-sm text-foreground-muted">{zeroDirectText(gt, props.zeroDirect, machine)}</Text>
              <Text selectable className="font-mono text-xs text-foreground-muted">
                {gt("Cause: {code}", { code: props.zeroDirect })}
              </Text>
            </View>
          )}
          {props.activePath == null ? null : (
            <Text className="text-sm text-foreground">
              {gt("Active path: {path}", { path: props.activePath === "direct" ? gt("Direct") : gt("Relay") })}
            </Text>
          )}
          {props.activePath == null || props.relays === undefined || props.relays.length === 0 ? null : (
            <Text selectable className="text-xs text-foreground-muted">
              {gt("Relays this phone dials: {relays}", { relays: props.relays.join(", ") })}
            </Text>
          )}
          {props.canTryDirect ? (
            <Button label={gt("Try direct connection")} icon="bolt" loading={props.tryingDirect} onPress={props.onTryDirect} />
          ) : null}
        </View>
      </SettingsSection>
      <SettingsSection title={gt("This computer's direct mode")}>
        <HostMode gt={gt} machine={machine} hostLan={props.hostLan} />
      </SettingsSection>
      <SettingsSection title={gt("Direct addresses")}>
        <View className="gap-3 p-4">
          {props.routes.length === 0 ? (
            <Text className="text-sm text-foreground-muted">
              {gt("No direct addresses yet. A direct address is how this phone dials {machine} without a relay.", { machine })}
            </Text>
          ) : (
            props.routes.map(({ route, added }) => (
              <View key={route} className="min-h-11 flex-row items-center gap-3">
                <View className="min-w-0 flex-1">
                  <Text selectable numberOfLines={1} className="font-mono text-sm text-foreground">{route}</Text>
                  <Text className="text-xs text-foreground-muted">
                    {`${routeKind(gt, route)} · ${added ? gt("Added on this phone") : gt("From pairing")}`}
                  </Text>
                </View>
                {added ? (
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel={gt("Remove {route}", { route })}
                    hitSlop={8}
                    onPress={() => props.onRemoveRoute(route)}
                    className="h-11 w-11 items-center justify-center"
                  >
                    <SymbolView name="trash" size={18} tintColorClassName="accent-foreground-muted" />
                  </Pressable>
                ) : null}
              </View>
            ))
          )}
          {refusal === null ? null : (
            <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
              {routeRefusalText(gt, refusal)}
            </Text>
          )}
          <View className="flex-row items-center gap-2">
            <AppTextInput
              accessibilityLabel={gt("Add a direct address")}
              placeholder={gt("IP address or name.ts.net, with an optional port")}
              autoCapitalize="none"
              autoCorrect={false}
              keyboardType="url"
              value={draft}
              onChangeText={(value) => {
                setDraft(value);
                setRefusal(null);
              }}
              onSubmitEditing={() => void add()}
              className="min-h-11 flex-1 rounded-[14px] px-4 py-3"
            />
            <Button label={gt("Add")} icon="plus" compact loading={saving} disabled={draft.trim() === ""} onPress={() => void add()} />
          </View>
        </View>
      </SettingsSection>
    </>
  );
}
