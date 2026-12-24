// Compact, dismissible & re-openable Setup Checklist inside Settings > General (zero one-way doors).
// Reflects live account, provider, pairing/connection, notifications, and Computer Use state and
// reconciles any interrupted onboarding checkpoint without trapping the user.
import { useId, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import { useShallow } from "zustand/react/shallow";
import {
  deriveOnboardingChecklist,
  type OnboardingChecklistItem,
  type OnboardingChecklistStepId,
} from "@goat2/client";
import { V1SettingsButton, V1SettingsRow, V1SettingsSection } from "../../surfaces.settings.ts";
import { type CloudAccountStoreSnapshot, useCloudAccountStore } from "../../auth/cloudAccountClient.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { readComputerUsePermissions, type ComputerUsePermissions } from "../../host/computerUsePermissions.ts";
import type { PhonesFeed } from "../../host/phones.ts";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { useMachineIdentity } from "../../identity/machineIdentity.ts";
import { notificationPrefs, type NotificationPrefsSnapshot } from "../../notifications/prefs.ts";
import { useProviderEntries, useProviderFeed } from "../../providers/context.tsx";
import type { SettingsPagePath } from "../settingsSearch.ts";
import {
  clearWebOnboardingCheckpoint,
  evaluateWebOnboardingCheckpoint,
  setOnboardingChecklistDismissed,
  useOnboardingChecklistPrefs,
  useOnboardingCheckpoint,
} from "./onboardingPersistence.ts";

export interface SetupChecklistSectionProps {
  readonly onOpenSettings?: ((path: SettingsPagePath, hash?: string) => void) | undefined;
}

const FONT = "var(--font-sans, system-ui, -apple-system, sans-serif)";

const EMPTY_PHONES: PhonesFeed = {
  known: false,
  capacity: null,
  phones: null,
  pairings: [],
  ended: [],
  endedInvites: [],
  connection: 0,
  machineCheck: null,
  unavailable: null,
};

interface OptionalPhonesStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => PhonesFeed;
}

const optionalPhoneStores = new WeakMap<HostClient, OptionalPhonesStore>();
const noopSubscribe = () => () => {};
const emptyPhonesSnapshot = () => EMPTY_PHONES;

function getOptionalPhonesStore(client: HostClient): OptionalPhonesStore {
  const existing = optionalPhoneStores.get(client);
  if (existing) return existing;
  let current: PhonesFeed = EMPTY_PHONES;
  const subs = new Set<() => void>();
  let stop: (() => void) | null = null;
  const store: OptionalPhonesStore = {
    subscribe(notify) {
      subs.add(notify);
      if (stop === null && typeof client.watchPhones === "function") {
        stop = client.watchPhones((feed) => {
          current = feed;
          for (const listener of [...subs]) listener();
        });
      }
      return () => {
        subs.delete(notify);
        if (subs.size === 0 && stop !== null) {
          stop();
          stop = null;
        }
      };
    },
    getSnapshot() {
      return current;
    },
  };
  optionalPhoneStores.set(client, store);
  return store;
}

function useOptionalPhonesFeed(client: HostClient | null): PhonesFeed {
  const store = client ? getOptionalPhonesStore(client) : null;
  return useSyncExternalStore(
    store ? store.subscribe : noopSubscribe,
    store ? store.getSnapshot : emptyPhonesSnapshot,
    emptyPhonesSnapshot,
  );
}

interface OptionalComputerUseStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => boolean;
}

const computerUseStores = new WeakMap<HostClient, OptionalComputerUseStore>();
const falseSnapshot = () => false;

function getComputerUseEnabledStore(client: HostClient): OptionalComputerUseStore {
  const existing = computerUseStores.get(client);
  if (existing) return existing;
  let enabled = false;
  const subs = new Set<() => void>();
  let stop: (() => void) | null = null;
  const store: OptionalComputerUseStore = {
    subscribe(notify) {
      subs.add(notify);
      if (stop === null && typeof client.watchSettings === "function") {
        stop = client.watchSettings((settings) => {
          const next = settings?.computerUseEnabled === true;
          if (next === enabled) return;
          enabled = next;
          for (const listener of [...subs]) listener();
        });
      }
      return () => {
        subs.delete(notify);
        if (subs.size === 0 && stop !== null) {
          stop();
          stop = null;
        }
      };
    },
    getSnapshot() {
      return enabled;
    },
  };
  computerUseStores.set(client, store);
  return store;
}

