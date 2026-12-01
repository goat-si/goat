import type { HostClient } from "../../../../host/client.ts";
import type { PaletteHostPort } from "./palettePort.ts";

export async function openPaletteProject(client: Pick<HostClient, "command">, workspaceRoot: string, options?: { readonly createIfMissing: boolean; readonly title: string }): ReturnType<PaletteHostPort["openProjectFolder"]> {
  const r = await client.command({ type: "open_project_folder", workspaceRoot });
  const opened = r.ok ? r.value?.projectOpened : undefined;
  if (opened) return opened;
  if (options?.createIfMissing && r.error?.code === "not_found" && r.error.reason === "workspace_root_not_found") {
    const created = await client.command({ type: "create_project", title: options.title, workspaceRoot, createWorkspaceRootIfMissing: true });
    if (created.ok && created.value?.projectCreated) return { project: created.value.projectCreated, created: true };
    return { error: created.error?.message ?? "The host did not take this." };
  }
  return { error: r.error?.message ?? "The host did not take this." };
}
