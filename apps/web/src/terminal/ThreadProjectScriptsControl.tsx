// P3-T project scripts, the control (split out of projectScripts.tsx by P14-4b): v1's ProjectScriptsControl with its
// script editor for the thread's project. projectScripts.tsx keeps the hooks every thread view runs (the terminal
// folder, the script shortcuts), so the control and its editor load with the screens that draw them (the details card).
import type { EnvironmentId } from "@goat2/contracts";
import ProjectScriptsControl from "../components/ProjectScriptsControl";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { effectiveWritableThreadCwd } from "../host/threadCwd.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import { useHostProjects } from "../host/useHostProjects.ts";
import { localizeHostError } from "../i18n/hostErrors";
import { useWebT } from "../i18n/index.ts";
import { projectScriptActions, remoteProjectScriptActions } from "../projectScriptActions";
import { useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { V1Boundary } from "../V1Boundary";
import { useProjectScriptRunner, useThreadProjectScripts } from "./projectScripts";

/**
 * v1's ProjectScriptsControl for the thread's project (ThreadDetailsPanel.tsx:203-214 passes it the project's scripts,
 * the last run script and the run / add / update / delete actions). Nothing for a thread outside a project, or one whose
 * project the host does not list (v1 passes no scripts without an active project). While the host refuses the projects
 * feed the control shows v1's no-scripts state ("Add project script") and a save shows the host's reason.
 * A thread on another machine shows that machine's scripts and runs them there; changing them is refused here
 * (update_project names no machine). While the connected host or that machine is too old to read its projects, or the
 * read failed, one status line says why and nothing runs; nothing shows until the first answer.
 * displayMode "panel" is v1's ≡ details row; "toolbar" is v1's header actions.
 */
export function ThreadProjectScriptsControl({ threadId, cwd, displayMode = "panel" }: {
  readonly threadId: string | null;
  readonly cwd: string | null;
  readonly displayMode?: "toolbar" | "panel";
}) {
  const machine = useRemoteThreadMachine(threadId);
  const writeDisabledReason = useHostSelector((snapshot) =>
    threadId === null ? null : effectiveWritableThreadCwd(findThreadCard(snapshot.state.cards, threadId)).disabledReason);
  const { project, inProject, scripts, unavailable, remote } = useThreadProjectScripts(threadId, cwd);
  const client = useClient();
  const feed = useHostProjects();
  const t = useWebT();
  const actions = machine
    ? remoteProjectScriptActions(machine)
    : projectScriptActions(client, feed.projects.find((p) => p.id === project?.id), feed.projects, unavailable);
  const { run, lastInvokedScriptByProjectId } = useProjectScriptRunner(threadId, cwd);
  if (machine && remote && remote.state !== "live") {
    if (remote.state === "pending") return null;
    const reason = remote.state === "host_outdated"
      ? t("rightPanel.remoteScriptsHostOutdated", { machine: machine.name.trim() || machine.nodeId })
      : localizeHostError(remote.unavailable ?? "") ?? remote.unavailable;
    return <div className="mx-2 my-1 text-xs text-muted-foreground" role="status" data-remote-project-scripts={remote.state}>{reason}</div>;
  }
  if (!inProject || (project === null && (machine !== null || unavailable === null))) return null;
  if (writeDisabledReason !== null) {
    return <div className="mx-2 my-1 text-xs text-muted-foreground" role="status">{writeDisabledReason}</div>;
  }
  return (
    <ProjectScriptsControl
      environmentId={GOAT2_ENVIRONMENT_ID as EnvironmentId}
      displayMode={displayMode}
      scripts={scripts}
      preferredScriptId={project ? (lastInvokedScriptByProjectId[project.id] ?? null) : null}
      onRunScript={run && project ? (script) => run(script, project) : undefined}
      onAddScript={actions.add}
      onUpdateScript={actions.update}
      onDeleteScript={actions.delete}
    />
  );
}

/** v1's ProjectScriptsControl for the thread's project (P3-T), in its own boundary and atom registry. */
export function V1ThreadProjectScripts({ threadId, cwd, displayMode = "toolbar" }: {
  threadId: string | null;
  cwd: string | null;
  displayMode?: "toolbar" | "panel";
}) {
  return (
    <V1Boundary data-project-scripts="" style={{ display: "contents" }}>
      <AppAtomRegistryProvider>
        <ThreadProjectScriptsControl threadId={threadId} cwd={cwd} displayMode={displayMode} />
      </AppAtomRegistryProvider>
    </V1Boundary>
  );
}
