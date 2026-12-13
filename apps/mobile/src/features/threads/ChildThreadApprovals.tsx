import { useAtomValue } from "@effect/atom-react";
import { AuthOrchestrationOperateScope, type ScopedThreadRef } from "@goat2/contracts";
import {
  type ChildThreadApproval,
  isApprovalRequestNoLongerOpen,
} from "@goat2/client-runtime/state/thread-requests";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import { Atom } from "effect/reactivity";
import { useEffect, useRef, useState } from "react";
import { useEnvironmentScope } from "../../state/session";
import { ScrollView, View } from "react-native";
import Animated, { useAnimatedStyle, type DerivedValue } from "react-native-reanimated";
import { AppText } from "../../components/ui/AppText";
import { childThreadApprovalsAtom, threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { decisionResponseErrorMessage } from "../decisions/inboxBadge";
import { ChildApprovalContext, type WaitingWorker } from "./ChildApprovalContext";
import { PendingApprovalCard } from "./PendingApprovalCard";

function ChildApproval({ entry }: { entry: ChildThreadApproval }) {
  const canRespond = useEnvironmentScope(entry.thread.environmentId, AuthOrchestrationOperateScope);
  const respond = useAtomCommand(threadEnvironment.respondToApproval, { reportFailure: false });
  const [responding, setResponding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  return (
    <View className="mx-3.5 my-2 gap-2">
      <AppText className="font-goat-bold text-sm text-foreground">
        Approval from {entry.title}
      </AppText>
      <PendingApprovalCard
        canOperateThread={canRespond}
        approval={entry.approval}
        respondingApprovalId={responding ? entry.approval.requestId : null}
        onRespond={async (requestId, decision) => {
          if (!canRespond || inFlight.current || responding) return;
          inFlight.current = true;
          setResponding(true);
          setError(null);
          let result: Awaited<ReturnType<typeof respond>> | undefined;
          let thrownError: unknown = null;
          let didThrow = false;
          try {
            result = await respond({
              environmentId: entry.thread.environmentId,
              input: { threadId: entry.thread.threadId, requestId, decision },
            });
          } catch (thrown) {
            didThrow = true;
            thrownError = thrown;
          }
          if (didThrow) {
            inFlight.current = false;
            if (mounted.current) {
              // A request settled elsewhere is not an error: the card says it is closed.
              if (!isApprovalRequestNoLongerOpen(thrownError))
                setError(
                  decisionResponseErrorMessage(thrownError, "Failed to submit approval decision."),
                );
              setResponding(false);
            }
            if (isApprovalRequestNoLongerOpen(thrownError)) return thrownError;
          } else if (result !== undefined && result._tag === "Failure") {
            inFlight.current = false;
            if (mounted.current) {
              if (!isAtomCommandInterrupted(result) && !isApprovalRequestNoLongerOpen(result)) {
                const failure = squashAtomCommandFailure(result);
                setError(
                  decisionResponseErrorMessage(failure, "Failed to submit approval decision."),
                );
              }
              setResponding(false);
            }
          }
          // On Success, hold the busy lock until the thread projection removes this approval.
          return result;
        }}
      />
      {error !== null ? (
        <AppText
          accessibilityRole="alert"
          accessibilityLiveRegion="polite"
          className="font-sans text-sm text-danger-foreground"
        >
          {error}
        </AppText>
      ) : null}
    </View>
  );
}

const NO_APPROVALS = Atom.make<ReadonlyArray<ChildThreadApproval>>([]);

export function ChildThreadApprovals(props: {
  readonly threadRef?: ScopedThreadRef | null;
  readonly approvals?: ReadonlyArray<ChildThreadApproval>;
  readonly workers?: ReadonlyArray<WaitingWorker>;
  readonly maxHeight?: DerivedValue<number>;
  readonly onOpenWorker?: (thread: ScopedThreadRef) => void;
}) {
  const { maxHeight, onOpenWorker } = props;
  const children = useAtomValue(
    props.threadRef ? childThreadApprovalsAtom(props.threadRef) : NO_APPROVALS,
  );
  const approvals = props.approvals ?? children;
  const heightStyle = useAnimatedStyle(() => ({
    maxHeight: maxHeight ? Math.min(320, maxHeight.value / 2) : 240,
  }));
  const workers = props.workers ?? approvals;
  if (approvals.length === 0 && (!onOpenWorker || workers.length === 0)) return null;
  return (
    <Animated.View style={heightStyle} className="overflow-hidden">
      <ScrollView keyboardShouldPersistTaps="handled" nestedScrollEnabled style={{ flexShrink: 1 }}>
        {onOpenWorker && workers.length > 0 ? (
          <ChildApprovalContext approvals={workers} onOpenWorker={onOpenWorker} />
        ) : null}
        {approvals.map((entry) => (
          <ChildApproval
            key={JSON.stringify([
              entry.thread.environmentId,
              entry.thread.threadId,
              entry.approval.requestId,
            ])}
            entry={entry}
          />
        ))}
      </ScrollView>
    </Animated.View>
  );
}
