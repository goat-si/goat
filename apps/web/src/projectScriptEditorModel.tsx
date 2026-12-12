// The project script editor's model and the action icon (P14-5, devlog 2026-12-13-p14-5-web-entry-bundle-diet), split
// from components/projectScriptEditor.tsx, whose dialog is its own chunk (deferredProjectScriptEditorDialog.ts): the
// project scripts control a thread's details card draws no longer loads the editor form with its first frame.
import type { ProjectScript, ProjectScriptIcon, ResolvedKeybindingsConfig } from "@goat2/contracts";
import type { AtomCommandResult } from "~/runtime-overrides/client-runtime/state/runtime.ts";
import { BugIcon, FlaskConicalIcon, HammerIcon, ListChecksIcon, PlayIcon, WrenchIcon } from "~/components/solar";
import { keybindingValueForCommand } from "~/lib/projectScriptKeybindings";
import { commandForProjectScript } from "~/projectScripts";

export function ScriptIcon({
  icon,
  className = "size-3.5",
}: {
  icon: ProjectScriptIcon;
  className?: string;
}) {
  if (icon === "test") return <FlaskConicalIcon className={className} />;
  if (icon === "lint") return <ListChecksIcon className={className} />;
  if (icon === "configure") return <WrenchIcon className={className} />;
  if (icon === "build") return <HammerIcon className={className} />;
  if (icon === "debug") return <BugIcon className={className} />;
  return <PlayIcon className={className} />;
}

export interface NewProjectScriptInput {
  name: string;
  command: string;
  icon: ProjectScriptIcon;
  runOnWorktreeCreate: boolean;
  waitForSetup: boolean;
  runOnSettle: boolean;
  stopOnSettle?: boolean;
  runAsCheck?: boolean;
  checkInSharedCheckout?: boolean;
  /** Omit to preserve the current shortcut when the form did not edit it. */
  keybinding?: string | null;
  previewUrl: string | null;
  autoOpenPreview: boolean;
}

export type ProjectScriptActionResult = AtomCommandResult<void, unknown>;

export const EMPTY_PROJECT_SCRIPT_INPUT: NewProjectScriptInput = {
  name: "",
  command: "",
  icon: "play",
  runOnWorktreeCreate: false,
  waitForSetup: false,
  runOnSettle: false,
  stopOnSettle: false,
  keybinding: null,
  previewUrl: null,
  autoOpenPreview: false,
};

export interface ProjectScriptEditorRequest {
  scriptId: string | null;
  initial: NewProjectScriptInput;
  error?: string;
}

export function editorRequestForScript(
  script: ProjectScript,
  keybindings: ResolvedKeybindingsConfig,
): ProjectScriptEditorRequest {
  return {
    scriptId: script.id,
    initial: {
      name: script.name,
      command: script.command,
      icon: script.icon,
      runOnWorktreeCreate: script.runOnWorktreeCreate,
      waitForSetup: script.runOnWorktreeCreate && script.async === false,
      runOnSettle: script.runOnSettle ?? false,
      stopOnSettle: script.stopOnSettle ?? false,
      runAsCheck: script.runAsCheck ?? false,
      checkInSharedCheckout: script.runAsCheck === true && script.checkInSharedCheckout === true,
      keybinding: keybindingValueForCommand(keybindings, commandForProjectScript(script.id)),
      previewUrl: script.previewUrl ?? null,
      autoOpenPreview: script.autoOpenPreview ?? false,
    },
  };
}
