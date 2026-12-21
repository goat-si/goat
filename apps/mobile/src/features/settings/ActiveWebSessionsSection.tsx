// Active temporary web sessions (Scenario 2) in Settings > Account:
// lists read-only temporary web logins, subscribes to real-time `temporary_web_session_alert`,
// provides 1-tap Revoke / Revoke all, and surfaces `pending_revoke` honestly under partitions.
import { useAtomValue } from "@effect/atom-react";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";
import * as Option from "effect/Option";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ActivityIndicator, Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { useOptionalScreenActive as useScreenActive } from "../../lib/routeFocusContext";
import { environmentSession } from "../../state/session";
import {
  listActiveWebSessions,
  listActiveWebSessionsState,
  revokeActiveWebSession,
  type TemporaryWebSessionAlert,
  type TemporaryWebSessionRow,
} from "../qr-approval/qrApprovalClient";
import { SettingsSection } from "./components/SettingsSection";
import { formatSettingsError } from "./components/settingsErrorCopy";

export interface ActiveWebSessionsDeps {
  readonly listActiveWebSessions: typeof listActiveWebSessions;
  readonly listActiveWebSessionsState?: typeof listActiveWebSessionsState;
  readonly revokeActiveWebSession: typeof revokeActiveWebSession;
  readonly subscribeAlerts?: (
    cb: (alert: TemporaryWebSessionAlert) => void,
  ) => () => void;
  readonly nowMs: () => number;
}

const DEFAULT_DEPS: ActiveWebSessionsDeps = {
  listActiveWebSessions,
  revokeActiveWebSession,
  nowMs: () => Date.now(),
};

function formatRemainingTime(expiresAtIso: string, nowMs: number, gt: SafeGTFn): string {
  const expMs = Date.parse(expiresAtIso);
  if (!Number.isFinite(expMs)) return gt("Active");
  const diffSec = Math.max(0, Math.floor((expMs - nowMs) / 1000));
  if (diffSec === 0) return gt("Expired");
  if (diffSec < 60) return gt("< 1m left");
  const totalMin = Math.ceil(diffSec / 60);
  if (totalMin < 60) return gt("{minutes}m left", { minutes: totalMin });
  const hours = Math.floor(totalMin / 60);
  const mins = totalMin % 60;
  return mins === 0
    ? gt("{hours}h left", { hours })
    : gt("{hours}h {minutes}m left", { hours, minutes: mins });
}

function hasPendingRevocation(
  pendingRevokeAll: boolean,
  pendingRevocations: ReadonlyArray<string>,
): boolean {
  if (pendingRevokeAll) return true;
  return pendingRevocations.length > 0;
}

