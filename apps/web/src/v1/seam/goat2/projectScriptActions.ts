import { localizeHostError } from "../../../i18n/hostErrors";
import { webT } from "../../../i18n/index";
// v1 projectScripts.ts builds scripts and releases the roles claimed by a new action.
// GOAT 2 saves the resulting project script array through update_project.
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import type { Project } from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client.ts";
import type { NewProjectScriptInput, ProjectScriptActionResult } from "../../components/projectScriptEditor";
import { toastManager } from "../../components/ui/toast";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { buildProjectScript, nextProjectScriptId, releaseClaimedRoles } from "../../projectScripts";

export function projectScriptActions(client: HostClient | null, project: Project | undefined, projects: readonly Project[], unavailable: string | null) {
  const fail = (message: string): ProjectScriptActionResult => AsyncResult.failure(Cause.fail(new Error(message)));
  async function save(scripts: Project["scripts"]): Promise<ProjectScriptActionResult> {
    if (!client || !project) return fail(unavailable ?? webT("rightPanel.actionsUnavailable"));
    try {
      const result = await client.command({ type: "update_project", projectId: project.id, scripts });
      return result.ok ? AsyncResult.success(undefined) : fail((result.error?.message ? localizeHostError(result.error.message) : null) ?? webT("rightPanel.actionSaveFailed"));
    } catch (error) {
      return fail(error instanceof Error ? localizeHostError(error.message) : webT("rightPanel.actionSaveFailed"));
    }
  }
  function changed(id: string | null, input: NewProjectScriptInput) {
    if (input.keybinding) return Promise.resolve(fail(webT("rightPanel.shortcutsUnavailable")));
    if (!project) return save([]);
    if (id !== null && !project.scripts.some((script) => script.id === id)) return Promise.resolve(fail(webT("rightPanel.actionMissing")));
    const scriptId = id ?? nextProjectScriptId(input.name, projects.flatMap((p) => p.scripts.map((s) => s.id)));
    const built = buildProjectScript(scriptId, input);
    const script = {
      id: built.id, name: built.name, command: built.command, icon: built.icon, runOnWorktreeCreate: built.runOnWorktreeCreate,
      ...(built.async !== undefined ? { async: built.async } : {}),
      ...(built.runOnSettle !== undefined ? { runOnSettle: built.runOnSettle } : {}),
      ...(built.stopOnSettle !== undefined ? { stopOnSettle: built.stopOnSettle } : {}),
      ...(built.runAsCheck !== undefined ? { runAsCheck: built.runAsCheck } : {}),
      ...(built.checkInSharedCheckout !== undefined ? { checkInSharedCheckout: built.checkInSharedCheckout } : {}),
      ...(built.previewUrl !== undefined ? { previewUrl: built.previewUrl } : {}),
      ...(built.autoOpenPreview !== undefined ? { autoOpenPreview: built.autoOpenPreview } : {}),
    };
    const others = project.scripts.filter((s) => s.id !== id).map((s) => {
      const released = releaseClaimedRoles(s as Parameters<typeof releaseClaimedRoles>[0], input);
      return { ...s, runOnWorktreeCreate: released.runOnWorktreeCreate,
        ...(released.runOnSettle !== undefined ? { runOnSettle: released.runOnSettle } : {}),
        ...(released.runAsCheck !== undefined ? { runAsCheck: released.runAsCheck } : {}),
        ...(released.checkInSharedCheckout !== undefined ? { checkInSharedCheckout: released.checkInSharedCheckout } : {}) };
    });
    const index = id === null ? others.length : project.scripts.findIndex((s) => s.id === id);
    others.splice(index, 0, script);
    return save(others);
  }
  return {
    add: (input: NewProjectScriptInput) => changed(null, input),
    update: (id: string, input: NewProjectScriptInput) => changed(id, input),
    delete: async (id: string) => {
      const result = await save((project?.scripts ?? []).filter((s) => s.id !== id));
      if (result._tag === "Failure") {
        const error = squashAtomCommandFailure(result);
        toastManager.add({ type: "error", title: webT("rightPanel.actionDeleteFailed"), description: error instanceof Error ? localizeHostError(error.message) : String(error) });
      }
      return result;
    },
  };
}

/** A project on another machine: update_project carries no machine, so its scripts are changed on that machine
 * itself. Each save answers why (the editor shows it) and nothing is sent. */
export function remoteProjectScriptActions(machine: { readonly nodeId: string; readonly name: string }) {
  const refuse = (): Promise<ProjectScriptActionResult> => Promise.resolve(AsyncResult.failure(Cause.fail(new Error(
    webT("rightPanel.remoteActionsReadOnly", { machine: machine.name.trim() || machine.nodeId })))));
  return {
    add: (_input: NewProjectScriptInput) => refuse(),
    update: (_id: string, _input: NewProjectScriptInput) => refuse(),
    delete: async (_id: string) => {
      const result = await refuse();
      toastManager.add({ type: "error", title: webT("rightPanel.actionDeleteFailed"),
        description: webT("rightPanel.remoteActionsReadOnly", { machine: machine.name.trim() || machine.nodeId }) });
      return result;
    },
  };
}
