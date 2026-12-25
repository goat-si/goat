import type { MachineRef } from "@goat2/contracts-rs";
import { useRef, useState, type FormEvent } from "react";
import {
  CheckIcon,
  ChevronDownIcon,
  CornerLeftUpIcon,
  FolderIcon,
  FolderOpenIcon,
  RotateCcwIcon,
} from "../components/solar";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { pickDesktopFolder, readGoat2DesktopBridge } from "../desktop/useDesktopBridges.ts";
import { useClient } from "../host/HostProvider.tsx";
import { useHostProjects } from "../host/useHostProjects.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index";
import { cn } from "../lib/utils";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import {
  browseMachineKey,
  browsePathsEqual,
  folderDisplayName,
  normalizeBrowseRootPath,
  parentDirectoryOf,
  readRecentBrowseRoots,
  recordRecentBrowseRoot,
  relativeSubdirWithinWorkspace,
} from "./filesBrowseRoot";

interface DirectorySuggestion {
  readonly name: string;
  readonly fullPath: string;
}

function browseRootErrorMessage(
  error: { readonly code?: string; readonly reason?: string; readonly message?: string } | undefined,
  t: ReturnType<typeof useWebT>,
): string {
  const reason = error?.reason;
  if (reason === "remote_outdated" || reason === "remote_unsupported") {
    return t("files.rootSwitcher.remoteOutdated");
  }
  if (reason === "remote_unreachable") {
    return t("files.rootSwitcher.remoteUnreachable");
  }
  if (
    reason === "workspace_path_outside_root" ||
    reason === "sensitive_path_blocked" ||
    reason === "permission_denied" ||
    reason === "not_allowed" ||
    error?.code === "permission_denied"
  ) {
    return t("files.rootSwitcher.errorRestricted");
  }
  if (reason === "workspace_root_not_found" || reason === "path_missing" || error?.code === "not_found") {
    return t("files.rootSwitcher.errorNotFound");
  }
  if (
    reason === "workspace_root_not_directory" ||
    reason === "not_a_directory" ||
    error?.code === "failed_precondition"
  ) {
    return t("files.rootSwitcher.errorNotDirectory");
  }
  return t("files.rootSwitcher.errorUnavailable");
}