export function ActiveWebSessionsSection(props: {
  readonly environmentId: EnvironmentId;
  readonly target: Goat2PenConnectionTarget;
  readonly refreshNonce?: number;
  readonly depsOverride?: Partial<ActiveWebSessionsDeps>;
}) {
  const gt = useSafeGT();
  const deps = useMemo<ActiveWebSessionsDeps>(
    () => ({ ...DEFAULT_DEPS, ...(props.depsOverride ?? {}) }),
    [props.depsOverride],
  );
  const transportSession = useAtomValue(
    environmentSession.transportSessionValueAtom(props.environmentId),
  );
  const client = Option.isSome(transportSession) ? transportSession.value.client : null;

  const [sessions, setSessions] = useState<ReadonlyArray<TemporaryWebSessionRow>>([]);
  const [loading, setLoading] = useState(true);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const [revokingAll, setRevokingAll] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [statusNotice, setStatusNotice] = useState<string | null>(null);
  const [pendingRevokeNotice, setPendingRevokeNotice] = useState<string | null>(null);
  const [liveAlert, setLiveAlert] = useState<TemporaryWebSessionAlert | null>(null);
  const [nowMs, setNowMs] = useState(() => deps.nowMs());
  const sessionRead = useRef(0);
  const loadError = gt("Could not load active web sessions.");
  const queuedNotice = gt(
    "Revocation queued: waiting for host acknowledgement; session will stop at expiry at latest.",
  );

  const loadSessions = useCallback(async () => {
    const read = ++sessionRead.current;
    setLoading(true);
    setError(null);
    const stateLoader =
      deps.listActiveWebSessionsState ??
      (deps.listActiveWebSessions === DEFAULT_DEPS.listActiveWebSessions
        ? listActiveWebSessionsState
        : null);
    try {
      if (stateLoader) {
        const result = await stateLoader(props.target);
        if (read !== sessionRead.current) return;
        setSessions(result.sessions);
        if (hasPendingRevocation(result.pendingRevokeAll, result.pendingRevocations)) {
          setPendingRevokeNotice(queuedNotice);
        } else {
          setPendingRevokeNotice(null);
        }
        if (result.storageBroken) {
          setError(loadError);
        }
      } else {
        const next = await deps.listActiveWebSessions(props.target);
        if (read !== sessionRead.current) return;
        setSessions(next);
      }
    } catch (err) {
      if (read !== sessionRead.current) return;
      setError(err instanceof Error ? err.message : loadError);
    }
    setLoading(false);
  }, [deps, loadError, props.target, queuedNotice]);

  useEffect(() => {
    void loadSessions();
    return () => {
      sessionRead.current++;
    };
  }, [loadSessions, props.refreshNonce]);

  const screenActive = useScreenActive();
  const hasSessions = sessions.length > 0;

  useEffect(() => {
    if (!screenActive || !hasSessions) return;
    setNowMs(deps.nowMs());
    const timer = setInterval(() => setNowMs(deps.nowMs()), 30_000);
    return () => clearInterval(timer);
  }, [screenActive, hasSessions, deps]);

  useEffect(() => {
    const subscribe = deps.subscribeAlerts;
    const handleAlert = (alert: TemporaryWebSessionAlert) => {
      setLiveAlert(alert);
      void loadSessions();
    };
    if (subscribe) {
      return subscribe(handleAlert);
    }
    const candidate = client as
      | { readonly subscribeTemporaryWebSessionAlert?: (cb: (a: TemporaryWebSessionAlert) => void) => () => void }
      | null;
    if (candidate && typeof candidate.subscribeTemporaryWebSessionAlert === "function") {
      return candidate.subscribeTemporaryWebSessionAlert(handleAlert);
    }
    return undefined;
  }, [client, deps.subscribeAlerts, loadSessions]);

  // A list started before the host accepted a revoke can still contain the old
  // rows or omit the pending notice. Let the next fresh list reconcile them.
  const retireSessionRead = () => {
    sessionRead.current++;
    setLoading(false);
  };

  const handleRevokeOne = async (sessionId: string) => {
    if (revokingId !== null || revokingAll) return;
    setRevokingId(sessionId);
    setError(null);
    setStatusNotice(null);
    setPendingRevokeNotice(null);
    try {
      const res = await deps.revokeActiveWebSession(props.target, { sessionId });
      retireSessionRead();
      if (res.status === "pending_revoke") {
        setPendingRevokeNotice(queuedNotice);
      } else {
        setStatusNotice(gt("Temporary web session revoked."));
        setSessions((prev) => prev.filter((item) => item.sessionId !== sessionId));
        setLiveAlert((prev) => (prev?.sessionId === sessionId ? null : prev));
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : gt("Could not revoke web session."));
    }
    setRevokingId(null);
  };

  const handleRevokeAll = async () => {
    if (revokingId !== null || revokingAll) return;
    setRevokingAll(true);
    setError(null);
    setStatusNotice(null);
    setPendingRevokeNotice(null);
    try {
      const res = await deps.revokeActiveWebSession(props.target, { all: true });
      retireSessionRead();
      if (res.status === "pending_revoke") {
        setPendingRevokeNotice(queuedNotice);
      } else {
        setStatusNotice(gt("All temporary web sessions revoked."));
        setSessions([]);
        setLiveAlert(null);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : gt("Could not revoke web sessions."));
    }
    setRevokingAll(false);
  };

  return (
    <SettingsSection title={gt("Active web sessions")}>
      <View className="gap-3 p-4">
        <View className="flex-row items-center justify-between gap-2">
          <Text className="flex-1 text-xs text-foreground-muted">
            {gt("Temporary read-only browser logins approved from this phone.")}
          </Text>
          {sessions.length > 0 ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Revoke all")}
              disabled={revokingAll || revokingId !== null}
              onPress={() => void handleRevokeAll()}
              className="min-h-11 items-center justify-center rounded-xl border border-danger-border bg-subtle px-3.5 py-2 active:opacity-75"
            >
              <Text className="font-goat-medium text-xs text-danger-foreground">
                {revokingAll ? gt("Revoking…") : gt("Revoke all")}
              </Text>
            </Pressable>
          ) : null}
        </View>

        {liveAlert ? (
          <View className="gap-2 rounded-xl border border-danger-border bg-subtle p-3">
            <View className="flex-row items-center gap-2">
              <SymbolView
                name="exclamationmark.triangle"
                size={15}
                tintColorClassName="accent-danger-foreground"
                type="monochrome"
              />
              <Text className="flex-1 font-goat-semibold text-xs text-danger-foreground">
                {gt("New temporary web session started")}
              </Text>
            </View>
            <Text className="font-mono text-xs text-foreground">{liveAlert.origin}</Text>
            {liveAlert.browserLabel || liveAlert.ipRegion ? (
              <Text className="text-xs text-foreground-muted">
                {[liveAlert.browserLabel, liveAlert.ipRegion].filter(Boolean).join(" · ")}
              </Text>
            ) : null}
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Revoke now")}
              disabled={revokingId !== null || revokingAll}
              onPress={() => void handleRevokeOne(liveAlert.sessionId)}
              className="min-h-11 items-center justify-center self-start rounded-xl border border-danger-border bg-danger px-3.5 py-2 active:opacity-80"
            >
              <Text className="font-goat-semibold text-xs text-danger-foreground">
                {gt("Revoke now")}
              </Text>
            </Pressable>
          </View>
        ) : null}

        {pendingRevokeNotice ? (
          <View className="rounded-xl border border-danger-border bg-subtle p-3">
            <Text accessibilityRole="alert" className="text-xs text-danger-foreground">
              {pendingRevokeNotice}
            </Text>
          </View>
        ) : null}

        {statusNotice ? (
          <View className="rounded-xl border border-border bg-subtle p-3">
            <Text className="text-xs text-foreground">{statusNotice}</Text>
          </View>
        ) : null}

        {error ? (
          <View className="gap-2 border-t border-border-subtle pt-3">
            <Text accessibilityRole="alert" className="text-xs text-danger-foreground">
              {formatSettingsError(error, loadError)}
            </Text>
            <Pressable
              accessibilityRole="button"
              onPress={() => void loadSessions()}
              className="min-h-11 items-center justify-center self-start rounded-xl border border-border bg-card px-3.5 py-2 active:opacity-75"
            >
              <Text className="font-goat-medium text-xs text-foreground">{gt("Retry")}</Text>
            </Pressable>
          </View>
        ) : null}

        {loading && sessions.length === 0 ? (
          <View className="flex-row items-center gap-2 py-1">
            <ActivityIndicator size="small" />
            <Text className="text-xs text-foreground-muted">
              {gt("Checking active web sessions…")}
            </Text>
          </View>
        ) : sessions.length === 0 ? (
          <Text className="text-xs text-foreground-muted">
            {gt("No active temporary web sessions.")}
          </Text>
        ) : (
          <View className="border-t border-border-subtle">
            {sessions.map((session, index) => {
              const isRevoking = revokingId === session.sessionId;
              return (
                <View
                  key={session.sessionId}
                  className={
                    index > 0
                      ? "flex-row items-center justify-between gap-3 border-t border-border-subtle py-3"
                      : "flex-row items-center justify-between gap-3 py-3"
                  }
                >
                  <View className="min-w-0 flex-1 gap-0.5">
                    <Text numberOfLines={1} className="font-mono text-xs font-goat-semibold text-foreground">
                      {session.origin}
                    </Text>
                    <Text numberOfLines={1} className="text-xs text-foreground-muted">
                      {[session.browserLabel, session.ipRegion].filter(Boolean).join(" · ") ||
                        gt("Temporary browser")}
                    </Text>
                    <Text
                      className="text-xs text-foreground-muted"
                      style={{ fontVariant: ["tabular-nums"] }}
                    >
                      {(session.connected ? gt("Connected") : gt("Idle")) +
                        " · " +
                        formatRemainingTime(session.expiresAt, nowMs, gt)}
                    </Text>
                  </View>
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel={gt("Revoke session on {origin}", {
                      origin: session.origin,
                    })}
                    disabled={isRevoking || revokingAll}
                    onPress={() => void handleRevokeOne(session.sessionId)}
                    className="min-h-11 items-center justify-center rounded-xl border border-danger-border bg-card px-3.5 py-2 active:opacity-75"
                  >
                    <Text className="font-goat-medium text-xs text-danger-foreground">
                      {isRevoking ? gt("Revoking…") : gt("Revoke")}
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
