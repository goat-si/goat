import { Platform, Pressable, View } from "react-native";
import type { PenMachine } from "../../connection/penMachines";
import type { PairingView } from "../../connection/penPairing";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput } from "../../components/ui/AppText";
import { useCaptureProtection } from "../../components/ui/useCaptureProtection";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import type { NotificationStatus } from "../../lib/useNotificationPermissionStatus";
import { formatNotPairedReason } from "./pairingErrorCopy";

export type PenIdentityState = "idle" | "identifying" | "completed" | "pending" | "refused";

export interface PairingViewCardProps {
  readonly view: PairingView | null;
  readonly error: string | null;
  readonly identityState?: PenIdentityState;
  readonly codeInput?: string;
  /** Preserves the 6-digit SAS code while `checking` runs after a network switch or pause. */
  readonly lastPairingCode?: string | null;
  readonly confirmedMachine?: string | null;
  /** Live network-change or offline hint shown while pairing is active. */
  readonly networkNotice?: string | null;
  readonly isOffline?: boolean;
  readonly notificationStatus?: NotificationStatus;
  readonly onChangeCodeInput?: (value: string) => void;
  readonly onScanAgain?: () => void;
  readonly onCancelPairing?: () => void;
  readonly onDiscardPending?: () => void;
  readonly onResume?: () => void;
  readonly onOpenSettings?: () => void;
  readonly onEnableNotifications?: () => void;
  readonly onDone?: () => void;
}

export interface PairedPenMachinesSectionProps {
  readonly machines: ReadonlyArray<PenMachine>;
  readonly loading?: boolean;
  readonly error?: string | null;
  readonly retrying?: boolean;
  readonly onRetryIdentity?: () => void;
}

function formatRefusalReason(reason: string, gt: SafeGTFn): string {
  switch (reason) {
    case "mismatch":
      return gt("Verification codes did not match.");
    case "declined":
      return gt("Pairing was declined on the machine.");
    case "expired":
      return gt("This pairing code expired. Show a new QR on your machine.");
    case "full":
      return gt("This machine already has the maximum number of paired phones.");
    default:
      return reason;
  }
}

function formatIdentityStatus(
  identityState: PenIdentityState | undefined,
  gt: SafeGTFn,
): string | null {
  switch (identityState) {
    case "identifying":
      return gt("Finishing machine setup…");
    case "completed":
      return gt("Ready to connect");
    case "pending":
      return gt("Paired. Will finish naming on next connection.");
    case "refused":
      return gt("Machine refused this key. Scan the QR code again.");
    case "idle":
    case undefined:
      return null;
  }
}

export function formatPairingCode(code: string): string {
  const compact = code.replace(/\s+/g, "");
  if (/^\d{6}$/.test(compact)) {
    return `${compact.slice(0, 3)} ${compact.slice(3)}`;
  }
  return code.trim();
}

/** Stands in for the verification code until Android confirms it is kept out of Recents and screenshots. */
const MASKED_PAIRING_CODE = "••• •••";

function ActionButton(props: {
  readonly label: string;
  readonly onPress: () => void;
  readonly tone?: "primary" | "secondary";
  readonly disabled?: boolean;
}) {
  const primary = props.tone === "primary";
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={props.label}
      disabled={props.disabled}
      onPress={props.onPress}
      className={cn(
        "min-h-11 self-start items-center justify-center rounded-full px-4 py-2.5 active:opacity-70",
        primary ? "bg-foreground" : "bg-subtle-strong",
        props.disabled ? "opacity-50" : undefined,
      )}
    >
      <Text
        className={cn(
          "text-sm font-goat-medium",
          primary ? "text-screen" : "text-foreground",
        )}
      >
        {props.label}
      </Text>
    </Pressable>
  );
}