function useOptionalComputerUseEnabled(client: HostClient | null): boolean {
  const store = client ? getComputerUseEnabledStore(client) : null;
  return useSyncExternalStore(
    store ? store.subscribe : noopSubscribe,
    store ? store.getSnapshot : falseSnapshot,
    falseSnapshot,
  );
}

type ComputerUsePermissionsStore = ReturnType<typeof createComputerUsePermissionsStore>;
const computerUsePermissionsStores = new WeakMap<HostClient, ComputerUsePermissionsStore>();
const nullComputerUsePermissionsSnapshot = (): ComputerUsePermissions | null => null;

function createComputerUsePermissionsStore(client: HostClient) {
  let snapshot: ComputerUsePermissions | null = null;
  const listeners = new Set<() => void>();
  let inFlight = false;

  const refresh = () => {
    if (inFlight || document.visibilityState === "hidden") return;
    inFlight = true;
    void readComputerUsePermissions(true, (body) => client.command(body))
      .then((result) => {
        if (result !== snapshot) {
          snapshot = result;
          for (const listener of listeners) listener();
        }
      })
      .catch(() => {
        if (snapshot !== null) {
          snapshot = null;
          for (const listener of listeners) listener();
        }
      })
      .finally(() => {
        inFlight = false;
      });
  };

  return {
    subscribe(listener: () => void) {
      listeners.add(listener);
      if (listeners.size === 1) {
        refresh();
        window.addEventListener("focus", refresh);
        document.addEventListener("visibilitychange", refresh);
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          window.removeEventListener("focus", refresh);
          document.removeEventListener("visibilitychange", refresh);
        }
      };
    },
    getSnapshot: () => snapshot,
  };
}

function getComputerUsePermissionsStore(client: HostClient): ComputerUsePermissionsStore {
  let store = computerUsePermissionsStores.get(client);
  if (!store) {
    store = createComputerUsePermissionsStore(client);
    computerUsePermissionsStores.set(client, store);
  }
  return store;
}

function useOptionalComputerUsePermissions(
  client: HostClient | null,
  capable: boolean | null,
  enabled: boolean,
): ComputerUsePermissions | null {
  const store = client && capable === true && enabled ? getComputerUsePermissionsStore(client) : null;
  return useSyncExternalStore(
    store ? store.subscribe : noopSubscribe,
    store ? store.getSnapshot : nullComputerUsePermissionsSnapshot,
    nullComputerUsePermissionsSnapshot,
  );
}

export function notificationSetupComplete(
  notifications: Readonly<Pick<NotificationPrefsSnapshot, "mode" | "modeIsExplicit">>,
  notificationPermission: NotificationPermission | null,
  trustRendererPermission: boolean,
): boolean {
  if (notifications.mode === "off") return false;
  if (notifications.mode === "sound" || notifications.modeIsExplicit) return true;
  return trustRendererPermission && notificationPermission === "granted";
}

export function computerUseSetupComplete(
  enabled: boolean,
  permissions: ComputerUsePermissions | null,
): boolean {
  if (!enabled || permissions?.state !== "ready") return false;
  if (permissions.platform === "macos") {
    return permissions.accessibility === "granted" && permissions.screenRecording === "granted";
  }
  return true;
}

const HEADER_BAR_STYLE: CSSProperties = {
  alignItems: "center",
  display: "flex",
  gap: 8,
  justifyContent: "space-between",
  padding: "10px 14px",
};

const PROGRESS_TEXT_STYLE: CSSProperties = {
  color: "var(--fg-muted, var(--goat2-muted, #5C5C62))",
  fontFamily: FONT,
  fontSize: 12,
  fontVariantNumeric: "tabular-nums",
  fontWeight: 500,
  lineHeight: "16px",
};

const RECOVERY_NOTE_STYLE: CSSProperties = {
  alignItems: "center",
  backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F7F7F8))",
  borderBottom: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
  display: "flex",
  flexWrap: "wrap",
  gap: 10,
  justifyContent: "space-between",
  padding: "10px 14px",
};

const STEP_TITLE_WRAP_STYLE: CSSProperties = {
  alignItems: "center",
  display: "inline-flex",
  gap: 8,
};

