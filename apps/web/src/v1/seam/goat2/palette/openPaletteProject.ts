import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import type { PaletteHostPort } from "./palettePort.ts";

/** open_project_folder (create_project when the folder is missing and the person chose Create & Add). With `machine`,
 * on that machine (lane RP): its host opens or creates the folder and the project there. */
export async function openPaletteProject(client: Pick<HostClient, "command">, workspaceRoot: string, options?: { readonly createIfMissing: boolean; readonly title: string }, machine?: MachineRef): ReturnType<PaletteHostPort["openProjectFolder"]> {
  const on = machine ? { machine } : {};
  const r = await client.command({ type: "open_project_folder", workspaceRoot, ...on });
  const opened = r.ok ? r.value?.projectOpened : undefined;
  if (opened) return opened;
  if (options?.createIfMissing && r.error?.code === "not_found" && r.error.reason === "workspace_root_not_found") {
    const created = await client.command({ type: "create_project", title: options.title, workspaceRoot, createWorkspaceRootIfMissing: true, ...on });
    if (created.ok && created.value?.projectCreated) return { project: created.value.projectCreated, created: true };
    return { error: created.error?.message ?? "The host did not take this." };
  }
  return { error: r.error?.message ?? "The host did not take this." };
}
