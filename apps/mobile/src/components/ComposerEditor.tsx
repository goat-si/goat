import * as Dialog from "./ui/Dialog";
import { ComposerContextId } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import { AsyncResult } from "effect/reactivity";
import { settlePromise, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { useEffect, useMemo, useRef, useState } from "react";
import type { EnvironmentId } from "@goat2/contracts";
import { encodeComposerContextFragment } from "@goat2/shared/composerContextClipboard";
import { collectComposerContextReferences } from "@goat2/shared/composerContextReferences";
import { ComposerEditor as NativeComposerEditor } from "../native/GoatComposerEditor";
import type { ComposerEditorProps as NativeComposerEditorProps } from "../native/GoatComposerEditor";
import {
  appendComposerDraftAttachments,
  composerContextImportsAtom,
  createComposerDraftContextHistory,
  getComposerDraftAfterSelection,
  getComposerDraftSnapshot,
  insertComposerDraftContext,
  insertComposerDraftText,
  rememberComposerDraftSelection,
  setComposerDraftContext,
  setComposerContextImporting,
  useComposerDraft,
} from "../state/use-composer-drafts";
import { importComposerContextClipboard } from "../lib/composerContextClipboard";
import { chipPastedThreadLinks } from "../lib/pastedThreadChips";
import { environmentThreadShells } from "../state/threads";
import { useThreadContextHosts } from "../lib/useThreadContextHosts";
import { startComposerDraftOperation } from "../state/composerDraftOperations";
import { appAtomRegistry } from "../state/atom-registry";
import { useAppChipIcons } from "../state/appChipIcons";
import { mobilePreferencesAtom } from "../state/preferences";
import { useOpenLinkedThread } from "../features/threads/useOpenLinkedThread";
import { ComposerContextSheet } from "./ComposerContextSheet";
import { AppText as Text } from "./ui/AppText";
import { useSafeGT } from "../i18n/safeGT";
import {
  composerDocumentAttachment,
  composerMentionPath,
  type ComposerDocumentAttachment,
} from "../lib/composerContext";

export type ComposerEditorProps = NativeComposerEditorProps & {
  readonly draftKey?: string | null;
  readonly hidden?: boolean;
  readonly environmentId?: EnvironmentId;
  readonly onOpenMention?: (path: string) => void;
  readonly onOpenAttachment?: (attachment: ComposerDocumentAttachment) => void;
  readonly chipsInert?: boolean;
  readonly onInertChipPress?: () => void;
};

export function ComposerEditor({
  draftKey,
  hidden,
  environmentId,
  onOpenMention,
  onOpenAttachment,
  chipsInert,
  onInertChipPress,
  ...props
}: ComposerEditorProps) {
  const gt = useSafeGT();
  const draft = useComposerDraft(draftKey ?? null);
  const verifiedHosts = useThreadContextHosts(environmentId ?? null);
  const appChipIconUris = useAppChipIcons(environmentId, props.value);
  const preferencesResult = useAtomValue(mobilePreferencesAtom);
  const preferredEnterBehavior = AsyncResult.isSuccess(preferencesResult)
    ? preferencesResult.value.composerEnterBehavior
    : undefined;
  const contextHistory = useMemo(() => createComposerDraftContextHistory(), [draftKey]);
  useEffect(() => () => contextHistory.dispose(), [contextHistory]);
  // The caret after a pasted link became a chip: the native editor then reports the raw paste's selection for the same
  // edit, which would land inside the new reference.
  const chippedCaret = useRef<{ readonly text: string; readonly caret: number } | null>(null);
  const changeText = (incoming: string) => {
    const before = draftKey ? getComposerDraftSnapshot(draftKey) : draft;
    // A pasted thread link (Copy thread, an agent's goat-thread:// link) becomes a thread chip, as on the web.
    // Guard reading quietThreadShellsAtom behind a multi-character insertion so single-character
    // typing or backspacing never forces a synchronous full-fleet shell scan on every keystroke.
    const mayContainPaste = incoming.length - before.text.length >= 2;
    const chipped =
      mayContainPaste && draftKey && environmentId && !props.readOnly && props.editable !== false
        ? chipPastedThreadLinks({
            previousText: before.text,
            text: incoming,
            environmentId,
            contextThreadId: null,
            shells: appAtomRegistry.get(environmentThreadShells.quietThreadShellsAtom),
          })
        : null;
    const text = chipped?.text ?? incoming;
    const restored = contextHistory.restore(
      text,
      draftKey ? getComposerDraftSnapshot(draftKey) : draft,
    );
    props.onChangeText(text);
    if (draftKey) {
      if (chipped) {
        const added = new Set<string>(chipped.records.map((record) => record.contextId));
        const kept = (restored.context?.records ?? []).filter(
          (record) => !added.has((record as { readonly contextId: string }).contextId),
        );
        setComposerDraftContext(draftKey, {
          ...restored.context,
          version: 1,
          records: [...kept, ...chipped.records],
        });
        rememberComposerDraftSelection(draftKey, text, { start: chipped.caret, end: chipped.caret });
        chippedCaret.current = { text, caret: chipped.caret };
      } else {
        chippedCaret.current = null;
        setComposerDraftContext(draftKey, restored.context);
      }
      appendComposerDraftAttachments(draftKey, restored.attachments, { allowOverflow: true });
    }
  };
  const [selected, setSelected] = useState<{ source: string; start: number; end: number } | null>(
    null,
  );
  const contextImports = useAtomValue(composerContextImportsAtom);
  const importing = draftKey ? contextImports[draftKey] === true : false;
  const pasteContext = async (
    clipboard: Parameters<NonNullable<NativeComposerEditorProps["onPasteContext"]>>[0],
  ) => {
    if (
      !draftKey ||
      appAtomRegistry.get(composerContextImportsAtom)[draftKey] ||
      props.readOnly ||
      props.editable === false
    )
      return;
    const insertion = { text: clipboard.value, ...clipboard.selection };
    const operation = startComposerDraftOperation(draftKey);
    const { signal } = operation;
    setComposerContextImporting(draftKey, true);
    const settled = await settlePromise(async () => {
      const retained = getComposerDraftAfterSelection(draftKey, insertion);
      const result = await importComposerContextClipboard(
        clipboard,
        retained.attachments.length,
        signal,
        retained.context?.records.length ?? 0,
        environmentId,
        verifiedHosts,
      );
      if (signal.aborted) return;
      if (!result) {
        insertComposerDraftText(draftKey, clipboard.text, insertion);
        return;
      }
      if (!insertComposerDraftContext(draftKey, result, insertion)) {
        Dialog.alert(
          "Could not paste context",
          "Remove some attachments or context items from the draft, then paste again.",
        );
        return;
      }
      const warnings: string[] = [];
      if (result.failures.length > 0)
        warnings.push(
          "Some attachments could not be copied. Reconnect to the source environment and copy them again.",
        );
      if (result.skippedThreads.length > 0)
        warnings.push(
          `${result.skippedThreads.map((title) => `"${title}"`).join(", ")} ${result.skippedThreads.length === 1 ? "is" : "are"} on another machine.`,
        );
      if (warnings.length > 0)
        Dialog.alert(
          "Some context is unavailable",
          [...warnings, "Those references are marked unavailable."].join("\n\n"),
        );
    });
    operation.finish();
    setComposerContextImporting(draftKey, false);
    if (AsyncResult.isFailure(settled) && !signal.aborted) {
      const error = squashAtomCommandFailure(settled);
      Dialog.alert(
        "Could not paste context",
        error instanceof Error ? error.message : "Try copying again.",
      );
    }
  };
  const clipboardFragment =
    environmentId && draft.context
      ? encodeComposerContextFragment({
          version: 1,
          source: { environmentId },
          records: draft.context.records.map((record) => {
            if (!("attachmentId" in record)) return record;
            const attachment = draft.attachments.find((entry) => entry.id === record.attachmentId);
            return {
              ...record,
              attachmentId:
                attachment?.uploadEnvironmentId === environmentId
                  ? (attachment.uploadedAttachmentId ?? record.attachmentId)
                  : record.attachmentId,
            };
          }),
        })
      : "";
  const openLinkedThread = useOpenLinkedThread();
  const selectedReference = selected
    ? collectComposerContextReferences(selected.source)[0]
    : undefined;
  const selectedSkillName = selected?.source.match(/^\p{Sc}(.+)$/u)?.[1];
  const selectedSkill = selectedSkillName
    ? props.skills?.find((skill) => skill.name === selectedSkillName)
    : undefined;
  const record = draft.context?.records.find(
    (entry) => entry.contextId === selectedReference?.contextId,
  );
  return (
    <>
      {/* Reset revision history with the recreated iOS view without aborting context imports. */}
      <NativeComposerEditor
        key={hidden ? "hidden" : "visible"}
        {...props}
        enterBehavior={props.enterBehavior ?? preferredEnterBehavior}
        onChangeText={changeText}
        readOnly={props.readOnly || importing}
        onSubmit={importing ? undefined : props.onSubmit}
        appChipIconUris={appChipIconUris}
        clipboardFragment={clipboardFragment ?? undefined}
        onPasteContext={(clipboard) => void pasteContext(clipboard)}
        context={draft.context}
        onContextPress={(selection) => {
          if (chipsInert) {
            onInertChipPress?.();
            return;
          }
          const path = composerMentionPath(selection.source, draft.context);
          if (path && onOpenMention) {
            onOpenMention(path);
            return;
          }
          const document = composerDocumentAttachment(selection.source, draft.context);
          if (document && onOpenAttachment) {
            onOpenAttachment(document);
            return;
          }
          setSelected(selection);
        }}
        onSelectionChange={(raw) => {
          const draftText = draftKey ? getComposerDraftSnapshot(draftKey).text : props.value;
          const pending = chippedCaret.current;
          chippedCaret.current = null;
          const selection =
            pending !== null && pending.text === draftText ? { start: pending.caret, end: pending.caret } : raw;
          if (draftKey) rememberComposerDraftSelection(draftKey, draftText, selection);
          props.onSelectionChange?.(selection);
        }}
      />
      {importing ? (
        <Text className="py-2 text-xs text-foreground-muted">{gt("Copying context…")}</Text>
      ) : null}
      {selected && (selectedReference || selectedSkill) ? (
        <ComposerContextSheet
          label={
            selectedReference?.label ?? selectedSkill?.displayName ?? selectedSkill?.name ?? "Skill"
          }
          record={
            record ??
            (selectedSkill
              ? {
                  version: 1,
                  kind: "skill",
                  contextId: ComposerContextId.make("skill-preview"),
                  label: selectedSkill.name,
                  name: selectedSkill.name,
                }
              : undefined)
          }
          {...(selectedSkill?.description ? { skillDescription: selectedSkill.description } : {})}
          {...(selectedSkill?.path && onOpenMention
            ? {
                onOpenSkill: () => {
                  setSelected(null);
                  onOpenMention(selectedSkill.path!);
                },
              }
            : {})}
          onOpenThread={(thread) => {
            setSelected(null);
            openLinkedThread({
              environmentId: String(thread.environmentId),
              threadId: String(thread.threadId),
            });
          }}
          environmentId={environmentId ?? draft.project?.environmentId}
          projectId={draft.project?.projectId}
          records={draft.context?.records}
          attachments={draft.attachments}
          onClose={() => setSelected(null)}
          onRemove={
            props.readOnly || props.editable === false
              ? undefined
              : () => {
                  if (props.value.slice(selected.start, selected.end) === selected.source) {
                    changeText(
                      props.value.slice(0, selected.start) + props.value.slice(selected.end),
                    );
                    props.onSelectionChange?.({ start: selected.start, end: selected.start });
                  }
                  setSelected(null);
                }
          }
        />
      ) : null}
    </>
  );
}
export type {
  ComposerEditorHandle,
  ComposerEditorSelection,
  ComposerTextPaste,
} from "../native/GoatComposerEditor";