function StepIcon({ status }: { readonly status: OnboardingChecklistItem["status"] }) {
  if (status === "done") {
    return (
      <svg width="15" height="15" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0, color: "var(--fg-primary, var(--goat2-ink, #0F0F10))" }}>
        <circle cx="12" cy="12" r="9.25" fill="none" stroke="currentColor" strokeWidth="1.75" />
        <path d="M8.5 12.25L10.8 14.5L15.75 9.5" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    );
  }
  return (
    <svg
      width="15"
      height="15"
      viewBox="0 0 24 24"
      aria-hidden="true"
      style={{
        flexShrink: 0,
        color:
          status === "attention"
            ? "var(--signal-danger-text, var(--goat2-danger, #B42318))"
            : "var(--fg-muted, var(--goat2-muted, #5C5C62))",
      }}
    >
      <circle cx="12" cy="12" r="9.25" fill="none" stroke="currentColor" strokeWidth="1.75" strokeDasharray={status === "skipped" ? "3 3" : undefined} />
      {status === "attention" ? (
        <>
          <path d="M12 8v5" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" />
          <circle cx="12" cy="16.2" r="0.9" fill="currentColor" />
        </>
      ) : null}
    </svg>
  );
}

const STEP_TARGETS: Readonly<Record<OnboardingChecklistStepId, { readonly path: SettingsPagePath; readonly hash?: string }>> = {
  account: { path: "/settings/account" },
  providers: { path: "/settings/providers" },
  pair_machine: { path: "/settings/devices" },
  verify_connection: { path: "/settings/machines" },
  notifications: { path: "/settings/general", hash: "#notifications" },
  computer_use: { path: "/settings/computer-use" },
};

function stepTitleKey(id: OnboardingChecklistStepId): WebTranslationKey {
  return `setupChecklist.step.${id}.title` as WebTranslationKey;
}

function stepDescriptionKey(id: OnboardingChecklistStepId): WebTranslationKey {
  return `setupChecklist.step.${id}.description` as WebTranslationKey;
}

function stepActionKey(id: OnboardingChecklistStepId): WebTranslationKey {
  return `setupChecklist.step.${id}.action` as WebTranslationKey;
}

function statusKey(status: OnboardingChecklistItem["status"]): WebTranslationKey {
  return `setupChecklist.status.${status}` as WebTranslationKey;
}

