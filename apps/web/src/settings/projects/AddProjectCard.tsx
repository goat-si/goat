import { HostErrorText } from "../../i18n/HostErrorText";
import { useEffect, useRef, useState } from "react";
import type { DirectoryBrowseEntry, MachineNewThreadOptions, MachineRef, Project, ProjectCloneSnapshot } from "@goat2/contracts-rs";
import { useClient } from "../../host/HostProvider.tsx";
import { useHostProjectClones } from "../../host/useHostProjectClones.ts";
import { useFleetFeed } from "../../fleet/useFleetFeed.ts";
import { findLocalFleetMachine } from "../../fleet/localMachine.ts";
import type { ProjectClonesFeed } from "../../host/client.ts";
import { formatCloneFailureMessage } from "../../v1/seam/goat2/projectCloneFormatting.ts";
import { useWebT } from "../../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { projectSettingsToast, projectCloneProgressSummary } from "@v1/surfaces";
import {
  buildCreateProjectCommand,
  inferProjectTitleFromPath,
  parseCloneRepositoryInput,
  type CloneProtocol,
  type CloneRepositoryDraft,
} from "./projectHelpers.ts";
import {
  CARD_STYLE,
  CardHeader,
  disabledStyle,
  INPUT_STYLE,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SEGMENT_TRACK,
  segmentButtonStyle,
  SUBTLE_BOX_STYLE,
} from "./styles.tsx";

export type CloneRepositoryHandler = (
  input: CloneRepositoryDraft & { readonly cloneUrl: string },
) => Promise<{ readonly ok: true; readonly cwd: string } | { readonly ok: false; readonly error: string }>;

