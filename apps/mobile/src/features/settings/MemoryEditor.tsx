import { useSafeGT } from "../../i18n/safeGT";
import { RegistryContext, useAtomSet, useAtomValue } from "@effect/atom-react";
import { useNavigation, usePreventRemove } from "@react-navigation/native";
import {
  type EnvironmentId,
  MemoryId,
  type MemoryItem,
  type MemoryOperationId,
  type MemoryScope,
  type MemorySpaceId,
} from "@goat2/contracts";
import { memoryScopeLabel } from "@goat2/client/memory-browsing";
import {
  memorySaveMessage,
  memorySaveNeedsReview,
  memorySaveStatus,
  type MemorySaveStatus,
} from "@goat2/client-runtime/state/memory";
import { useCallback, useContext, useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { View } from "react-native";
import * as Crypto from "expo-crypto";
import * as Dialog from "../../components/ui/Dialog";
import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { SheetHeader } from "../../components/ui/SheetHeader";
import { useHardwareBack } from "../../lib/backHandler";
import { memoryEnvironment as memory } from "../../state/memory";
import { useAtomCommand } from "../../state/use-atom-command";
import { Action, Copy, Field, operationId } from "./memoryScreenParts";
import { useMemorySubHeader } from "./memorySubHeaderContext";
import {
  memoryDraftId,
  type MemoryEditStart,
  type useMemoryEditSession,
} from "./useMemoryEditSession";

/** Edits an existing memory from start, or writes a new one when there is no start. */
export function MemoryEditor({
  environmentId,
  memorySpaceId,
  scope,
  scopeLabel,
  start,
  seedText,
  edited = true,
  masked = false,
  onTextChange,
  onSaveStart,
  onSaveSettled,
  onReviewLatest,
  onClose,
}: {
  readonly environmentId: EnvironmentId;
  readonly memorySpaceId: MemorySpaceId;
  readonly scope: MemoryScope;
  readonly scopeLabel?: string;
  readonly start?: MemoryEditStart;
  /** The visible body that seeds the draft when the editor opens. */
  readonly seedText?: string;
  /** An existing memory can be saved only once the person has changed the draft. */
  readonly edited?: boolean;
  /** Hides the text while a reread decides whether an untouched edit still stands. */
  readonly masked?: boolean;
  readonly onTextChange?: (text: string) => void;
  readonly onSaveStart?: () => void;
  readonly onSaveSettled?: (status: MemorySaveStatus) => void;
  readonly onReviewLatest?: () => void;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const registry = useContext(RegistryContext);
  const [id] = useState(() => start?.memoryId ?? MemoryId.make(Crypto.randomUUID()));
  const draftAtom = useMemo(
    () =>
      memory.draftAtom({
        environmentId,
        input: { memorySpaceId },
        draftId: memoryDraftId(id),
      }),
    [environmentId, memorySpaceId, id],
  );
  const text = useAtomValue(draftAtom);
  const setDraft = useAtomSet(draftAtom);
  const allowed = useAtomValue(memory.upsert.permissionAtom(environmentId));
  const upsert = useAtomCommand(memory.upsert, { reportFailure: false });
  const [pending, setPending] = useState(false);
  const [status, setStatus] = useState<MemorySaveStatus | null>(null);
  const error = status && memorySaveMessage[status];
  const needsReview = memorySaveNeedsReview(status);
  const retry = status === "uncertain";
  const intent = useRef<MemoryOperationId | null>(null);
  const busy = useRef(false);
  const savedRef = useRef(false);
  const mounted = useRef(true);
  const seed = useEffectEvent(() =>
    start && seedText !== undefined
      ? { text: seedText, memoryIds: [id], expectedHeads: [start.revisionId] }
      : { text: "", memoryIds: [] },
  );
  // oxlint-disable-next-line goat/react-effect-budget -- the shared draft atom lives outside React; it is seeded once on open with the starting version and cleared on close
  useEffect(() => {
    mounted.current = true;
    registry.set(draftAtom, seed());
    return () => {
      mounted.current = false;
      registry.set(draftAtom, null);
    };
  }, [registry, draftAtom]);
  async function save() {
    const current = registry.get(draftAtom);
    if (
      masked ||
      needsReview ||
      !edited ||
      !current?.trim() ||
      busy.current ||
      !registry.get(memory.upsert.permissionAtom(environmentId))
    )
      return;
    if (intent.current === null) intent.current = operationId();
    const requested = intent.current;
    busy.current = true;
    setPending(true);
    setStatus(null);
    onSaveStart?.();
    // The command reports a failed request in its result; it does not throw.
    const result = await upsert({
      environmentId,
      input: {
        memorySpaceId,
        operationId: requested,
        memoryId: id,
        expectedHeads: start ? [start.revisionId] : [],
        scope: start?.scope ?? scope,
        assertionKind: start?.assertionKind ?? "fact",
        payload: {
          text: current,
          evidence: start?.evidence ?? [{ origin: "user", messageIds: [] }],
          derivedFromMemoryRevisions: start?.derivedFromMemoryRevisions ?? [],
        },
        baseBoundary: null,
      },
    });
    busy.current = false;
    // Its own change signal may have dropped the draft already; the reply still decides.
    if (!mounted.current) return;
    setPending(false);
    if (!registry.get(memory.upsert.permissionAtom(environmentId))) return;
    const settled = memorySaveStatus(result);
    if (settled !== "uncertain") intent.current = null;
    setStatus(settled);
    onSaveSettled?.(settled);
    if (settled === "accepted" || settled === "pending") {
      savedRef.current = true;
      onClose();
    }
  }
  const editorTitle = start ? gt("Edit memory") : gt("New memory");
  const hasUnsavedChanges = start ? edited : Boolean(text?.trim());
  const confirmDiscard = useCallback(
    (onDiscard: () => void) => {
      Dialog.alert(gt("Discard changes?"), gt("Your unsaved changes will be lost."), [
        { text: gt("Keep editing"), style: "cancel" },
        { text: gt("Discard changes"), style: "destructive", onPress: onDiscard },
      ]);
    },
    [gt],
  );
  const guardedClose = useCallback(() => {
    if (savedRef.current) {
      onClose();
      return;
    }
    if (pending || busy.current) {
      Dialog.alert(
        gt("Saving memory"),
        gt("Wait for the save request to finish before closing."),
      );
      return;
    }
    if (hasUnsavedChanges) {
      confirmDiscard(onClose);
      return;
    }
    onClose();
  }, [confirmDiscard, gt, hasUnsavedChanges, onClose, pending]);
  usePreventRemove(pending || hasUnsavedChanges, ({ data }) => {
    if (savedRef.current) {
      navigation.dispatch(data.action);
      return;
    }
    if (pending || busy.current) {
      Dialog.alert(
        gt("Saving memory"),
        gt("Wait for the save request to finish before closing."),
      );
      return;
    }
    confirmDiscard(() => navigation.dispatch(data.action));
  });
  const hasNativeHeader = useMemorySubHeader({
    title: editorTitle,
    backLabel: gt("Close editor"),
    onBack: guardedClose,
  });
  useHardwareBack(true, () => {
    guardedClose();
    return true;
  });
  const scrollBody = (
    <ScreenScrollView contentInsetAdjustmentBehavior="automatic">
      <Copy>
        {gt("Save to: {scope}", { scope: scopeLabel ?? memoryScopeLabel(start?.scope ?? scope) })}
      </Copy>
      {text === null && !pending ? (
        <Copy>{gt("The draft is no longer available. Close and reopen this memory.")}</Copy>
      ) : (
        <>
          <Field
            label={gt("Memory text")}
            value={masked ? "" : (text ?? "")}
            onChange={(value) => {
              setDraft({ text: value, memoryIds: start ? [id] : [] });
              onTextChange?.(value);
            }}
            disabled={masked || pending || retry || needsReview || !allowed}
            multiline
          />
          {needsReview ? (
            onReviewLatest && <Action label={gt("Review latest memory")} onPress={onReviewLatest} />
          ) : (
            <Action
              label={retry ? gt("Retry save request") : gt("Save memory")}
              onPress={() => void save()}
              disabled={!allowed || pending || masked || !edited || !text?.trim()}
            />
          )}
        </>
      )}
      {error ? <Copy>{error}</Copy> : null}
    </ScreenScrollView>
  );
  if (hasNativeHeader) return scrollBody;
  return (
    <View className="flex-1 bg-sheet">
      <SheetHeader
        presentation="inline"
        title={editorTitle}
        onClose={guardedClose}
        accessibilityLabel={gt("Close editor")}
        dismissDisabled={pending}
        showBottomBorder
      />
      {scrollBody}
    </View>
  );
}

export function MemoryEditRecovery({
  session,
  item,
  canWrite,
}: {
  session: ReturnType<typeof useMemoryEditSession>;
  item: MemoryItem | null;
  canWrite: boolean;
}) {
  const gt = useSafeGT();
  return (
    <>
      {session.saveMessage ? <Copy>{session.saveMessage}</Copy> : null}
      {session.needsReview && canWrite ? (
        <Action label={gt("Review latest memory")} onPress={session.reviewLatest} />
      ) : null}
      {session.reviewing && session.ownRequest !== "pending" && item?.status === "active" ? (
        <Copy>{gt("Current revision: {revisionId}", { revisionId: item.revision.revisionId })}</Copy>
      ) : null}
    </>
  );
}
