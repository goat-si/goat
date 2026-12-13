// L4 host adapter for Declarative GenUI Interactive Cards (PRD Part 6).
// Connects L3 features/genui to localized copy, clipboard, workspace file panel, and follow-up dispatch.
import "../i18n/groups/genui.ts";
import type { ReactNode } from "react";
import type { GenUiResolvedIntent } from "@goat2/client/genui";
import { GenUiCard, type GenUiCardCopy } from "../features/genui/index.ts";
import { useLiveVisualFollowUp } from "../components/chat/liveVisualFollowUp.ts";
import { useWebT } from "../i18n/index.ts";

export interface GenUiCardHostProps {
  readonly code: string;
  readonly isFinal: boolean;
  readonly title?: string | undefined;
  readonly canOperateHost?: boolean | undefined;
  readonly canOpenFiles?: boolean | undefined;
  readonly onFollowUp?: ((prompt: string) => void) | undefined;
  readonly onOpenFile?: ((relativePath: string, line?: number) => void) | undefined;
  readonly fallback?: ReactNode;
}

export function GenUiCardHost(props: GenUiCardHostProps) {
  const t = useWebT();
  const followUp = useLiveVisualFollowUp(
    props.onFollowUp ? (req) => props.onFollowUp?.(req.prompt) : undefined,
  );
  const copy: GenUiCardCopy = {
    streamingLabel: t("genui.streaming"),
    dismissedLabel: t("genui.dismissed"),
    restoreLabel: t("genui.restore"),
    dismissLabel: t("genui.dismiss"),
    copiedLabel: t("genui.copied"),
    copyLabel: t("genui.copy"),
    resetLabel: t("genui.reset"),
    expandLabel: t("genui.expand"),
    collapseLabel: t("genui.collapse"),
    commandProposalPrefix: t("genui.commandProposalPrefix"),
    openFileUnavailable: t("genui.openFileUnavailable"),
    actionSent: t("genui.actionSent"),
  };

  const handleIntent = (intent: GenUiResolvedIntent): boolean => {
    switch (intent.kind) {
      case "send_prompt":
        if (props.canOperateHost !== false && followUp && intent.text.trim().length > 0) {
          followUp({ prompt: intent.text, title: props.title });
          return true;
        }
        return false;
      case "submit_form":
        if (props.canOperateHost !== false && followUp && intent.summaryText.trim().length > 0) {
          followUp({ prompt: intent.summaryText, title: intent.title ?? props.title });
          return true;
        }
        return false;
      case "run_command_proposal":
        if (props.canOperateHost !== false && followUp && intent.command.trim().length > 0) {
          const rationale = intent.rationale ? `\n${intent.rationale}` : "";
          followUp({
            prompt: `${copy.commandProposalPrefix}\n\`\`\`sh\n${intent.command}\n\`\`\`${rationale}`,
            title: props.title,
          });
          return true;
        }
        return false;
      case "copy_text":
        if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
          void navigator.clipboard.writeText(intent.text).catch(() => undefined);
          return true;
        }
        return false;
      case "open_file":
        if (props.canOpenFiles && props.canOperateHost !== false && props.onOpenFile) {
          props.onOpenFile(intent.relativePath, intent.line);
          return true;
        }
        return false;
      case "set_state":
      case "reset_state":
      case "dismiss":
        return true;
    }
  };

  return (
    <GenUiCard
      code={props.code}
      isFinal={props.isFinal}
      title={props.title}
      canOperateHost={props.canOperateHost}
      copy={copy}
      onIntent={handleIntent}
      fallback={props.fallback}
    />
  );
}