export function PairingViewCard(props: PairingViewCardProps) {
  const gt = useSafeGT();
  const {
    view,
    error,
    identityState,
    codeInput,
    lastPairingCode,
    networkNotice,
    isOffline,
    notificationStatus,
    onChangeCodeInput,
    onScanAgain,
    onCancelPairing,
    onDiscardPending,
    onResume,
    onOpenSettings,
    onEnableNotifications,
    onDone,
  } = props;
  // The verification code never reaches Android's Recents preview or a screenshot (#5667).
  const showsCode = view?.tag === "code" || (view?.tag === "checking" && Boolean(lastPairingCode));
  const codeVisible = useCaptureProtection(showsCode);

  if (view?.tag === "superseded") {
    return null;
  }

  if (view === null) {
    if (!error) return null;
    return (
      <View
        collapsable={false}
        accessibilityLiveRegion="polite"
        className="gap-3 overflow-hidden rounded-[26px] border-continuous bg-grouped-card p-4"
      >
        <View collapsable={false} className="flex-row items-start gap-3">
          <SymbolView
            name="exclamationmark.circle"
            size={22}
            tintColorClassName="accent-danger-foreground"
            type="monochrome"
          />
          <View collapsable={false} className="min-w-0 flex-1 gap-1">
            <Text className="text-base font-goat-medium text-foreground">{gt("Pairing failed")}</Text>
            <Text className="text-sm leading-normal text-danger-foreground">{error}</Text>
          </View>
        </View>
        {onScanAgain ? <ActionButton label={gt("Scan again")} onPress={onScanAgain} /> : null}
      </View>
    );
  }

  let content: React.ReactNode;
  switch (view.tag) {
    case "dialling": {
      content = (
        <View collapsable={false} className="gap-3">
          <View collapsable={false} className="flex-row items-center gap-3">
            <AppActivityIndicator />
            <Text className="min-w-0 flex-1 text-base text-foreground">
              {view.replacing ? gt("Replacing existing phone key…") : gt("Connecting to machine…")}
            </Text>
          </View>
          {networkNotice ? (
            <Text className="text-sm leading-normal text-foreground-muted">{networkNotice}</Text>
          ) : null}
          {onCancelPairing ? (
            <ActionButton label={gt("Cancel")} onPress={onCancelPairing} />
          ) : null}
        </View>
      );
      break;
    }
    case "requesting": {
      content = (
        <View collapsable={false} className="gap-3">
          <View collapsable={false} className="flex-row items-center gap-3">
            <AppActivityIndicator />
            <Text className="min-w-0 flex-1 text-base text-foreground">
              {gt("Sending pairing request…")}
            </Text>
          </View>
          {networkNotice ? (
            <Text className="text-sm leading-normal text-foreground-muted">{networkNotice}</Text>
          ) : null}
          {onCancelPairing ? (
            <ActionButton label={gt("Cancel")} onPress={onCancelPairing} />
          ) : null}
        </View>
      );
      break;
    }
    case "code": {
      const formattedCode = formatPairingCode(view.code);
      const expectedDigits = view.code.replace(/\D/g, "");
      const enteredDigits = (codeInput ?? "").replace(/\D/g, "");
      const hasSixDigits = enteredDigits.length === 6;
      const codesMatch = hasSixDigits && enteredDigits === expectedDigits;
      content = (
        <View collapsable={false} className="gap-3">
          <View collapsable={false} className="gap-1">
            <Text className="text-xs font-goat-medium text-foreground-muted">
              {gt("Verification code")}
            </Text>
            <Text
              selectable={codeVisible}
              tabular
              accessibilityLabel={
                codeVisible
                  ? gt("Verification code {code}", { code: formattedCode })
                  : gt("Verification code")
              }
              className="font-mono text-3xl font-goat-semibold tracking-widest text-foreground"
            >
              {codeVisible ? formattedCode : MASKED_PAIRING_CODE}
            </Text>
            <Text className="text-sm leading-normal text-foreground-muted">
              {props.confirmedMachine
                ? gt("Confirm this 6-digit code matches machine {machine}, then approve in GOAT Desktop.", { machine: props.confirmedMachine })
                : gt("Confirm this 6-digit code matches GOAT Desktop, then approve on your computer.")}
            </Text>
          </View>
          {networkNotice ? (
            <Text className="text-sm leading-normal text-foreground-muted">{networkNotice}</Text>
          ) : null}
          {onChangeCodeInput ? (
            <View collapsable={false} className="gap-2">
              <AppTextInput
                accessibilityLabel={gt("Enter 6-digit code to verify")}
                placeholder={gt("Enter 6-digit code to verify")}
                keyboardType="number-pad"
                maxLength={6}
                value={codeInput ?? ""}
                onChangeText={(text) => onChangeCodeInput(text.replace(/\D/g, "").slice(0, 6))}
              />
              {hasSixDigits ? (
                <View
                  collapsable={false}
                  accessibilityLiveRegion="assertive"
                  className="gap-2"
                >
                  <View collapsable={false} className="flex-row items-center gap-2">
                    <SymbolView
                      name={codesMatch ? "checkmark.circle.fill" : "xmark.circle.fill"}
                      size={18}
                      tintColorClassName={
                        codesMatch ? "accent-foreground" : "accent-danger-foreground"
                      }
                      type="monochrome"
                    />
                    <Text
                      className={cn(
                        "min-w-0 flex-1 text-sm leading-normal",
                        codesMatch ? "text-foreground" : "text-danger-foreground",
                      )}
                    >
                      {codesMatch
                        ? gt("Codes match. Approve on GOAT Desktop.")
                        : gt("Code does not match. Decline on GOAT Desktop.")}
                    </Text>
                  </View>
                  {!codesMatch && onCancelPairing ? (
                    <ActionButton label={gt("Cancel pairing")} onPress={onCancelPairing} />
                  ) : null}
                </View>
              ) : null}
            </View>
          ) : null}
          {onCancelPairing && !(hasSixDigits && !codesMatch) ? (
            <ActionButton label={gt("Cancel")} onPress={onCancelPairing} />
          ) : null}
        </View>
      );
      break;
    }
    case "checking": {
      const preservedCode = lastPairingCode ? formatPairingCode(lastPairingCode) : null;
      content = (
        <View collapsable={false} className="gap-3">
          <View collapsable={false} className="flex-row items-center gap-3">
            <AppActivityIndicator />
            <Text className="min-w-0 flex-1 text-base font-goat-medium text-foreground">
              {gt("Checking pairing status…")}
            </Text>
          </View>
          {preservedCode ? (
            <View collapsable={false} className="gap-1">
              <Text className="text-xs font-goat-medium text-foreground-muted">
                {gt("Verification code")}
              </Text>
              <Text
                selectable={codeVisible}
                tabular
                accessibilityLabel={
                  codeVisible
                    ? gt("Verification code {code}", { code: preservedCode })
                    : gt("Verification code")
                }
                className="font-mono text-2xl font-goat-semibold tracking-widest text-foreground"
              >
                {codeVisible ? preservedCode : MASKED_PAIRING_CODE}
              </Text>
            </View>
          ) : null}
          <Text className="text-sm leading-normal text-foreground-muted">
            {networkNotice ??
              gt(
                "Verifying approval from GOAT Desktop. Keep your machine online while confirmation completes.",
              )}
          </Text>
          {onCancelPairing || onScanAgain ? (
            <View collapsable={false} className="flex-row flex-wrap gap-2">
              {onCancelPairing ? (
                <ActionButton label={gt("Cancel pairing")} onPress={onCancelPairing} />
              ) : null}
              {onScanAgain ? <ActionButton label={gt("Scan again")} onPress={onScanAgain} /> : null}
            </View>
          ) : null}
        </View>
      );
      break;
    }
    case "paired": {
      const statusCopy = formatIdentityStatus(identityState, gt);
      const notificationAction = onEnableNotifications ?? onOpenSettings;
      const showNotificationRecovery =
        (notificationStatus === "disabled" || notificationStatus === "undetermined") &&
        notificationAction !== undefined;
      content = (
        <View collapsable={false} className="gap-3">
          <View collapsable={false} className="flex-row items-start gap-3">
            <SymbolView
              name="checkmark.circle.fill"
              size={22}
              tintColorClassName="accent-foreground"
              type="monochrome"
            />
            <View collapsable={false} className="min-w-0 flex-1 gap-1">
              <Text className="text-base font-goat-medium text-foreground">
                {gt("Machine paired")}
              </Text>
              {statusCopy ? (
                <Text
                  className={cn(
                    "text-sm leading-normal",
                    identityState === "refused"
                      ? "text-danger-foreground"
                      : "text-foreground-muted",
                  )}
                >
                  {statusCopy}
                </Text>
              ) : null}
            </View>
          </View>
          {showNotificationRecovery ? (
            <View
              collapsable={false}
              className="gap-2 rounded-2xl border border-border-subtle bg-card p-3"
            >
              <Text className="text-sm font-goat-medium text-foreground">
                {gt("Notifications are off")}
              </Text>
              <Text className="text-sm leading-normal text-foreground-muted">
                {gt(
                  "Allow notifications so you know when an agent finishes or needs approval.",
                )}
              </Text>
              <ActionButton
                label={gt("Enable notifications")}
                onPress={notificationAction}
              />
            </View>
          ) : null}
          <View collapsable={false} className="flex-row flex-wrap items-center gap-2">
            {onDone ? <ActionButton label={gt("Done")} onPress={onDone} tone="primary" /> : null}
            {identityState === "refused" && onScanAgain ? (
              <ActionButton label={gt("Scan again")} onPress={onScanAgain} />
            ) : null}
          </View>
        </View>
      );
      break;
    }
    case "refused": {
      content = (
        <View collapsable={false} className="gap-3">
          <View collapsable={false} className="flex-row items-start gap-3">
            <SymbolView
              name="xmark.circle.fill"
              size={22}
              tintColorClassName="accent-danger-foreground"
              type="monochrome"
            />
            <View collapsable={false} className="min-w-0 flex-1 gap-1">
              <Text className="text-base font-goat-medium text-foreground">
                {gt("Pairing refused")}
              </Text>
              <Text className="text-sm leading-normal text-foreground-muted">
                {formatRefusalReason(view.reason, gt)}
              </Text>
            </View>
          </View>
          {onScanAgain ? <ActionButton label={gt("Scan again")} onPress={onScanAgain} /> : null}
        </View>
      );
      break;
    }
    case "not-paired": {
      const formatted = formatNotPairedReason(
        view.reason,
        { isIos: Platform.OS === "ios", ...(isOffline !== undefined ? { isOffline } : {}) },
        gt,
      );
      content = (
        <View collapsable={false} className="gap-3">
          <View collapsable={false} className="flex-row items-start gap-3">
            <SymbolView
              name="exclamationmark.circle"
              size={22}
              tintColorClassName="accent-danger-foreground"
              type="monochrome"
            />
            <View collapsable={false} className="min-w-0 flex-1 gap-1">
              <Text className="text-base font-goat-medium text-foreground">{gt("Not paired")}</Text>
              <Text className="text-sm leading-normal text-foreground-muted">
                {formatted.message}
              </Text>
            </View>
          </View>
          <View collapsable={false} className="flex-row flex-wrap gap-2">
            {formatted.showLocalNetworkSettings && onOpenSettings ? (
              <ActionButton label={gt("Open Settings")} onPress={onOpenSettings} tone="primary" />
            ) : null}
            {onScanAgain ? <ActionButton label={gt("Scan again")} onPress={onScanAgain} /> : null}
          </View>
        </View>
      );
      break;
    }
    case "not-confirmed": {
      content = (
        <View collapsable={false} className="gap-3">
          <View collapsable={false} className="flex-row items-start gap-3">
            <SymbolView
              name="clock"
              size={22}
              tintColorClassName="accent-icon-muted"
              type="monochrome"
            />
            <View collapsable={false} className="min-w-0 flex-1 gap-1">
              <Text className="text-base font-goat-medium text-foreground">
                {gt("Pairing not confirmed")}
              </Text>
              <Text className="text-sm leading-normal text-foreground-muted">
                {gt("Pairing was not confirmed in time.")}
              </Text>
            </View>
          </View>
          <View collapsable={false} className="flex-row flex-wrap gap-2">
            {onDiscardPending ? (
              <ActionButton label={gt("Discard and scan again")} onPress={onDiscardPending} />
            ) : onScanAgain ? (
              <ActionButton label={gt("Scan again")} onPress={onScanAgain} />
            ) : null}
          </View>
        </View>
      );
      break;
    }
    case "connect-once": {
      content = (
        <View collapsable={false} className="flex-row items-start gap-3">
          <SymbolView
            name="info.circle"
            size={22}
            tintColorClassName="accent-icon-muted"
            type="monochrome"
          />
          <Text className="min-w-0 flex-1 text-sm leading-normal text-foreground-muted">
            {gt("Open a connection to this machine once before pairing again.")}
          </Text>
        </View>
      );
      break;
    }
    case "pending-unresolved": {
      content = (
        <View collapsable={false} className="gap-3">
          <View collapsable={false} className="flex-row items-start gap-3">
            <SymbolView
              name="info.circle"
              size={22}
              tintColorClassName="accent-icon-muted"
              type="monochrome"
            />
            <Text className="min-w-0 flex-1 text-sm leading-normal text-foreground-muted">
              {gt("An earlier pairing attempt is still pending for this machine.")}
            </Text>
          </View>
          <View className="flex-row flex-wrap gap-2">
            {onResume ? <ActionButton label={gt("Resume pairing")} onPress={onResume} tone="primary" /> : null}
            {onDiscardPending ? (
              <ActionButton label={gt("Discard and scan again")} onPress={onDiscardPending} />
            ) : null}
          </View>
        </View>
      );
      break;
    }
    case "replacement-pending": {
      content = (
        <View collapsable={false} className="flex-row items-start gap-3">
          <SymbolView
            name="info.circle"
            size={22}
            tintColorClassName="accent-icon-muted"
            type="monochrome"
          />
          <Text className="min-w-0 flex-1 text-sm leading-normal text-foreground-muted">
            {gt("Connect once with your new phone key before replacing it again.")}
          </Text>
        </View>
      );
      break;
    }
    case "discarded": {
      content = (
        <View collapsable={false} className="gap-3">
          <View collapsable={false} className="flex-row items-start gap-3">
            <SymbolView
              name="info.circle"
              size={22}
              tintColorClassName="accent-icon-muted"
              type="monochrome"
            />
            <Text className="min-w-0 flex-1 text-sm leading-normal text-foreground-muted">
              {gt("Pairing attempt was cancelled.")}
            </Text>
          </View>
          {onScanAgain ? <ActionButton label={gt("Scan again")} onPress={onScanAgain} /> : null}
        </View>
      );
      break;
    }
    default: {
      const exhaustive: never = view;
      return exhaustive;
    }
  }

  return (
    <View
      collapsable={false}
      accessibilityLiveRegion="polite"
      className="gap-3 overflow-hidden rounded-[26px] border-continuous bg-grouped-card p-4"
    >
      {content}
      {error ? (
        <Text className="text-sm leading-normal text-danger-foreground">{error}</Text>
      ) : null}
    </View>
  );
}

