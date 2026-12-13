import { Button } from "../../components/ui/Button";
import type {
  ProviderApprovalDecision,
  ProviderApprovalOption,
  ProviderRequestKind,
  RuntimeRequestId,
} from "@goat2/contracts";
import {
  type ApprovalTextPart,
  approvalTextParts,
  FULL_ACCESS_OVERRIDE_QUESTION,
  fullAccessOverrideExplanation,
  isApprovalRequestNoLongerOpen,
} from "@goat2/client-runtime/state/thread-requests";
import { type ComponentRef, useRef, useState } from "react";
import {
  type LayoutChangeEvent,
  Pressable,
  ScrollView,
  type StyleProp,
  View,
  type ViewStyle,
} from "react-native";
import Animated, { type AnimatedStyle } from "react-native-reanimated";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { useSafeGT } from "../../i18n/safeGT";
import type { PendingApproval } from "../../lib/threadActivity";
import { approvalActionsFitPinned } from "./approvalCardLayout";

export interface PendingApprovalCardProps {
  readonly canOperateThread: boolean;
  readonly approval: PendingApproval;
  readonly respondingApprovalId: RuntimeRequestId | null;
  /** Caps the card; the request text scrolls while the actions stay in view. */
  readonly maxHeightStyle?: StyleProp<AnimatedStyle<StyleProp<ViewStyle>>>;
  /**
   * The answer's result. One the machine refuses because the request is no longer open (another
   * device or the agent settled it first) turns the card into a closed notice without buttons.
   */
  readonly onRespond: (
    requestId: RuntimeRequestId,
    decision: ProviderApprovalDecision,
  ) => Promise<unknown>;
}

const DEFAULT_APPROVAL_OPTIONS: ReadonlyArray<ProviderApprovalOption> = [
  { decision: "accept", label: "Allow once" },
  { decision: "acceptForSession", label: "Allow session" },
  { decision: "decline", label: "Decline" },
];

const SINGLE_CALL_APPROVAL_OPTIONS: ReadonlyArray<ProviderApprovalOption> = [
  { decision: "accept", label: "Allow once" },
  { decision: "decline", label: "Decline" },
];

const SIGNIN_APPROVAL_OPTIONS: ReadonlyArray<ProviderApprovalOption> = [
  { decision: "accept", label: "Continue" },
  { decision: "cancel", label: "Cancel" },
];

const CUA_RESUME_APPROVAL_OPTIONS: ReadonlyArray<ProviderApprovalOption> = [
  { decision: "accept", label: "Resume" },
  { decision: "decline", label: "Keep paused" },
];

const CUA_PERMISSION_APPROVAL_OPTIONS: ReadonlyArray<ProviderApprovalOption> = [
  { decision: "accept", label: "Check again" },
  { decision: "cancel", label: "Not now" },
];

const CUA_HUMAN_PAUSE_PATTERN =
  /paused,\s*you\s+used\s+the\s+screen|stopped\s+sending\s+input\s+to\s+apps\s+when\s+you\s+used\s+the\s+mouse\s+or\s+keyboard/i;
