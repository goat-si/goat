import { scopeThreadRef } from "@goat2/client-runtime/environment";
import type { EnvironmentId, RemoteSenderAttribution, ThreadId } from "@goat2/contracts";
import * as Haptics from "expo-haptics";
import type { ReactNode } from "react";
import { Pressable, View, type ColorValue } from "react-native";

import { SymbolView, type AppSymbolName } from "../../../components/ui/AppSymbol";
import { AppText as Text } from "../../../components/ui/AppText";
import { useSafeGT, type SafeGTFn } from "../../../i18n/safeGT";
import type { MobileInternalTurnKind } from "../../../lib/mobileInternalTurnNotice";
import { useQuietThreadShell } from "../../../state/entities";
import { OpenSenderThreadButton } from "../AgentMessageFold";
import { CopyTextButton } from "../CopyTextButton";
import { ThreadDisclosureChevron } from "../thread-work-log";

function iconForKind(kind: MobileInternalTurnKind): AppSymbolName {
  switch (kind) {
    case "cross_thread":
      return "bubble.left.and.bubble.right";
    case "watchdog":
      return "exclamationmark.triangle";
    case "runtime_note":
      return "arrow.clockwise";
    default:
      return "info.circle";
  }
}

function titleForKind(input: {
  readonly kind: MobileInternalTurnKind;
  readonly senderTitle: string | null;
  readonly isGoatSystemAttribution: boolean;
  readonly gt: SafeGTFn;
}): string {
  const { kind, senderTitle, isGoatSystemAttribution, gt } = input;
  switch (kind) {
    case "cross_thread":
      if (senderTitle) return gt("Sent by {title}", { title: senderTitle });
      if (isGoatSystemAttribution) return gt("Sent by GOAT");
      return gt("Update from another thread");
    case "watchdog":
      return gt("Watchdog notice");
    case "runtime_note":
      return gt("Runtime note");
    case "remote_reports":
      return gt("Thread report");
    case "decision":
      return gt("Decision update");
    default:
      return isGoatSystemAttribution ? gt("Sent by GOAT") : gt("System update");
  }
}

/**
 * Compact, left-aligned neutral recessed row for internal/cross-thread/watchdog/runtime-note turns
 * in normal (non-bot) threads. Never renders as a right-aligned user bubble or shows a "Read"
 * receipt. Obeys Recessed Precision INV-01 (neutral chrome), INV-02 (no side accent stripes),
 * INV-03 (borderless inner pills), INV-07 (>=12px text), and MNB-05 (>=44pt hit target).
 */
export function InternalSystemMessageRow(props: {
  readonly kind: MobileInternalTurnKind;
  readonly watchdogCode?: string | undefined;
  readonly isGoatSystemAttribution?: boolean | undefined;
  readonly environmentId: EnvironmentId;
  readonly senderThreadId?: ThreadId | undefined;
  readonly remoteSender?: RemoteSenderAttribution | undefined;
  readonly summary: string;
  readonly copyText: string;
  readonly timestampLabel: string;
  readonly expanded: boolean;
  readonly onToggle: () => void;
  readonly iconSubtleColor: ColorValue;
  readonly renderBody: () => ReactNode;
  readonly attachments?: ReactNode;
  readonly standingInstructions?: ReactNode;
}) {
  const gt = useSafeGT();
  const remoteSender = props.senderThreadId ? undefined : props.remoteSender;
  const senderShell = useQuietThreadShell(
    props.senderThreadId ? scopeThreadRef(props.environmentId, props.senderThreadId) : null,
  );
  const senderTitle = remoteSender?.title ?? (senderShell?.title.trim() || null);
  const title = titleForKind({
    kind: props.kind,
    senderTitle,
    isGoatSystemAttribution: props.isGoatSystemAttribution === true,
    gt,
  });
  const badgeText = props.watchdogCode ? props.watchdogCode.replace(/_/g, " ") : null;

  const toggle = () => {
    void Haptics.selectionAsync();
    props.onToggle();
  };

  return (
    <View className="mb-4 mt-1 w-full min-w-0">
      <View
        testID={`internal-system-message-${props.kind}`}
        className="w-full min-w-0 rounded-[18px] border border-subtle bg-card"
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={props.summary ? `${title}: ${props.summary}` : title}
          accessibilityHint={props.expanded ? gt("Hide details") : gt("Show details")}
          accessibilityState={{ expanded: props.expanded }}
          onPress={toggle}
          className="min-h-[44px] android:min-h-[48px] w-full px-3.5 py-2.5"
        >
          <View className="flex-row items-center gap-2">
            <SymbolView
              name={iconForKind(props.kind)}
              size={14}
              weight="medium"
              tintColor={props.iconSubtleColor}
              type="monochrome"
            />
            <Text numberOfLines={1} className="min-w-0 shrink font-goat-semibold text-xs text-foreground-secondary">
              {title}
            </Text>
            {badgeText ? (
              <View className="rounded-full bg-subtle px-2 py-0.5">
                <Text numberOfLines={1} className="font-goat-medium text-xs text-foreground-muted">
                  {badgeText}
                </Text>
              </View>
            ) : null}
            <View className="flex-1" />
            {props.timestampLabel ? (
              <Text className="shrink-0 font-goat-medium text-xs tabular-nums text-foreground-tertiary">
                {props.timestampLabel}
              </Text>
            ) : null}
            <ThreadDisclosureChevron
              expanded={props.expanded}
              collapsedDirection="down"
              size={11}
              tintColor={props.iconSubtleColor}
            />
          </View>
          {!props.expanded && props.summary ? (
            <Text numberOfLines={2} className="mt-1 text-sm text-foreground-muted">
              {props.summary}
            </Text>
          ) : null}
        </Pressable>

        {props.expanded ? (
          <View className="gap-2 px-3.5 pb-3 pt-0.5">
            {props.attachments}
            {props.standingInstructions}
            {props.renderBody()}
            <View className="flex-row items-center justify-between gap-2 pt-0.5">
              <View className="flex-row items-center gap-2">
                {props.senderThreadId || props.remoteSender ? (
                  <OpenSenderThreadButton
                    environmentId={props.environmentId}
                    senderThreadId={props.senderThreadId}
                    remoteSender={props.remoteSender}
                  />
                ) : null}
              </View>
              {props.copyText.trim().length > 0 ? (
                <CopyTextButton
                  accessibilityLabel={gt("Copy message")}
                  text={props.copyText}
                  tintColor={props.iconSubtleColor}
                  buttonSize={28}
                  iconSize={14}
                />
              ) : null}
            </View>
          </View>
        ) : null}
      </View>
    </View>
  );
}