function formatMachineSubtitle(
  machine: PenMachine,
  gt: SafeGTFn,
): {
  readonly text: string;
  readonly needsIdentityRetry: boolean;
  readonly isRefused: boolean;
} {
  if (machine.refusedAt !== undefined) {
    return {
      text: gt("Removed on machine · scan QR to pair again"),
      needsIdentityRetry: false,
      isRefused: true,
    };
  }
  if (!machine.environmentId || !machine.label) {
    return {
      text: gt("Completing setup…"),
      needsIdentityRetry: true,
      isRefused: false,
    };
  }
  const relaySuffix =
    machine.relays.length === 0
      ? gt("Tailscale or same network")
      : machine.relays.length === 1
        ? gt("1 relay")
        : gt("{count} relays", { count: machine.relays.length });
  return {
    text: gt("Paired · {relay}", { relay: relaySuffix }),
    needsIdentityRetry: false,
    isRefused: false,
  };
}

export function PairedPenMachinesSection(props: PairedPenMachinesSectionProps) {
  const gt = useSafeGT();
  const { machines, loading = false, error = null, retrying = false, onRetryIdentity } = props;

  if (!loading && !error && machines.length === 0) {
    return null;
  }

  return (
    <View collapsable={false} className="gap-2">
      <Text className="px-4 text-sm font-goat-medium text-foreground-muted">
        {gt("Paired machines")}
      </Text>
      {loading && machines.length === 0 ? (
        <View
          collapsable={false}
          className="flex-row items-center gap-3 rounded-[26px] border-continuous bg-grouped-card px-4 py-3.5"
        >
          <AppActivityIndicator />
          <Text className="text-sm text-foreground-muted">{gt("Loading paired machines…")}</Text>
        </View>
      ) : null}
      {machines.length > 0 ? (
        <View
          collapsable={false}
          className="overflow-hidden rounded-[26px] border-continuous bg-grouped-card"
        >
          {machines.map((machine, index) => {
            const status = formatMachineSubtitle(machine, gt);
            return (
              <View key={machine.nodeId} collapsable={false}>
                {index > 0 ? <View className="ml-4 border-t border-border-subtle" /> : null}
                <View
                  collapsable={false}
                  className="min-h-14 flex-row items-center justify-between gap-3 px-4 py-3"
                >
                  <View collapsable={false} className="min-w-0 flex-1 flex-row items-center gap-3">
                    <SymbolView
                      name="desktopcomputer"
                      size={20}
                      tintColorClassName={
                        status.isRefused ? "accent-danger-foreground" : "accent-icon-muted"
                      }
                      type="monochrome"
                    />
                    <View collapsable={false} className="min-w-0 flex-1 gap-0.5">
                      <Text numberOfLines={1} className="text-base text-foreground">
                        {machine.label ?? machine.nodeId}
                      </Text>
                      <Text
                        className={cn(
                          "text-sm leading-normal",
                          status.isRefused
                            ? "text-danger-foreground"
                            : "text-foreground-muted",
                        )}
                      >
                        {status.text}
                      </Text>
                    </View>
                  </View>
                  {status.needsIdentityRetry && onRetryIdentity ? (
                    <ActionButton
                      label={retrying ? gt("Retrying…") : gt("Retry")}
                      disabled={retrying}
                      onPress={onRetryIdentity}
                    />
                  ) : null}
                </View>
              </View>
            );
          })}
        </View>
      ) : null}
      {error ? (
        <Text
          accessibilityLiveRegion="polite"
          className="px-4 text-sm leading-normal text-danger-foreground"
        >
          {error}
        </Text>
      ) : null}
    </View>
  );
}