const CUA_PERMISSION_TEXT_PATTERN =
  /accessibility|screen\s*(?:&|and)?\s*(?:system\s+audio\s+)?recording|computer[\s-]use\s+permission|helper\s+(?:did\s+not|didn't)\s+(?:answer|respond)|wayland[_\s-]*portal|desktop\s+portal|at[\s_-]*spi|toolkit-accessibility|uac[_\s-]*secure[_\s-]*desktop|secure\s+desktop|session[\s_-]*0|uia[_\s-]*helper|ui\s+automation/i;
const SINGLE_CALL_APPROVAL_TEXT_PATTERN = /this\s+exact\s+single\s+call\s+only|code[\s_-]*cell/i;

const APPROVAL_TITLE: Record<ProviderRequestKind, string> = {
  command: "Run a command",
  "file-read": "Read a file",
  "file-change": "Change files",
  "mcp-elicitation": "App access",
  permission: "App permission",
};

interface ApprovalPresentation {
  readonly badge: string;
  readonly title: string;
  readonly symbol: "exclamationmark.shield" | "desktopcomputer" | "pause" | "person.crop.circle";
  readonly fallbackOptions: ReadonlyArray<ProviderApprovalOption>;
}

function resolveApprovalPresentation(approval: PendingApproval): ApprovalPresentation {
  const appName = approval.appName?.trim() ?? "";
  const isCuaId = String(approval.requestId).startsWith("cua_");
  const combined = `${appName} ${approval.detail ?? ""} ${approval.reason ?? ""}`;

  if (appName === "Sign in") {
    return {
      badge: "Sign-in required",
      title: "Sign in",
      symbol: "person.crop.circle",
      fallbackOptions: SIGNIN_APPROVAL_OPTIONS,
    };
  }
  if (appName === "Computer use paused" || (isCuaId && CUA_HUMAN_PAUSE_PATTERN.test(combined))) {
    return {
      badge: "Computer use paused",
      title: "Resume computer use",
      symbol: "pause",
      fallbackOptions: CUA_RESUME_APPROVAL_OPTIONS,
    };
  }
  if (
    appName === "Computer use permission" ||
    (isCuaId && CUA_PERMISSION_TEXT_PATTERN.test(combined))
  ) {
    return {
      badge: "Computer use permission",
      title: "Permission required",
      symbol: "desktopcomputer",
      fallbackOptions: CUA_PERMISSION_APPROVAL_OPTIONS,
    };
  }
  if (appName.startsWith("Computer use") || isCuaId) {
    const target = appName.startsWith("Computer use:")
      ? appName.slice("Computer use:".length).trim()
      : appName;
    return {
      badge: "Computer use approval",
      title: target.length > 0 ? target : "Computer use",
      symbol: "desktopcomputer",
      fallbackOptions: SINGLE_CALL_APPROVAL_OPTIONS,
    };
  }
  return {
    badge: "Approval needed",
    title: appName.length > 0 ? appName : APPROVAL_TITLE[approval.requestKind],
    symbol: "exclamationmark.shield",
    fallbackOptions: SINGLE_CALL_APPROVAL_TEXT_PATTERN.test(combined)
      ? SINGLE_CALL_APPROVAL_OPTIONS
      : DEFAULT_APPROVAL_OPTIONS,
  };
}

type MeasuredPart = "header" | "actions" | "card";

export function PendingApprovalCard(props: PendingApprovalCardProps) {
  const gt = useSafeGT();
  const presentation = resolveApprovalPresentation(props.approval);
  const options: ReadonlyArray<ProviderApprovalOption> =
    props.approval.options && props.approval.options.length > 0
      ? props.approval.options
      : presentation.fallbackOptions;
  const warning = options.find((option) => option.warning)?.warning;
  const canRespond = props.approval.responseCapability === "live";
  const isResponding = props.respondingApprovalId === props.approval.requestId;
  // First reply wins (Part 7-02): kept per request, so a card reused for the next one starts open.
  const [closedRequestId, setClosedRequestId] = useState<RuntimeRequestId | null>(null);
  const closed = closedRequestId === props.approval.requestId;
  const disabled = !canRespond || isResponding || closed;
  const respond = (decision: ProviderApprovalDecision) => {
    const requestId = props.approval.requestId;
    const markClosed = (outcome: unknown) => {
      if (isApprovalRequestNoLongerOpen(outcome)) setClosedRequestId(requestId);
    };
    void props.onRespond(requestId, decision).then(markClosed, markClosed);
  };
  const [explanationOpen, setExplanationOpen] = useState(false);
  const [measured, setMeasured] = useState({ header: 0, actions: 0, card: 0 });
  const measure = (part: MeasuredPart) => (event: LayoutChangeEvent) => {
    const height = event.nativeEvent.layout.height;
    setMeasured((current) => (current[part] === height ? current : { ...current, [part]: height }));
  };
  const pinned = approvalActionsFitPinned({
    headerHeight: measured.header,
    actionsHeight: measured.actions,
    cardHeight: measured.card,
  });

  const header = (
    <View className="gap-3" onLayout={measure("header")}>
      <View className="flex-row items-center gap-1.5">
        <SymbolView
          name={presentation.symbol}
          size={13}
          tintColorClassName="accent-warning-foreground"
          type="monochrome"
        />
        <Text
          accessibilityRole="header"
          className="font-goat-medium text-xs text-warning-foreground"
        >
          {presentation.badge}
        </Text>
      </View>
      <Text className="font-goat-bold text-lg text-foreground">{presentation.title}</Text>
    </View>
  );
  const detail = props.approval.detail ? approvalTextParts(props.approval.detail) : null;
  const request = (
    <>
      {detail ? (
        detail.hiddenLength > 0 ? (
          <>
            <ApprovalTextScroll parts={detail.parts} />
            <Text className="font-sans text-xs leading-normal text-warning-foreground">
              {detail.hiddenLength === 1
                ? `… ${detail.hiddenLength.toLocaleString()} character in the middle is not shown. The text ends with:`
                : `… ${detail.hiddenLength.toLocaleString()} characters in the middle are not shown. The text ends with:`}
            </Text>
            <ApprovalTextScroll parts={detail.tail} fromEnd />
          </>
        ) : (
          <ApprovalTextParts parts={detail.parts} />
        )
      ) : null}
      {props.approval.reason ? (
        <Text className="font-sans text-xs leading-normal text-warning-foreground">
          {props.approval.reason}
        </Text>
      ) : null}
      {props.approval.fullAccessOverride ? (
        <Pressable
          accessibilityRole="button"
          accessibilityState={{ expanded: explanationOpen }}
          onPress={() => setExplanationOpen((open) => !open)}
        >
          <Text className="font-goat-bold text-xs text-foreground-secondary underline">
            {FULL_ACCESS_OVERRIDE_QUESTION}
          </Text>
          {explanationOpen ? (
            <Text className="mt-1 font-sans text-xs leading-normal text-foreground-muted">
              {fullAccessOverrideExplanation(props.approval.fullAccessOverride)}
            </Text>
          ) : null}
        </Pressable>
      ) : null}
      {!canRespond ? (
        <Text className="font-sans text-sm leading-5 text-foreground-muted">
          {gt(
            "The provider process for this request is no longer available. Interrupt or restart the run to continue.",
          )}
        </Text>
      ) : null}
      {warning ? (
        <Text className="font-sans text-xs leading-normal text-warning-foreground">{warning}</Text>
      ) : null}
    </>
  );
  const actions = closed ? (
    <View className="gap-1" accessibilityLiveRegion="polite" onLayout={measure("actions")}>
      <Text className="font-goat-medium text-sm text-foreground">
        {gt("This request is no longer open")}
      </Text>
      <Text className="font-sans text-xs leading-normal text-foreground-muted">
        {gt("Another device may have answered it, or the agent closed it. Nothing more to do here.")}
      </Text>
    </View>
  ) : (
    <View className="gap-3" onLayout={measure("actions")}>
      <View className="flex-row flex-wrap gap-2">
        {options.map((option) => (
          <Button
            key={option.decision}
            label={option.label}
            tone={option.decision === "accept" ? "primary" : "secondary"}
            compact
            disabled={disabled || !props.canOperateThread}
            onPress={() => respond(option.decision)}
          />
        ))}
      </View>
      {isResponding ? (
        <Text accessibilityLiveRegion="polite" className="font-sans text-xs text-foreground-muted">
          {gt("Waiting for thread update…")}
        </Text>
      ) : null}
      {!props.canOperateThread ? (
        <Text className="font-sans text-xs text-foreground-muted">
          {gt("This connection cannot respond to approvals.")}
        </Text>
      ) : null}
    </View>
  );
  const scrollProps = {
    bounces: false,
    className: "min-h-0",
    contentContainerClassName: "gap-3",
    keyboardShouldPersistTaps: "handled",
    nestedScrollEnabled: true,
    style: { flexShrink: 1 },
  } as const;

  return (
    <Animated.View
      className="gap-3 overflow-hidden rounded-[20px] border border-border bg-card-alt p-4"
      style={props.maxHeightStyle}
      onLayout={measure("card")}
    >
      {pinned ? (
        <>
          {header}
          <ScrollView {...scrollProps}>{request}</ScrollView>
          {actions}
        </>
      ) : (
        // Too little room to pin the actions beside the request: scroll everything so they stay reachable.
        <ScrollView {...scrollProps}>
          {header}
          {request}
          {actions}
        </ScrollView>
      )}
    </Animated.View>
  );
}

/**
 * One end of text too long to show in full, in a box that scrolls on its own, so the note, the
 * other end and the buttons stay within reach. The end opens on its last line.
 */
function ApprovalTextScroll(props: {
  readonly parts: ReadonlyArray<ApprovalTextPart>;
  readonly fromEnd?: boolean;
}) {
  const box = useRef<ComponentRef<typeof ScrollView>>(null);
  return (
    <ScrollView
      ref={box}
      className="max-h-40"
      nestedScrollEnabled
      onContentSizeChange={
        props.fromEnd ? () => box.current?.scrollToEnd({ animated: false }) : undefined
      }
    >
      <ApprovalTextParts parts={props.parts} />
    </ScrollView>
  );
}

function ApprovalTextParts(props: { readonly parts: ReadonlyArray<ApprovalTextPart> }) {
  return (
    <Text selectable className="font-sans text-sm leading-normal text-foreground-secondary">
      {props.parts.map((part, index) =>
        part.named ? (
          // Tinted only: a second font inside wrapped lines makes Android lay the text out shorter
          // than it draws, which cuts off its last lines.
          // oxlint-disable-next-line react/no-array-index-key -- parts never reorder and two may read alike
          <Text key={index} className="text-warning-foreground">
            {part.text}
          </Text>
        ) : (
          part.text
        ),
      )}
    </Text>
  );
}