export function SetupChecklistSection({ onOpenSettings }: SetupChecklistSectionProps = {}) {
  const webT = useWebT();
  const toggleRef = useRef<HTMLButtonElement>(null);
  const client = useOptionalHostClient();
  const account = useCloudAccountStore(useShallow((snapshot: CloudAccountStoreSnapshot) => ({ data: snapshot.data, skippedLocal: snapshot.skippedLocal })));
  const providers = useProviderEntries();
  const providerFeed = useProviderFeed();
  const identity = useMachineIdentity();
  const phones = useOptionalPhonesFeed(client);
  const notifications = useSyncExternalStore(
    notificationPrefs.subscribe,
    notificationPrefs.get,
    notificationPrefs.get,
  );
  const computerUseCap = useHostCapability(client, "computerUsePermissions");
  const computerUseEnabled = useOptionalComputerUseEnabled(client);
  const computerUsePermissions = useOptionalComputerUsePermissions(client, computerUseCap, computerUseEnabled);
  const prefs = useOnboardingChecklistPrefs();
  const checkpoint = useOnboardingCheckpoint();
  const [reviewOpen, setReviewOpen] = useState(false);

  const signedIn = account.data?.authenticated === true;
  const accountSkipped = account.skippedLocal;
  const hasConnectedProvider =
    providers !== null &&
    providers.some((entry) => entry.enabled && entry.probe.status === "ready");
  const pairedPhones = phones.phones?.length ?? 0;
  const pairedMachines =
    identity.state.status === "ready" ? Math.max(0, identity.state.identity.machines - 1) : 0;
  const pairedCount = pairedPhones + pairedMachines;
  const hostLive =
    client !== null &&
    providerFeed?.status !== "disconnected" &&
    providerFeed?.status !== "disposed" &&
    identity.state.status !== "error";
  const notificationsEnabled = notificationSetupComplete(
    notifications,
    typeof Notification === "undefined" ? null : Notification.permission,
    typeof window !== "undefined" && window.goat2Desktop === undefined,
  );

  const recovery = evaluateWebOnboardingCheckpoint(checkpoint, {
    signedIn: account.data ? signedIn : null,
    accountSkipped: accountSkipped ? true : account.data ? false : null,
    identityConfirmed:
      identity.state.status === "ready" ? !identity.state.identity.needsConfirmation : null,
    hasConnectedProvider: providers !== null ? hasConnectedProvider : null,
    pairedCount: phones.known || identity.state.status === "ready" ? pairedCount : null,
    liveConnected: client !== null ? hostLive : null,
    onboardingCompleted: null,
  });

  const skippedSet = new Set(recovery.draft.skippedSteps ?? []);
  const checklist = deriveOnboardingChecklist({
    surface: "web",
    dismissed: prefs.dismissed,
    steps: {
      account: {
        applicable: true,
        completed: signedIn,
        skipped: accountSkipped || skippedSet.has("account"),
      },
      providers: {
        applicable: true,
        completed: hasConnectedProvider,
        skipped: skippedSet.has("providers"),
        hasError: providerFeed?.status === "refused",
      },
      pair_machine: {
        applicable: true,
        completed: pairedCount > 0,
        skipped: skippedSet.has("pair_machine"),
      },
      verify_connection: {
        applicable: client !== null,
        completed: hostLive,
        hasError: client !== null && !hostLive,
      },
      notifications: {
        applicable: true,
        completed: notificationsEnabled,
        skipped: skippedSet.has("notifications"),
      },
      computer_use: {
        applicable: computerUseCap === true,
        completed: computerUseSetupComplete(computerUseEnabled, computerUsePermissions),
        skipped: skippedSet.has("computer_use"),
      },
    },
  });

  const rowsId = useId();
  const isCollapsed = checklist.collapsed && !reviewOpen;

  const handleToggleVisibility = (collapseNext: boolean) => {
    setReviewOpen(!collapseNext);
    setOnboardingChecklistDismissed(collapseNext);
    requestAnimationFrame(() => toggleRef.current?.focus());
  };

  const progressText = checklist.allDone
    ? webT("setupChecklist.allComplete")
    : webT("setupChecklist.progress", {
        done: checklist.completedCount,
        total: checklist.totalCount,
      });

  return (
    <V1SettingsSection id="setup-checklist" title={webT("setupChecklist.title")}>
      <div data-setup-checklist="" data-setup-checklist-collapsed={isCollapsed ? "true" : "false"}>
        <div style={HEADER_BAR_STYLE}>
          <span data-setup-checklist-progress="" style={PROGRESS_TEXT_STYLE}>
            {progressText}
          </span>
          <button
            ref={toggleRef}
            type="button"
            data-setup-checklist-toggle=""
            aria-expanded={!isCollapsed}
            aria-controls={isCollapsed ? undefined : rowsId}
            onClick={() => handleToggleVisibility(!isCollapsed)}
            style={{
              backgroundColor: "transparent",
              border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
              borderRadius: "var(--radius-mark)",
              color: "var(--fg-primary, var(--goat2-ink, #0F0F10))",
              cursor: "pointer",
              fontFamily: FONT,
              fontSize: 12,
              fontWeight: 500,
              lineHeight: "16px",
              padding: "4px 10px",
            }}
          >
            {webT(isCollapsed ? "setupChecklist.show" : "setupChecklist.hide")}
          </button>
        </div>

        {!isCollapsed ? (
          <div id={rowsId} data-setup-checklist-rows="">
            {recovery.action === "resume" ||
            recovery.action === "advance" ||
            recovery.action === "escape_hatch" ? (
              <div data-setup-checklist-recovery={recovery.action} role="status" style={RECOVERY_NOTE_STYLE}>
                <span style={{ ...PROGRESS_TEXT_STYLE, fontWeight: 400 }}>
                  {webT(
                    recovery.action === "escape_hatch"
                      ? "setupChecklist.escapeHatchNote"
                      : "setupChecklist.resumeNote",
                  )}
                </span>
                <V1SettingsButton
                  variant="outline"
                  size="sm"
                  onClick={clearWebOnboardingCheckpoint}
                >
                  {webT("setupChecklist.resetProgress")}
                </V1SettingsButton>
              </div>
            ) : null}

            {checklist.items.map((item) => {
              const target = STEP_TARGETS[item.id];
              return (
                <V1SettingsRow
                  key={item.id}
                  id={`setup-checklist-${item.id}`}
                  title={
                    <span style={STEP_TITLE_WRAP_STYLE}>
                      <StepIcon status={item.status} />
                      <span>{webT(stepTitleKey(item.id))}</span>
                    </span>
                  }
                  description={webT(stepDescriptionKey(item.id))}
                  status={webT(statusKey(item.status))}
                  control={
                    onOpenSettings ? (
                      <V1SettingsButton
                        variant={item.completed ? "ghost-muted" : "outline"}
                        size="sm"
                        onClick={() => onOpenSettings(target.path, target.hash)}
                      >
                        {webT(stepActionKey(item.id))}
                      </V1SettingsButton>
                    ) : null
                  }
                />
              );
            })}
          </div>
        ) : null}
      </div>
    </V1SettingsSection>
  );
}
