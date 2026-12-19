import type { ReactNode } from "react";
import { validateGenUiRelativePath, type GenUiResolvedIntent } from "@goat2/client/genui";

import { useSafeGT } from "../../i18n/safeGT";
import { copyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { GenUiCardSurface } from "./GenUiCardSurface";

export interface GenUiCardHostProps {
  readonly code: string;
  readonly isFinal: boolean;
  readonly title?: string | undefined;
  readonly canOperateHost?: boolean | undefined;
  readonly onFollowUp?: ((prompt: string) => void) | undefined;
  readonly onComposerPrefill?: ((command: string) => void) | undefined;
  readonly onOpenFile?: ((relativePath: string, line?: number) => void) | undefined;
  readonly fallback?: ReactNode;
}

/** The card's workspace-relative path, or null when it is absolute, escapes the workspace or names a scheme. */
function workspaceRelativePathOrNull(path: string): string | null {
  try {
    return validateGenUiRelativePath(path);
  } catch {
    return null;
  }
}

export function GenUiCardHost(props: GenUiCardHostProps) {
  const gt = useSafeGT();
  const handleIntent = (intent: GenUiResolvedIntent): boolean => {
    switch (intent.kind) {
      case "send_prompt":
        if (props.canOperateHost !== false && props.onFollowUp && intent.text.trim()) {
          props.onFollowUp(intent.text);
          return true;
        }
        return false;
      case "submit_form":
        if (props.canOperateHost !== false && props.onFollowUp && intent.summaryText.trim()) {
          props.onFollowUp(intent.summaryText);
          return true;
        }
        return false;
      case "run_command_proposal":
        if (props.canOperateHost !== false && props.onComposerPrefill && intent.command.trim()) {
          props.onComposerPrefill(intent.command);
          return true;
        }
        return false;
      case "copy_text":
        copyTextWithHaptic(intent.text, { target: "GenUI card", feedback: "selection" });
        return true;
      case "open_file": {
        const relativePath = workspaceRelativePathOrNull(intent.relativePath);
        if (relativePath !== null && props.canOperateHost !== false && props.onOpenFile) {
          props.onOpenFile(relativePath, intent.line);
          return true;
        }
        return false;
      }
      case "set_state":
      case "reset_state":
      case "dismiss":
        return true;
    }
  };
  return (
    <GenUiCardSurface
      code={props.code}
      isFinal={props.isFinal}
      title={props.title}
      fallback={props.fallback}
      onIntent={handleIntent}
      canHandleIntentKind={(kind) => {
        switch (kind) {
          case "send_prompt":
          case "submit_form":
            return props.canOperateHost !== false && props.onFollowUp !== undefined;
          case "run_command_proposal":
            return props.canOperateHost !== false && props.onComposerPrefill !== undefined;
          case "open_file":
            return props.canOperateHost !== false && props.onOpenFile !== undefined;
          default:
            return true;
        }
      }}
      copy={{
        streamingLabel: gt("Preparing"),
        dismissedLabel: gt("Dismissed"),
        restoreLabel: gt("Restore"),
        dismissLabel: gt("Dismiss"),
        copiedLabel: gt("Copied"),
        copyLabel: gt("Copy"),
        resetLabel: gt("Reset"),
        expandLabel: gt("Show"),
        collapseLabel: gt("Hide"),
      }}
    />
  );
}
