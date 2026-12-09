// Lightweight external store for the Help & Capabilities and Report a Problem dialogs.
// Uses useSyncExternalStore with zero React effect hooks.
import { useSyncExternalStore } from "react";

export type HelpTopicId =
  | "capabilities"
  | "connecting-computers"
  | "bots-and-threads"
  | "global-instructions"
  | "reporting-problems";

export interface HelpDialogsState {
  readonly helpOpen: boolean;
  readonly helpTopic: HelpTopicId;
  readonly reportOpen: boolean;
}

let state: HelpDialogsState = {
  helpOpen: false,
  helpTopic: "capabilities",
  reportOpen: false,
};

const listeners = new Set<() => void>();

function emit(): void {
  for (const listener of [...listeners]) {
    listener();
  }
}

export function openHelpDocs(topic: HelpTopicId = "capabilities"): void {
  state = { helpOpen: true, helpTopic: topic, reportOpen: false };
  emit();
}

export function selectHelpTopic(topic: HelpTopicId): void {
  if (state.helpTopic === topic) return;
  state = { ...state, helpTopic: topic };
  emit();
}

export function openReportProblem(): void {
  state = { ...state, helpOpen: false, reportOpen: true };
  emit();
}

export function closeHelpDialogs(): void {
  if (!state.helpOpen && !state.reportOpen) return;
  state = { ...state, helpOpen: false, reportOpen: false };
  emit();
}

export function subscribeHelpDialogs(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function readHelpDialogsState(): HelpDialogsState {
  return state;
}

export function useHelpDialogsState(): HelpDialogsState {
  return useSyncExternalStore(
    subscribeHelpDialogs,
    readHelpDialogsState,
    readHelpDialogsState,
  );
}
