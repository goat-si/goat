import { useAtomValue } from "@effect/atom-react";
import type { NativeStackNavigationOptions } from "@react-navigation/native-stack";
import {
  createContext,
  use,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { Animated, Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useAndroidControlSizing } from "../../components/ui/useAndroidControlSizing";
import {
  brandTitleOffset,
  CompactBrandTitle,
  getCompactBrandHeaderOptions,
} from "../../components/CompactBrandTitle";
import { readStoredHubEnvironmentIdSync } from "../../connection/catalog-store";
import { mobileOneHopDemand } from "../../connection/one-hop-demand-instance";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { focusedMachineIdAtom } from "../../state/steadyShells";
import { storedHubIdAtom } from "../../state/storedHubId";
import { useWorkspaceState } from "../../state/workspace";
import { selectHubEnvironmentId } from "../connection/connectHubIntent";
import {
  hubFailoverStatusPresentation,
  QUIET_RESUME_MS,
  workspaceConnectionStatusPresentation,
  type WorkspaceConnectionStatusPresentation,
} from "./workspace-connection-status";

const FADE_IN_MS = 250;

function translateConnectionStatusLabel(
  gt: SafeGTFn,
  status: Pick<WorkspaceConnectionStatusPresentation, "label" | "failover">,
): string {
  const { label, failover } = status;
  if (failover !== undefined) {
    if (failover.offline === null) return gt("Standby Hub {via}", { via: failover.via });
    const { via, offline: hub } = failover;
    switch (failover.recovery) {
      case "offline":
        return gt("Standby Hub {via} · {hub} offline", { via, hub });
      case "checking":
        return gt("Standby Hub {via} · checking {hub}", { via, hub });
      case "back":
        return gt("Standby Hub {via} · {hub} is back", { via, hub });
    }
  }
  switch (label) {
    case "Offline":
      return gt("Offline");
    case "Syncing…":
      return gt("Syncing…");
    case "Reconnecting hub…":
      return gt("Reconnecting hub…");
    case "Reconnecting…":
      return gt("Reconnecting…");
    case "Hub unreachable":
      return gt("Hub unreachable");
    case "Machine unreachable":
      return gt("Machine unreachable");
    case "Not connected":
      return gt("Not connected");
    default:
      if (label.startsWith("Reconnecting to ")) {
        return gt("Reconnecting to {name}", {
          name: label.slice("Reconnecting to ".length),
        });
      }
      return label;
  }
}

type ConnectionStatus = WorkspaceConnectionStatusPresentation & {
  /** Only while the status first appears. A header that shows it later shows it at once. */
  readonly fadeIn: boolean;
};

const ConnectionStatusContext = createContext<ConnectionStatus | null>(null);

/**
 * Holds degraded status behind QUIET_RESUME_MS (5s) and syncing status behind 800ms so brief
 * reconnects or sleeping machines never flicker in any header.
 */
export function WorkspaceConnectionStatusProvider(props: { readonly children: ReactNode }) {
  const { environments, state } = useWorkspaceState();
  const focusedEnvironmentId = useAtomValue(focusedMachineIdAtom);
  const storedHubId = useAtomValue(storedHubIdAtom);
  const hubFailover = useSyncExternalStore(
    mobileOneHopDemand.subscribe,
    mobileOneHopDemand.hubFailover,
    mobileOneHopDemand.hubFailover,
  );
  const localEnvironments = environments.filter((environment) => !environment.isRelayManaged);
  // Prefer the reactive storedHubIdAtom (0 sync JSON.parse per render); fall back once to
  // catalog-store only when the atom is unset (e.g., mocked tests overriding catalog-store).
  const hubEnvironmentId = selectHubEnvironmentId(
    localEnvironments.length > 0 ? localEnvironments : environments,
    storedHubId ?? readStoredHubEnvironmentIdSync(),
  );
  const presentation =
    workspaceConnectionStatusPresentation(state, {
      hubEnvironmentId,
      focusedEnvironmentId,
    }) ?? hubFailoverStatusPresentation(hubFailover, environments);
  const hasStatus = presentation !== null;
  const delayMs = presentation?.delayMs ?? QUIET_RESUME_MS;
  const kind = presentation?.kind ?? null;
  const [phase, setPhase] = useState<"waiting" | "fading" | "shown">("waiting");

  useEffect(() => {
    if (!hasStatus) return;
    const timers = [
      setTimeout(() => setPhase("fading"), delayMs),
      setTimeout(() => setPhase("shown"), delayMs + FADE_IN_MS),
    ];
    return () => {
      for (const timer of timers) clearTimeout(timer);
      setPhase("waiting");
    };
  }, [hasStatus, delayMs, kind]);

  const label = presentation?.label;
  const showsProgress = presentation?.showsProgress ?? false;
  const failoverVia = presentation?.failover?.via;
  const failoverOffline = presentation?.failover?.offline ?? null;
  const failoverRecovery = presentation?.failover?.recovery ?? "offline";
  const status = useMemo(
    () =>
      label === undefined || kind === null || phase === "waiting"
        ? null
        : {
            label,
            showsProgress,
            kind,
            delayMs,
            fadeIn: phase === "fading",
            ...(failoverVia === undefined
              ? {}
              : {
                  failover: {
                    via: failoverVia,
                    offline: failoverOffline,
                    recovery: failoverRecovery,
                  },
                }),
          },
    [label, showsProgress, kind, delayMs, phase, failoverVia, failoverOffline, failoverRecovery],
  );
  return <ConnectionStatusContext value={status}>{props.children}</ConnectionStatusContext>;
}

/** Native-driver animation blanks views re-hosted in RNSScreenStackHeaderSubview; use the JS style path. */
function StatusFadeIn(props: {
  readonly children: ReactNode;
  readonly animate: boolean;
}) {
  const { animate } = props;
  const [opacity] = useState(() => new Animated.Value(0));

  useEffect(() => {
    if (!animate) return;
    const animation = Animated.timing(opacity, {
      duration: FADE_IN_MS,
      toValue: 1,
      useNativeDriver: false,
    });
    animation.start();
    return () => animation.stop();
  }, [animate, opacity]);

  return (
    <Animated.View
      style={{
        alignItems: "center",
        flexDirection: "row",
        flexShrink: 1,
        minWidth: 0,
        opacity: animate ? opacity : 1,
      }}
    >
      {props.children}
    </Animated.View>
  );
}

/**
 * Keeps the navbar brand title permanently stable; surfaces only a quiet ambient pill beside
 * the title on primary/Hub degradation (after QUIET_RESUME_MS = 5s) or prolonged sync (>800ms).
 */
export function WorkspaceConnectionTitle(props: {
  readonly brand: ReactNode;
  readonly onPress?: () => void;
  readonly grow?: boolean;
  readonly size?: "navbar" | "pageTitle";
  readonly statusOffset?: number;
  readonly maxWidth?: number;
}) {
  const gt = useSafeGT();
  const status = use(ConnectionStatusContext);
  const { scale } = useAndroidControlSizing();
  const translatedLabel =
    status !== null ? translateConnectionStatusLabel(gt, status) : null;

  return (
    <View
      style={[
        {
          alignItems: "center",
          flexDirection: "row",
          gap: 8,
          maxWidth: props.maxWidth,
        },
        props.grow ? { flex: 1, minWidth: 0 } : null,
      ]}
    >
      <View style={{ flexShrink: 0 }}>{props.brand}</View>
      {status !== null && translatedLabel !== null ? (
        <StatusFadeIn animate={status.fadeIn}>
          <Pressable
            accessibilityHint={gt("Opens environment settings")}
            accessibilityLabel={translatedLabel}
            accessibilityRole="button"
            disabled={props.onPress === undefined}
            hitSlop={8}
            onPress={props.onPress}
            className="flex-row items-center gap-1.5 rounded-full border border-border bg-subtle px-2.5 py-0.5"
            style={{ flexShrink: 1, marginLeft: props.statusOffset ? 0 : undefined }}
          >
            {status.kind === "degraded" ? (
              <SymbolView
                name="wifi.slash"
                size={Math.max(12, Math.round(12 * scale))}
                tintColorClassName="accent-icon-muted"
                type="monochrome"
              />
            ) : null}
            <Text
              className="font-goat-medium text-2xs text-foreground-muted"
              numberOfLines={1}
              style={{ flexShrink: 1 }}
            >
              {translatedLabel}
            </Text>
          </Pressable>
        </StatusFadeIn>
      ) : null}
    </View>
  );
}

export function getConnectionAwareBrandHeaderOptions(opts: {
  readonly headerWidth: number;
  readonly trailingItemCount?: number;
  readonly onOpenEnvironments: () => void;
  readonly fallbackTitleStyle?: NativeStackNavigationOptions["headerTitleStyle"];
}): NativeStackNavigationOptions {
  const maxWidth = Math.max(0, opts.headerWidth - 64 - 44 * (opts.trailingItemCount ?? 1));

  return {
    ...getCompactBrandHeaderOptions(opts.fallbackTitleStyle),
    headerTitle: () => (
      <WorkspaceConnectionTitle
        brand={<CompactBrandTitle />}
        maxWidth={maxWidth}
        onPress={opts.onOpenEnvironments}
        statusOffset={brandTitleOffset()}
      />
    ),
  };
}
