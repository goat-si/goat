import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { PaletteHostPort } from "./palettePort.ts";
import { webT } from "../i18n/index.ts";

/** Request keys of opens and creates whose outcome is unknown (the link dropped after sending), by machine, command and
 * folder: adding the same folder again sends the same key, so the host replays what it did instead of doing it twice
 * (lane RP review P2). Any answer with a known outcome forgets the key. */
const uncertainKeys = new Map<string, string>();
const isUnknownOutcome = (error: { readonly code?: string; readonly reason?: string } | undefined) =>
  error?.reason === "unknown_outcome" || error?.code === "unknown_outcome";
/** Refused here before anything was sent (no host connection): the earlier outcome is still unknown. */
const notSent = (error: { readonly reason?: string } | undefined) => error?.reason === "not_connected";
const slotOf = (machine: MachineRef | undefined, type: string, workspaceRoot: string) =>
  [machine?.nodeId ?? "", type, workspaceRoot].join("\u0000");

async function keyedCommand(
  client: Pick<HostClient, "command">,
  frame: Parameters<HostClient["command"]>[0] & { readonly type: "open_project_folder" | "create_project"; readonly workspaceRoot?: string },
  machine: MachineRef | undefined,
) {
  const slot = slotOf(machine, frame.type, frame.workspaceRoot ?? "");
  const key = uncertainKeys.get(slot) ?? crypto.randomUUID();
  const result = await client.command(frame, key);
  if (!result.ok && (isUnknownOutcome(result.error) || (uncertainKeys.has(slot) && notSent(result.error)))) uncertainKeys.set(slot, key);
  else uncertainKeys.delete(slot);
  return result;
}

/** open_project_folder (create_project when the folder is missing and the person chose Create & Add). With `machine`,
 * on that machine (lane RP): its host opens or creates the folder and the project there. */
export async function openPaletteProject(client: Pick<HostClient, "command">, workspaceRoot: string, options?: { readonly createIfMissing: boolean; readonly title: string }, machine?: MachineRef): ReturnType<PaletteHostPort["openProjectFolder"]> {
  const on = machine ? { machine } : {};
  const create = async (title: string) => {
    const created = await keyedCommand(client, { type: "create_project", title, workspaceRoot, createWorkspaceRootIfMissing: true, ...on }, machine);
    if (created.ok && created.value?.projectCreated) return { project: created.value.projectCreated, created: true };
    return { error: created.error?.message ?? webT("app.hostRefused") };
  };
  // A Create & Add whose outcome is unknown is sent again first, under its key, so the host answers what it did
  // (an open in between could find the new folder and leave that create unresolved).
  if (options?.createIfMissing && uncertainKeys.has(slotOf(machine, "create_project", workspaceRoot))) return create(options.title);
  const r = await keyedCommand(client, { type: "open_project_folder", workspaceRoot, ...on }, machine);
  const opened = r.ok ? r.value?.projectOpened : undefined;
  if (opened) return opened;
  if (options?.createIfMissing && r.error?.code === "not_found" && r.error.reason === "workspace_root_not_found") return create(options.title);
  return { error: r.error?.message ?? webT("app.hostRefused") };
}

export function __resetPaletteProjectKeysForTests(): void {
  uncertainKeys.clear();
}