export function AddProjectCard({
  onCreated,
  onCancel,
  onCloneRepository,
}: {
  readonly onCreated: (projectId: string, machine?: MachineRef, project?: Project, options?: MachineNewThreadOptions) => void;
  readonly onCancel: () => void;
  readonly onCloneRepository?: CloneRepositoryHandler | undefined;
}) {
  const client = useClient();
  const webT = useWebT();
  const { snapshot: fleet, live } = useFleetFeed();
  const localId = findLocalFleetMachine(fleet)?.status.machine.nodeId;
  const machines = (fleet?.machines ?? []).filter((item) => item.status.machine.nodeId !== localId);
  const [machine, setMachine] = useState<MachineRef | undefined>();
  const machineId = machine?.nodeId ?? "";
  const selectedMachine = machines.find((item) => item.status.machine.nodeId === machineId);
  const [localRemoteAdd, setLocalRemoteAdd] = useState<boolean | null>(null);
  const [remoteFeed, setRemoteFeed] = useState<ProjectClonesFeed>({ clones: [], unavailable: null });
  const [cloneWatchGeneration, setCloneWatchGeneration] = useState(0);
  const [pendingRemoteProject, setPendingRemoteProject] = useState<{ machine: MachineRef; id: string } | null>(null);
  const targetError = !machineId ? null
    : !selectedMachine || !live || selectedMachine.cached ? webT("settings.projects.add.machineStatusUnavailable")
    : selectedMachine.status.state === "offline" || selectedMachine.status.state === "goat_off" ? webT("settings.projects.add.machineOffline", { machine: machine?.name ?? machineId })
    : selectedMachine.status.state !== "online" ? webT("settings.projects.add.machineStatusChecking")
    : localRemoteAdd === false || selectedMachine.status.remoteProjectAdd === false
      ? webT("settings.projects.add.machineUpdate", { machine: localRemoteAdd === false ? webT("settings.machines.thisMac") : machine?.name ?? machineId })
      : localRemoteAdd === null || selectedMachine.status.remoteProjectAdd == null ? webT("settings.projects.add.machineSupportChecking") : null;
  // ratchet-allow react-effect-hooks -- watch the local host capability while the picker is mounted
  useEffect(() => client.watchHostStatus((status) => setLocalRemoteAdd(status ? status.remoteProjectAdd === true : null)), [client]);
  // ratchet-allow react-effect-hooks -- a selected peer needs a live connection to advertise capabilities
  useEffect(() => machine ? client.holdMachineInterest(machine, "visible", { open: true }) : undefined, [client, machine?.nodeId]);
  const [mode, setMode] = useState<"folder" | "clone" | "title">("folder");
  const [workspaceRoot, setWorkspaceRoot] = useState("");
  const [cloneRepo, setCloneRepo] = useState("");
  const [cloneProtocol, setCloneProtocol] = useState<CloneProtocol>("https");
  const [cloneDestination, setCloneDestination] = useState("");
  const [copiedCloneCmd, setCopiedCloneCmd] = useState(false);
  const [title, setTitle] = useState("");
  const [createIfMissing, setCreateIfMissing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [cloneUnavailable, setCloneUnavailable] = useState(false);
  const [initialClone, setInitialClone] = useState<ProjectCloneSnapshot | null>(null);
  const [activeCloneId, setActiveCloneId] = useState<string | null>(null);
  const [activeCloneOwner, setActiveCloneOwner] = useState<MachineRef | undefined>();
  const cloneFeed = useHostProjectClones();
  // ratchet-allow react-effect-hooks -- remote subscriptions are scoped by owner and clone id, including after reconnect
  useEffect(() => {
    setRemoteFeed({ clones: [], unavailable: null });
    if (!activeCloneOwner || !activeCloneId) return;
    return client.watchScopedProjectClone(activeCloneOwner, activeCloneId, setRemoteFeed);
  }, [client, activeCloneOwner?.nodeId, activeCloneId, cloneWatchGeneration]);
  const feedClone = (activeCloneOwner ? remoteFeed : cloneFeed).clones.find((clone) => clone.cloneId === activeCloneId);
  const activeClone = feedClone && (!initialClone || feedClone.sequence >= initialClone.sequence)
    ? feedClone : initialClone;
  const [error, setError] = useState<string | null>(null);
  const [suggestions, setSuggestions] = useState<ReadonlyArray<DirectoryBrowseEntry>>([]);
  const browseSeq = useRef(0);
  const lastPickedPath = useRef<string | null>(null);

  const resolveRemoteProject = async (target: { machine: MachineRef; id: string }) => {
    setBusy(true);
    try {
      const result = await client.command({ type: "get_machine_new_thread_options", machine: target.machine });
      const options = result.ok ? result.value?.machineNewThreadOptions : undefined;
      const project = options?.projects.find((item) => item.id === target.id && !item.archivedAt && !item.deletedAt);
      if (!project || !options) throw new Error(result.error?.message ?? webT("settings.projects.add.remoteProjectUnavailable"));
      setPendingRemoteProject(null);
      onCreated(project.id, target.machine, project, options);
    } catch (reason: unknown) {
      setPendingRemoteProject(target);
      setError(reason instanceof Error ? reason.message : webT("settings.projects.add.remoteProjectLoadError"));
    } finally {
      setBusy(false);
    }
  };

  // oxlint-disable-next-line goat/react-effect-budget -- settles the active host clone when its subscription reaches a terminal state
  useEffect(() => {
    if (!activeCloneId || !activeClone || activeClone.cloneId !== activeCloneId || activeClone.phase === "running") return;
    setActiveCloneId(null);
    setInitialClone(null);
    setBusy(false);
    if (activeClone.phase === "done" && activeClone.projectId) {
      if (activeCloneOwner) void resolveRemoteProject({ machine: activeCloneOwner, id: activeClone.projectId });
      else onCreated(activeClone.projectId);
    } else if (activeClone.phase === "failed") {
      const message = formatCloneFailureMessage(activeClone.errorReason, activeClone.error);
      setError(message);
      projectSettingsToast("error", webT("settings.projects.add.errCloneToastTitle"), message);
    } else if (activeClone.phase === "cancelled") {
      setError(webT("settings.projects.add.cloneCancelled"));
    } else {
      setError(webT("settings.projects.add.cloneNoProjectId"));
    }
  }, [activeClone, activeCloneId, onCreated, webT]);

  const activeFolderPath = mode === "clone" ? cloneDestination : workspaceRoot;

  // oxlint-disable-next-line goat/react-effect-budget -- queries host browse_directory suggestions as the user types a folder path
  useEffect(() => {
    if ((mode !== "folder" && mode !== "clone") || targetError) {
      setSuggestions([]);
      return;
    }
    const partialPath = activeFolderPath.trim();
    if (
      !partialPath ||
      partialPath === lastPickedPath.current ||
      (!partialPath.startsWith("/") && !partialPath.startsWith("~") && !/^[a-zA-Z]:[\\/]/.test(partialPath))
    ) {
      setSuggestions([]);
      return;
    }
    let active = true;
    const seq = ++browseSeq.current;
    const timer = window.setTimeout(() => {
      void client
        .command({ type: "browse_directory", partialPath, ...(machine ? { machine } : {}) })
        .then((res) => {
          if (!active || browseSeq.current !== seq) return;
          if (res.ok && res.value?.directoryBrowse) {
            setSuggestions(res.value.directoryBrowse.entries.slice(0, 6));
          } else {
            setSuggestions([]);
            if (machine && !res.ok) setError(res.error?.message ?? webT("settings.projects.add.remoteBrowseError"));
          }
        })
        .catch(() => {
          if (active && browseSeq.current === seq) {
            setSuggestions([]);
            if (machine) setError(webT("settings.projects.add.remoteBrowseError"));
          }
        });
    }, 120);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [activeFolderPath, client, mode, machine?.nodeId, targetError]);

  const pickFolder = async () => {
    const picker = window.goat2Desktop?.pickFolder;
    if (!picker) return;
    setError(null);
    try {
      const initial = activeFolderPath.trim();
      const picked = await picker(initial ? { initialPath: initial } : undefined);
      if (picked) {
        lastPickedPath.current = picked.trim();
        if (mode === "clone") setCloneDestination(picked);
        else setWorkspaceRoot(picked);
        setSuggestions([]);
      }
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : webT("settings.projects.add.errPickFolder");
      setError(msg);
      projectSettingsToast("error", webT("settings.projects.add.errPickToastTitle"), msg);
    }
  };

  const desktopClone = window.goat2Desktop?.cloneRepository;
  const directCloneHandler: CloneRepositoryHandler | null = machine ? null : onCloneRepository
    ? onCloneRepository
    : desktopClone
      ? (input) =>
          desktopClone({
            url: input.cloneUrl,
            destination: input.destination,
            protocol: input.protocol,
          })
      : null;

  const cloneDraft: CloneRepositoryDraft = {
    repository: cloneRepo,
    protocol: cloneProtocol,
    destination: cloneDestination,
    title,
  };
  const parsedClone = parseCloneRepositoryInput(cloneDraft);

  const registerFolderProject = async (targetWorkspaceRoot: string, createMissing: boolean) => {
    const built = buildCreateProjectCommand({
      mode: "folder",
      workspaceRoot: targetWorkspaceRoot,
      title,
      createWorkspaceRootIfMissing: createMissing,
    });
    if (!built.ok) {
      setError(built.error);
      return;
    }
    const result = await client.command(built.command);
    if (!result.ok) {
      const message = result.error?.message ?? webT("settings.projects.add.errAddFailed");
      setError(message);
      projectSettingsToast("error", webT("settings.projects.add.errAddToastTitle"), message);
      return;
    }
    const created = result.value?.projectCreated ?? result.value?.projectOpened?.project;
    const commitError = result.value?.projectCreated?.commitError;
    if (commitError) {
      projectSettingsToast("warning", webT("settings.projects.add.warnNoCommitTitle"), commitError);
    }
    if (created) {
      onCreated(created.id);
    } else {
      onCancel();
    }
  };

  const submit = async () => {
    if (busy || pendingRemoteProject || targetError || (machineId && !machine)) return;
    if (mode === "clone") {
      if (!parsedClone.ok) {
        setError(
          parsedClone.reason === "invalid_repo"
            ? webT("settings.projects.add.errInvalidRepo")
            : webT("settings.projects.add.errMissingDest"),
        );
        return;
      }
      setError(null);
      setBusy(true);
      if (!directCloneHandler) {
        try {
          const result = await client.cloneProject({
            remoteUrl: parsedClone.target.cloneUrl,
            destinationPath: parsedClone.target.destinationPath,
            ...(title.trim() ? { title: title.trim() } : {}),
            protocol: cloneProtocol,
            ...(machine ? { machine } : {}),
          });
          if (!result.ok) {
            setCloneUnavailable(result.error?.reason === "not_available");
            const message = result.error?.reason === "not_available"
              ? webT("settings.projects.add.cloneUnavailableError")
              : formatCloneFailureMessage(result.error?.reason, result.error?.message);
            setError(message);
            projectSettingsToast("error", webT("settings.projects.add.errCloneToastTitle"), message);
            setBusy(false);
            return;
          }
          const started = result.value?.projectCloneStarted;
          if (!started) throw new Error(webT("settings.projects.add.cloneNoId"));
          setCloneUnavailable(false);
          setInitialClone(started.snapshot);
          setActiveCloneOwner(machine);
          setActiveCloneId(started.cloneId);
        } catch (err: unknown) {
          const message = err instanceof Error ? err.message : webT("settings.projects.add.errCloneFailed");
          setError(message);
          projectSettingsToast("error", webT("settings.projects.add.errCloneToastTitle"), message);
          setBusy(false);
        }
        return;
      }
      try {
        const cloned = await directCloneHandler({
          ...cloneDraft,
          destination: parsedClone.target.destinationPath,
          cloneUrl: parsedClone.target.cloneUrl,
        });
        if (!cloned.ok) {
          const message = cloned.error || webT("settings.projects.add.errCloneFailed");
          setError(message);
          projectSettingsToast("error", webT("settings.projects.add.errCloneToastTitle"), message);
          return;
        }
        await registerFolderProject(cloned.cwd, false);
      } catch (err: unknown) {
        const message = err instanceof Error ? err.message : webT("settings.projects.add.errCloneFailed");
        setError(message);
        projectSettingsToast("error", webT("settings.projects.add.errCloneToastTitle"), message);
      } finally {
        setBusy(false);
      }
      return;
    }

    const built = buildCreateProjectCommand({
      mode,
      workspaceRoot,
      title,
      createWorkspaceRootIfMissing: createIfMissing,
    });
    if (!built.ok) {
      setError(built.error);
      return;
    }
    setError(null);
    setBusy(true);
    try {
      const result = await client.command(machine ? { type: "open_project_folder", workspaceRoot: workspaceRoot.trim(), machine } : built.command);
      if (!result.ok) {
        const message = result.error?.message ?? webT("settings.projects.add.errAddFailed");
        setError(message);
        projectSettingsToast("error", webT("settings.projects.add.errAddToastTitle"), message);
        return;
      }
      const created = result.value?.projectCreated ?? result.value?.projectOpened?.project;
      const commitError = result.value?.projectCreated?.commitError;
      if (commitError) {
        projectSettingsToast("warning", webT("settings.projects.add.warnNoCommitTitle"), commitError);
      }
      if (created) {
        if (machine) {
          const owner = result.value?.projectOpened?.machine;
          if (!owner || owner.nodeId !== machine.nodeId) throw new Error(webT("settings.projects.add.remoteOwnerError"));
          await resolveRemoteProject({ machine: owner, id: created.id });
        } else onCreated(created.id);
      } else {
        onCancel();
      }
    } catch (err: unknown) {
      const message = err instanceof Error ? err.message : webT("settings.projects.add.errAddFailed");
      setError(message);
      projectSettingsToast("error", webT("settings.projects.add.errAddToastTitle"), message);
    } finally {
      setBusy(false);
    }
  };

  const cancelClone = async () => {
    if (!activeCloneId) return;
    try {
      const result = await client.cancelProjectClone(activeCloneId, undefined, activeCloneOwner);
      if (!result.ok || !result.value?.projectCloneAction?.applied) throw new Error(result.error?.message ?? webT("settings.projects.add.cancelCloneError"));
    } catch (err: unknown) {
      const message = err instanceof Error ? err.message : webT("settings.projects.add.cancelCloneError");
      setError(message);
      projectSettingsToast("error", webT("settings.projects.add.cancelCloneToastTitle"), message);
    }
  };

  const refreshClone = async () => {
    if (!activeCloneId || !activeCloneOwner) return;
    try {
      const result = await client.command({ type: "get_project_clone", cloneId: activeCloneId, machine: activeCloneOwner });
      if (!result.ok && result.error?.reason === "project_clone_not_found") {
        setActiveCloneId(null);
        setInitialClone(null);
        setBusy(false);
        setError(result.error.message);
        return;
      }
      if (!result.ok || !result.value?.projectCloneSnapshot) throw new Error(result.error?.message ?? webT("settings.projects.add.remoteCloneStatusError"));
      setInitialClone(result.value.projectCloneSnapshot);
      setRemoteFeed({ clones: [], unavailable: null });
      setCloneWatchGeneration((generation) => generation + 1);
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : webT("settings.projects.add.remoteCloneStatusError"));
    }
  };

  const copyCloneCommand = () => {
    if (!parsedClone.ok) return;
    const cmd = parsedClone.target.gitCloneCommand;
    if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
      setError(webT("settings.projects.add.cloneCopyFailed"));
      return;
    }
    void navigator.clipboard
      .writeText(cmd)
      .then(() => {
        setCopiedCloneCmd(true);
        setError(null);
      })
      .catch(() => {
        setCopiedCloneCmd(false);
        setError(webT("settings.projects.add.cloneCopyFailed"));
      });
  };

  const useClonedFolder = () => {
    if (!parsedClone.ok) return;
    lastPickedPath.current = parsedClone.target.destinationPath;
    setWorkspaceRoot(parsedClone.target.destinationPath);
    setSuggestions([]);
    setMode("folder");
    setError(null);
  };

  const inferredTitle = inferProjectTitleFromPath(mode === "clone" ? cloneDestination : workspaceRoot);
  const canPickFolder = !machineId && Boolean(window.goat2Desktop?.pickFolder);

  const suggestionList = suggestions.length > 0 ? (
    <div style={SUBTLE_BOX_STYLE} role="listbox" aria-label={webT("settings.projects.add.suggestionsAria")}>
      <span style={text(11, FAINT, 500)}>{webT("settings.projects.add.matchingFolders")}</span>
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        {suggestions.map((entry) => (
          <button
            key={entry.fullPath}
            type="button"
            role="option"
            aria-selected={false}
            disabled={busy}
            onClick={() => {
              lastPickedPath.current = entry.fullPath.trim();
              if (mode === "clone") setCloneDestination(entry.fullPath);
              else setWorkspaceRoot(entry.fullPath);
              setSuggestions([]);
            }}
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              padding: "5px 8px",
              borderRadius: 6,
              border: "1px solid var(--goat2-border, #ECECEC)",
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              cursor: "pointer",
              textAlign: "left",
            }}
          >
            <span style={text(12, INK, 500)}>{entry.name}</span>
            <span style={{ ...text(11, MUTED), ...MONO_TEXT }}>{entry.fullPath}</span>
          </button>
        ))}
      </div>
    </div>
  ) : null;

  return (
    <section aria-label={webT("settings.projects.add.ariaLabel")} data-add-project-card="" style={CARD_STYLE}>
      <CardHeader
        title={webT("settings.projects.add.title")}
        description={webT("settings.projects.add.description")}
      />

      {machines.length > 0 && <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <span style={text(12, INK, 500)}>{webT("settings.projects.add.machineLabel")}</span>
        <select aria-label={webT("settings.projects.add.machineAria")} value={machineId} disabled={busy || Boolean(activeCloneId) || Boolean(pendingRemoteProject)} style={INPUT_STYLE} onChange={(event) => {
          if (busy || activeCloneId || pendingRemoteProject) return;
          const id = event.target.value;
          setMachine(machines.find((item) => item.status.machine.nodeId === id)?.status.machine); setMode("folder"); setCreateIfMissing(false); setCloneUnavailable(false); setTitle(""); setWorkspaceRoot(""); setCloneDestination(""); setSuggestions([]); setError(null); lastPickedPath.current = null;
        }}>
          <option value="">{webT("settings.machines.thisMac")}</option>
          {machines.map((item) => <option key={item.status.machine.nodeId} value={item.status.machine.nodeId}>{item.status.machine.name}</option>)}
        </select>
      </label>}
      {targetError && <p role="status" style={text(12, MUTED)}>{targetError}</p>}

      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
        <div style={SEGMENT_TRACK} role="group" aria-label={webT("settings.projects.add.modeGroupAria")}>
          <button
            type="button"
            aria-pressed={mode === "folder"}
            disabled={busy}
            onClick={() => {
              setMode("folder");
              setError(null);
            }}
            style={segmentButtonStyle(mode === "folder")}
          >
            {webT("settings.projects.add.modeFolder")}
          </button>
          <button
            type="button"
            aria-pressed={mode === "clone"}
            disabled={busy}
            onClick={() => {
              setMode("clone");
              setCopiedCloneCmd(false);
              setError(null);
            }}
            style={segmentButtonStyle(mode === "clone")}
          >
            {webT("settings.projects.add.modeClone")}
          </button>
          <button
            type="button"
            aria-pressed={mode === "title"}
            disabled={busy || Boolean(machineId)}
            onClick={() => {
              setMode("title");
              setError(null);
            }}
            style={segmentButtonStyle(mode === "title")}
          >
            {webT("settings.projects.add.modeTitle")}
          </button>
        </div>
      </div>

      {mode === "folder" ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <label htmlFor="add-project-folder-input" style={text(12, INK, 500)}>
              {webT("settings.projects.add.folderLabel")}
            </label>
            <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
              <input
                id="add-project-folder-input"
                aria-label={webT("settings.projects.add.folderAria")}
                value={workspaceRoot}
                disabled={busy}
                placeholder={webT("settings.projects.add.folderPlaceholder")}
                onChange={(e) => {
                  lastPickedPath.current = null;
                  setWorkspaceRoot(e.target.value);
                  setError(null);
                }}
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                  if (e.key === "Enter") void submit();
                }}
                style={{ ...INPUT_STYLE, ...MONO_TEXT, flex: 1, minWidth: 0 }}
              />
              {canPickFolder && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void pickFolder()}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                >
                  {webT("settings.projects.add.browse")}
                </button>
              )}
            </div>
          </div>

          {suggestionList}

          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <label htmlFor="add-project-name-input" style={text(12, INK, 500)}>
              {webT("settings.projects.add.nameOptionalLabel")}
            </label>
            <input
              id="add-project-name-input"
              aria-label={webT("settings.projects.add.nameOptionalAria")}
              value={title}
              disabled={busy || Boolean(machineId)}
              placeholder={inferredTitle || webT("settings.projects.add.nameOptionalPlaceholder")}
              onChange={(e) => {
                setTitle(e.target.value);
                setError(null);
              }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter") void submit();
              }}
              style={{ ...INPUT_STYLE, maxWidth: 320 }}
            />
          </div>

          <label style={{ display: "inline-flex", alignItems: "center", gap: 8, cursor: busy ? "default" : "pointer" }}>
            <input
              type="checkbox"
              checked={createIfMissing}
              disabled={busy || Boolean(machineId)}
              onChange={(e) => setCreateIfMissing(e.target.checked)}
            />
            <span style={text(12, INK)}>{webT("settings.projects.add.createIfMissing")}</span>
          </label>
        </div>
      ) : mode === "clone" ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <label htmlFor="add-project-clone-repo-input" style={text(12, INK, 500)}>
              {webT("settings.projects.add.cloneRepoLabel")}
            </label>
            <input
              id="add-project-clone-repo-input"
              aria-label={webT("settings.projects.add.cloneRepoAria")}
              value={cloneRepo}
              disabled={busy}
              placeholder={webT("settings.projects.add.cloneRepoPlaceholder")}
              onChange={(e) => {
                setCloneRepo(e.target.value);
                setCopiedCloneCmd(false);
                setError(null);
              }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter") void submit();
              }}
              style={{ ...INPUT_STYLE, ...MONO_TEXT }}
            />
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <span style={text(12, INK, 500)}>{webT("settings.projects.add.cloneProtocolLabel")}</span>
            <div style={SEGMENT_TRACK} role="group" aria-label={webT("settings.projects.add.cloneProtocolAria")}>
              <button
                type="button"
                aria-pressed={cloneProtocol === "https"}
                disabled={busy}
                onClick={() => {
                  setCloneProtocol("https");
                  setCopiedCloneCmd(false);
                }}
                style={segmentButtonStyle(cloneProtocol === "https")}
              >
                HTTPS
              </button>
              <button
                type="button"
                aria-pressed={cloneProtocol === "ssh"}
                disabled={busy}
                onClick={() => {
                  setCloneProtocol("ssh");
                  setCopiedCloneCmd(false);
                }}
                style={segmentButtonStyle(cloneProtocol === "ssh")}
              >
                SSH
              </button>
            </div>
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <label htmlFor="add-project-clone-dest-input" style={text(12, INK, 500)}>
              {webT("settings.projects.add.cloneDestLabel")}
            </label>
            <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
              <input
                id="add-project-clone-dest-input"
                aria-label={webT("settings.projects.add.cloneDestAria")}
                value={cloneDestination}
                disabled={busy}
                placeholder={webT("settings.projects.add.cloneDestPlaceholder")}
                onChange={(e) => {
                  lastPickedPath.current = null;
                  setCloneDestination(e.target.value);
                  setCopiedCloneCmd(false);
                  setError(null);
                }}
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                  if (e.key === "Enter") void submit();
                }}
                style={{ ...INPUT_STYLE, ...MONO_TEXT, flex: 1, minWidth: 0 }}
              />
              {canPickFolder && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void pickFolder()}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                >
                  {webT("settings.projects.add.browse")}
                </button>
              )}
            </div>
          </div>

          {suggestionList}

          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <label htmlFor="add-project-clone-title-input" style={text(12, INK, 500)}>
              {webT("settings.projects.add.nameOptionalLabel")}
            </label>
            <input
              id="add-project-clone-title-input"
              aria-label={webT("settings.projects.add.nameOptionalAria")}
              value={title}
              disabled={busy}
              placeholder={inferredTitle || webT("settings.projects.add.nameOptionalPlaceholder")}
              onChange={(e) => {
                setTitle(e.target.value);
                setError(null);
              }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter") void submit();
              }}
              style={{ ...INPUT_STYLE, maxWidth: 320 }}
            />
          </div>

          {activeCloneId && activeClone?.phase === "running" && (
            <div data-clone-progress="" style={SUBTLE_BOX_STYLE}>
              <span>{projectCloneProgressSummary(activeClone)}</span>
              <progress max={100} {...(activeClone.percent === null ? {} : { value: activeClone.percent })} />
              <button type="button" data-clone-cancel="" onClick={() => void cancelClone()} style={SECONDARY_BUTTON}>
                {webT("settings.projects.add.cancel")}
              </button>
            </div>
          )}
          {activeCloneId && activeCloneOwner && remoteFeed.unavailable && <div role="alert">{remoteFeed.unavailable} <button type="button" onClick={() => void refreshClone()}>{webT("settings.projects.add.retryStatus")}</button></div>}

          {cloneUnavailable && !directCloneHandler && !machineId && (
            <div data-clone-fallback="" style={SUBTLE_BOX_STYLE}>
              <span style={text(12, INK, 600)}>{webT("settings.projects.add.cloneFallbackTitle")}</span>
              <p style={{ ...text(12, MUTED), margin: 0 }}>
                {webT("settings.projects.add.cloneFallbackDescription")}
              </p>
              {parsedClone.ok && (
                <>
                  <code
                    data-clone-command=""
                    style={{
                      ...MONO_TEXT,
                      ...text(11, INK),
                      padding: "6px 8px",
                      borderRadius: 6,
                      border: "1px solid var(--goat2-border, #ECECEC)",
                      backgroundColor: "var(--goat2-surface, #FFFFFF)",
                      overflowX: "auto",
                      whiteSpace: "pre-wrap",
                      wordBreak: "break-all",
                    }}
                  >
                    {parsedClone.target.gitCloneCommand}
                  </code>
                  <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                    <button
                      type="button"
                      data-clone-copy-command=""
                      onClick={copyCloneCommand}
                      style={SECONDARY_BUTTON}
                    >
                      {copiedCloneCmd
                        ? webT("settings.projects.add.cloneCopied")
                        : webT("settings.projects.add.cloneCopyCommand")}
                    </button>
                    <button
                      type="button"
                      data-use-cloned-folder=""
                      onClick={useClonedFolder}
                      style={PRIMARY_BUTTON}
                    >
                      {webT("settings.projects.add.cloneUseFolder")}
                    </button>
                  </div>
                </>
              )}
            </div>
          )}
        </div>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <label htmlFor="add-project-title-only-input" style={text(12, INK, 500)}>
              {webT("settings.projects.add.titleLabel")}
            </label>
            <input
              id="add-project-title-only-input"
              aria-label={webT("settings.projects.add.titleAria")}
              value={title}
              disabled={busy}
              placeholder={webT("settings.projects.add.titlePlaceholder")}
              onChange={(e) => {
                setTitle(e.target.value);
                setError(null);
              }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Enter") void submit();
              }}
              style={{ ...INPUT_STYLE, maxWidth: 320 }}
            />
          </div>
          <p style={{ ...text(12, MUTED), margin: 0 }}>
            {webT("settings.projects.add.titleHint")}
          </p>
        </div>
      )}

      {error && (
        <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
          <HostErrorText message={error} />
        </p>
      )}
      {pendingRemoteProject && <button type="button" onClick={() => void resolveRemoteProject(pendingRemoteProject)} style={SECONDARY_BUTTON}>{webT("status.action.retry")}</button>}

      <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
        <button
          type="button"
          disabled={busy}
          onClick={onCancel}
          style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
        >
          {webT("settings.projects.add.cancel")}
        </button>
          <button
            type="button"
            disabled={busy || Boolean(targetError) || Boolean(pendingRemoteProject)}
            onClick={() => void submit()}
            style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
          >
            {busy
              ? mode === "clone"
                ? webT("settings.projects.add.cloning")
                : webT("settings.projects.add.adding")
              : mode === "title"
                ? webT("settings.projects.add.createAction")
                : mode === "clone"
                  ? webT("settings.projects.add.cloneAction")
                  : webT("settings.projects.add.addAction")}
          </button>
      </div>
    </section>
  );
}