function FilesRootSwitcherBody({
  defaultCwd,
  activeRoot,
  isCustomRoot,
  projectRoot,
  isWorktree,
  threadId,
  remoteMachine,
  onSelectRoot,
  onResetRoot,
  onClose,
}: {
  readonly defaultCwd: string;
  readonly activeRoot: string;
  readonly isCustomRoot: boolean;
  readonly projectRoot: string | null;
  readonly isWorktree: boolean;
  readonly threadId: string;
  readonly remoteMachine: MachineRef | null;
  readonly onSelectRoot: (root: string) => void;
  readonly onResetRoot: () => void;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const client = useClient();
  const imeFormProps = useImeSafeFormProps();
  const isRemote = remoteMachine !== null;
  const machineKey = browseMachineKey(remoteMachine?.nodeId);
  const { projects: machineProjects } = useHostProjects(remoteMachine, { enabled: true });
  const [recentRoots, setRecentRoots] = useState<readonly string[]>(() =>
    readRecentBrowseRoots(machineKey),
  );
  const [typedPath, setTypedPath] = useState("");
  const [suggestions, setSuggestions] = useState<readonly DirectorySuggestion[]>([]);
  const [browseNotice, setBrowseNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [validating, setValidating] = useState(false);
  const browseSeqRef = useRef(0);
  const browseTimerRef = useRef<number | null>(null);
  const validateSeqRef = useRef(0);
  const lastPickedRef = useRef<string | null>(null);

  const hasNativePicker = !isRemote && typeof readGoat2DesktopBridge()?.pickFolder === "function";
  const parentDir = parentDirectoryOf(activeRoot);
  const showProjectRoot =
    projectRoot !== null && !browsePathsEqual(projectRoot, defaultCwd);

  // React 19 callback-ref cleanup: cancels pending debounce timers and invalidates in-flight
  // autocomplete/validation RPCs when the popover unmounts without needing a useEffect.
  const attachPopoverBody = (element: HTMLDivElement | null) => {
    if (element === null) return;
    return () => {
      if (browseTimerRef.current !== null) {
        window.clearTimeout(browseTimerRef.current);
        browseTimerRef.current = null;
      }
      browseSeqRef.current += 1;
      validateSeqRef.current += 1;
    };
  };

  const scheduleAutocomplete = (rawValue: string) => {
    if (browseTimerRef.current !== null) {
      window.clearTimeout(browseTimerRef.current);
      browseTimerRef.current = null;
    }
    const partialPath = rawValue.trim();
    if (
      !partialPath ||
      partialPath === lastPickedRef.current ||
      (!partialPath.startsWith("/") &&
        !partialPath.startsWith("~") &&
        !/^[A-Za-z]:[\\/]/.test(partialPath))
    ) {
      browseSeqRef.current += 1;
      setSuggestions([]);
      setBrowseNotice(null);
      return;
    }
    const seq = ++browseSeqRef.current;
    browseTimerRef.current = window.setTimeout(() => {
      browseTimerRef.current = null;
      void client
        .command({
          type: "browse_directory",
          partialPath,
          cwd: activeRoot,
          ...(remoteMachine ? { machine: remoteMachine } : {}),
        })
        .then((res) => {
          if (browseSeqRef.current !== seq) return;
          if (res.ok && res.value?.directoryBrowse) {
            setSuggestions(res.value.directoryBrowse.entries.slice(0, 6));
            setBrowseNotice(null);
          } else if (
            res.error?.reason === "remote_outdated" ||
            res.error?.reason === "remote_unsupported"
          ) {
            setSuggestions([]);
            setBrowseNotice(t("files.rootSwitcher.remoteOutdated"));
          } else {
            setSuggestions([]);
            setBrowseNotice(null);
          }
        })
        .catch(() => {
          if (browseSeqRef.current === seq) {
            setSuggestions([]);
          }
        });
    }, 120);
  };

  const commitTarget = async (rawPath: string) => {
    const normalized = normalizeBrowseRootPath(rawPath);
    if (normalized === null) {
      setError(t("files.rootSwitcher.errorInvalidPath"));
      return;
    }
    if (browsePathsEqual(normalized, defaultCwd)) {
      setError(null);
      onResetRoot();
      onClose();
      return;
    }
    const seq = ++validateSeqRef.current;
    setValidating(true);
    setError(null);
    const subRel = relativeSubdirWithinWorkspace(defaultCwd, normalized);
    const verifyDirPath = subRel !== null ? subRel : normalized;
    try {
      const answer = await client.workspaceListEntries(defaultCwd, verifyDirPath, {
        threadId,
        ...(remoteMachine ? { machine: remoteMachine } : {}),
      });
      if (validateSeqRef.current !== seq) return;
      setValidating(false);
      if (!answer.ok || !answer.value?.workspaceListing) {
        setError(browseRootErrorMessage(answer.error, t));
        return;
      }
      setRecentRoots(recordRecentBrowseRoot(machineKey, normalized));
      onSelectRoot(normalized);
      onClose();
    } catch {
      if (validateSeqRef.current !== seq) return;
      setValidating(false);
      setError(t("files.rootSwitcher.errorUnavailable"));
    }
  };

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (validating) return;
    void commitTarget(typedPath);
  };

  const handlePickNativeFolder = async () => {
    if (!hasNativePicker || validating) return;
    setError(null);
    const picked = await pickDesktopFolder({ initialPath: activeRoot });
    if (!picked) return;
    lastPickedRef.current = picked.trim();
    setTypedPath(picked);
    await commitTarget(picked);
  };

  const projectChoices = machineProjects.filter(
    (project) =>
      project.workspaceRoot &&
      !browsePathsEqual(project.workspaceRoot, defaultCwd) &&
      (!showProjectRoot || !projectRoot || !browsePathsEqual(project.workspaceRoot, projectRoot)),
  );
  const recentChoices = recentRoots.filter(
    (root) =>
      !browsePathsEqual(root, defaultCwd) &&
      (!showProjectRoot || !projectRoot || !browsePathsEqual(root, projectRoot)) &&
      !projectChoices.some((project) => browsePathsEqual(project.workspaceRoot, root)),
  );

  return (
    <div ref={attachPopoverBody} className="flex flex-col gap-2.5 text-xs" data-files-root-popover>
      <div className="flex items-center justify-between gap-2">
        <span className="font-medium text-foreground">{t("files.rootSwitcher.title")}</span>
        {remoteMachine ? (
          <span
            className="max-w-[140px] truncate rounded-sm bg-muted/60 px-1.5 py-0.5 text-xs text-muted-foreground"
            data-files-root-machine={remoteMachine.nodeId}
          >
            {remoteMachine.name || remoteMachine.nodeId}
          </span>
        ) : null}
      </div>

      {isCustomRoot ? (
        <div className="flex items-center justify-between gap-2 rounded-md bg-muted/50 px-2 py-1.5">
          <div className="min-w-0 flex-1">
            <div className="text-xs text-muted-foreground">
              {t("files.rootSwitcher.currentCustom")}
            </div>
            <div className="truncate font-mono text-xs text-foreground">
              {activeRoot}
            </div>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="xs"
            className="shrink-0 gap-1"
            data-files-popover-reset
            disabled={validating}
            onClick={() => {
              onResetRoot();
              onClose();
            }}
          >
            <RotateCcwIcon className="size-3" />
            <span>{t("files.rootSwitcher.resetShort")}</span>
          </Button>
        </div>
      ) : null}

      <div className="flex flex-col gap-0.5">
        <button
          type="button"
          className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left transition-colors hover:bg-accent/60 focus-visible:bg-accent/60 focus-visible:outline-none"
          data-files-root-option="default"
          disabled={validating}
          onClick={() => {
            onResetRoot();
            onClose();
          }}
        >
          <FolderIcon className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="min-w-0 flex-1">
            <span className="block truncate font-medium text-foreground">
              {isWorktree ? t("files.rootSwitcher.worktreeRoot") : t("files.rootSwitcher.workspaceRoot")}
            </span>
            <span className="block truncate font-mono text-xs text-muted-foreground">
              {defaultCwd}
            </span>
          </span>
          {!isCustomRoot ? <CheckIcon className="size-3.5 shrink-0 text-foreground" /> : null}
        </button>

        {showProjectRoot && projectRoot ? (
          <button
            type="button"
            className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left transition-colors hover:bg-accent/60 focus-visible:bg-accent/60 focus-visible:outline-none"
            data-files-root-option="project"
            disabled={validating}
            onClick={() => {
              void commitTarget(projectRoot);
            }}
          >
            <FolderIcon className="size-3.5 shrink-0 text-muted-foreground" />
            <span className="min-w-0 flex-1">
              <span className="block truncate font-medium text-foreground">
                {t("files.rootSwitcher.projectRoot")}
              </span>
              <span className="block truncate font-mono text-xs text-muted-foreground">
                {projectRoot}
              </span>
            </span>
            {browsePathsEqual(activeRoot, projectRoot) ? (
              <CheckIcon className="size-3.5 shrink-0 text-foreground" />
            ) : null}
          </button>
        ) : null}

        {parentDir !== null ? (
          <button
            type="button"
            className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left transition-colors hover:bg-accent/60 focus-visible:bg-accent/60 focus-visible:outline-none"
            data-files-root-option="parent"
            disabled={validating}
            onClick={() => {
              void commitTarget(parentDir);
            }}
          >
            <CornerLeftUpIcon className="size-3.5 shrink-0 text-muted-foreground" />
            <span className="min-w-0 flex-1">
              <span className="block truncate text-foreground">
                {t("files.rootSwitcher.parentFolder")}
              </span>
              <span className="block truncate font-mono text-xs text-muted-foreground">
                {parentDir}
              </span>
            </span>
          </button>
        ) : null}
      </div>

      <form
        {...imeFormProps}
        onSubmit={handleSubmit}
        className="flex flex-col gap-1.5 border-t border-border/60 pt-2"
      >
        <div className="flex items-center gap-1.5">
          <Input
            type="text"
            size="sm"
            value={typedPath}
            placeholder={t("files.rootSwitcher.pathPlaceholder")}
            aria-label={t("files.rootSwitcher.pathPlaceholder")}
            data-files-root-input
            spellCheck={false}
            disabled={validating}
            className="min-w-0 flex-1 font-mono text-xs"
            onChange={(event) => {
              const nextValue = event.target.value;
              setTypedPath(nextValue);
              if (error) setError(null);
              scheduleAutocomplete(nextValue);
            }}
          />
          <Button
            type="submit"
            variant="secondary"
            size="xs"
            data-files-root-apply
            disabled={validating || typedPath.trim().length === 0}
          >
            {validating ? t("files.rootSwitcher.opening") : t("files.rootSwitcher.open")}
          </Button>
        </div>

        {hasNativePicker ? (
          <Button
            type="button"
            variant="ghost"
            size="xs"
            className="justify-start gap-1.5 px-1.5 text-muted-foreground hover:text-foreground"
            data-files-root-pick-native
            disabled={validating}
            onClick={() => {
              void handlePickNativeFolder();
            }}
          >
            <FolderOpenIcon className="size-3.5 shrink-0" />
            <span>{t("files.rootSwitcher.chooseFolder")}</span>
          </Button>
        ) : null}

        {suggestions.length > 0 ? (
          <div
            className="flex max-h-36 flex-col gap-0.5 overflow-y-auto rounded-md border border-border/60 p-1"
            data-files-root-suggestions
          >
            {suggestions.map((entry) => (
              <div
                key={entry.fullPath}
                className="flex items-center gap-1 rounded-sm px-1.5 py-1 hover:bg-accent/60"
              >
                <button
                  type="button"
                  className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
                  data-files-root-suggestion={entry.fullPath}
                  onClick={() => {
                    const sep =
                      entry.fullPath.includes("\\") && !entry.fullPath.includes("/") ? "\\" : "/";
                    const next = entry.fullPath.endsWith(sep) ? entry.fullPath : `${entry.fullPath}${sep}`;
                    setTypedPath(next);
                    setError(null);
                    scheduleAutocomplete(next);
                  }}
                >
                  <FolderIcon className="size-3 shrink-0 text-muted-foreground" />
                  <span className="truncate text-foreground">{entry.name}</span>
                </button>
                <Button
                  type="button"
                  variant="ghost"
                  size="xs"
                  className="h-5 px-1.5 text-xs"
                  data-files-root-suggestion-open={entry.fullPath}
                  disabled={validating}
                  onClick={() => {
                    void commitTarget(entry.fullPath);
                  }}
                >
                  {t("files.rootSwitcher.open")}
                </Button>
              </div>
            ))}
          </div>
        ) : null}

        {browseNotice ? (
          <p className="text-xs leading-snug text-muted-foreground" data-files-root-notice>
            {browseNotice}
          </p>
        ) : null}

        {error ? (
          <p role="alert" className="text-xs leading-snug text-destructive" data-files-root-error>
            {error}
          </p>
        ) : null}
      </form>

      {projectChoices.length > 0 ? (
        <div className="flex flex-col gap-0.5 border-t border-border/60 pt-2">
          <div className="px-2 pb-0.5 text-xs font-medium text-muted-foreground">
            {t("files.rootSwitcher.projectsHeading")}
          </div>
          {projectChoices.slice(0, 6).map((project) => (
            <button
              key={project.id}
              type="button"
              className="flex w-full items-center gap-2 rounded-md px-2 py-1 text-left transition-colors hover:bg-accent/60 focus-visible:bg-accent/60 focus-visible:outline-none"
              data-files-root-project={project.workspaceRoot}
              disabled={validating}
              onClick={() => {
                void commitTarget(project.workspaceRoot);
              }}
            >
              <FolderIcon className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-foreground">
                  {project.title || folderDisplayName(project.workspaceRoot)}
                </span>
                <span className="block truncate font-mono text-xs text-muted-foreground">
                  {project.workspaceRoot}
                </span>
              </span>
              {browsePathsEqual(activeRoot, project.workspaceRoot) ? (
                <CheckIcon className="size-3.5 shrink-0 text-foreground" />
              ) : null}
            </button>
          ))}
        </div>
      ) : null}

      {recentChoices.length > 0 ? (
        <div className="flex flex-col gap-0.5 border-t border-border/60 pt-2">
          <div className="px-2 pb-0.5 text-xs font-medium text-muted-foreground">
            {t("files.rootSwitcher.recentHeading")}
          </div>
          {recentChoices.map((root) => (
            <button
              key={root}
              type="button"
              className="flex w-full items-center gap-2 rounded-md px-2 py-1 text-left transition-colors hover:bg-accent/60 focus-visible:bg-accent/60 focus-visible:outline-none"
              data-files-root-recent={root}
              disabled={validating}
              onClick={() => {
                void commitTarget(root);
              }}
            >
              <FolderIcon className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-foreground">{folderDisplayName(root)}</span>
                <span className="block truncate font-mono text-xs text-muted-foreground">
                  {root}
                </span>
              </span>
              {browsePathsEqual(activeRoot, root) ? (
                <CheckIcon className="size-3.5 shrink-0 text-foreground" />
              ) : null}
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
}

export function FilesRootSwitcher({
  defaultCwd,
  activeRoot,
  isCustomRoot,
  projectRoot,
  isWorktree,
  threadId,
  remoteMachine,
  onSelectRoot,
  onResetRoot,
  onOpenRoot,
}: {
  readonly defaultCwd: string;
  readonly activeRoot: string;
  readonly isCustomRoot: boolean;
  readonly projectRoot: string | null;
  readonly isWorktree: boolean;
  readonly threadId: string;
  readonly remoteMachine: MachineRef | null;
  readonly onSelectRoot: (root: string) => void;
  readonly onResetRoot: () => void;
  readonly onOpenRoot?: (() => void) | undefined;
}) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const activeName = folderDisplayName(activeRoot);
  const rootLabel = (
    <>
      {isCustomRoot ? (
        <FolderOpenIcon className="size-3.5 shrink-0 text-foreground" />
      ) : (
        <FolderIcon className="size-3.5 shrink-0 text-muted-foreground" />
      )}
      <span
        data-files-root-name=""
        className={cn(
          "truncate text-xs",
          isCustomRoot ? "font-medium text-foreground" : "text-muted-foreground",
        )}
      >
        {activeName}
      </span>
    </>
  );

  return (
    <div
      className="flex min-w-0 shrink-0 items-center gap-0.5"
      data-files-active-root={activeRoot}
      data-files-custom-root={isCustomRoot ? "true" : "false"}
    >
      {onOpenRoot ? (
        <HintTooltip label={activeRoot}>
          <Button
            type="button"
            variant="ghost"
            size="xs"
            className="min-w-0 max-w-32 gap-1 px-1"
            data-files-open-root=""
            aria-label={activeName}
            onClick={onOpenRoot}
          >
            {rootLabel}
          </Button>
        </HintTooltip>
      ) : null}
      <Popover open={open} onOpenChange={setOpen}>
        <HintTooltip
          label={
            isCustomRoot
              ? `${activeRoot} — ${t("files.rootSwitcher.switchLabel")}`
              : `${defaultCwd} — ${t("files.rootSwitcher.switchLabel")}`
          }
        >
          <PopoverTrigger
            render={
              <Button
                type="button"
                variant="ghost"
                size="xs"
                className={onOpenRoot ? "size-6 p-0" : "h-7 min-w-0 max-w-36 gap-1 px-1.5"}
                aria-label={t("files.rootSwitcher.switchLabel")}
                data-files-root-switcher
              />
            }
          >
            {onOpenRoot ? null : rootLabel}
            <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
          </PopoverTrigger>
        </HintTooltip>
        <PopoverPopup align="start" side="bottom" width="md" padding="compact">
          {open ? (
            <FilesRootSwitcherBody
              defaultCwd={defaultCwd}
              activeRoot={activeRoot}
              isCustomRoot={isCustomRoot}
              projectRoot={projectRoot}
              isWorktree={isWorktree}
              threadId={threadId}
              remoteMachine={remoteMachine}
              onSelectRoot={onSelectRoot}
              onResetRoot={onResetRoot}
              onClose={() => setOpen(false)}
            />
          ) : null}
        </PopoverPopup>
      </Popover>

      {isCustomRoot ? (
        <HintTooltip label={`${t("files.rootSwitcher.resetToWorkspace")} (${defaultCwd})`}>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={t("files.rootSwitcher.resetToWorkspace")}
            data-files-reset-root
            onClick={onResetRoot}
          >
            <RotateCcwIcon className="size-3.5" />
          </Button>
        </HintTooltip>
      ) : null}
    </div>
  );
}
