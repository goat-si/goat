import { HostErrorText } from "../../i18n/HostErrorText";
import { useEffect, useRef, useState } from "react";
import type { Project, WorktreeInventoryRow } from "@goat2/contracts-rs";
import { useClient } from "../../host/HostProvider.tsx";
import { useWebT, webT as translate } from "../../i18n/index.ts";
import { useLatestRef } from "../../lib/useLatest.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import { projectSettingsToast } from "../../surfaces.ts";
import {
  CARD_STYLE,
  CardHeader,
  disabledStyle,
  MONO_TEXT,
  SECONDARY_BUTTON,
  StatusPill,
  SUBTLE_BOX_STYLE,
} from "./styles.tsx";

function normalizeComparablePath(value: string): string {
  return value.trim().replace(/[\\/]+$/g, "");
}

function rowBelongsToProject(
  row: WorktreeInventoryRow,
  projectId: string,
  workspaceRoot: string,
): boolean {
  if (row.projectId && row.projectId === projectId) return true;
  const repo = normalizeComparablePath(row.repository);
  const root = normalizeComparablePath(workspaceRoot);
  return repo.length > 0 && repo === root;
}

function isNotGitRepoError(code: string | undefined, message: string | undefined): boolean {
  if (message && /not inside a git repository|not a git repository/i.test(message)) return true;
  return code === "failed_precondition" && Boolean(message && /git/i.test(message));
}

/** The host has no "folder is gone" answer for list_worktrees: a deleted project folder reads as not a git repository,
 * a deleted GOAT-made worktree as a changed identity. Only then is the folder itself looked up. */
function mayBeMissingFolder(code: string | undefined, message: string | undefined): boolean {
  return isNotGitRepoError(code, message) || Boolean(message && /managed worktree identity changed/i.test(message));
}

/** True only when the host says the folder does not exist; any other answer or failure is not proof. */
async function workspaceFolderIsMissing(client: ReturnType<typeof useClient>, workspaceRoot: string): Promise<boolean> {
  try {
    // The trailing slash lists the folder itself instead of matching its name in the parent.
    const partialPath = /[\\/]$/.test(workspaceRoot) ? workspaceRoot : `${workspaceRoot}/`;
    const res = await client.command({ type: "browse_directory", partialPath });
    return !res.ok && res.error?.reason === "path_missing";
  } catch {
    return false;
  }
}

export function ProjectCheckoutsCard({
  project,
  onMainMissingChange,
}: {
  readonly project: Project;
  /** Whether the project's main folder is gone from disk; false again as soon as the project or its folder changes. */
  readonly onMainMissingChange?: (missing: boolean) => void;
}) {
  const webT = useWebT();
  const client = useClient();
  const [rows, setRows] = useState<ReadonlyArray<WorktreeInventoryRow>>([]);
  const [truncated, setTruncated] = useState(false);
  const [notGitRepo, setNotGitRepo] = useState(false);
  const [folderMissing, setFolderMissing] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const requestSeq = useRef(0);
  const reportMainMissing = useLatestRef(onMainMissingChange);
  const reportedTarget = useRef<string | null>(null);
  const projectId = project.id;
  const workspaceRoot = project.workspaceRoot;

  // oxlint-disable-next-line goat/react-effect-budget -- fetches live host worktree inventory when the project id, workspace root, or refresh changes
  useEffect(() => {
    let active = true;
    const seq = ++requestSeq.current;
    const target = JSON.stringify([projectId, workspaceRoot]);
    if (reportedTarget.current !== target) {
      reportedTarget.current = target;
      reportMainMissing.current?.(false);
    }
    setLoading(true);
    setError(null);
    setNotGitRepo(false);
    setFolderMissing(false);

    void client
      .listWorktrees({ repo: workspaceRoot })
      .then(async (res) => {
        if (!active || requestSeq.current !== seq) return;
        if (!res.ok) {
          const missing =
            mayBeMissingFolder(res.error?.code, res.error?.message) &&
            (await workspaceFolderIsMissing(client, workspaceRoot));
          if (!active || requestSeq.current !== seq) return;
          setRows([]);
          setTruncated(false);
          reportMainMissing.current?.(missing);
          if (missing) {
            setFolderMissing(true);
          } else if (isNotGitRepoError(res.error?.code, res.error?.message)) {
            setNotGitRepo(true);
          } else {
            setError(res.error?.message ?? translate("settings.projects.checkouts.loadFailed"));
          }
          return;
        }
        const inventory = res.value?.worktreeInventory;
        const matching = (inventory?.worktrees ?? []).filter((row) =>
          rowBelongsToProject(row, projectId, workspaceRoot),
        );
        setRows(matching);
        setTruncated(Boolean(inventory?.truncated));
        reportMainMissing.current?.(matching.some((row) => row.main && row.missing));
      })
      .catch((err: unknown) => {
        if (!active || requestSeq.current !== seq) return;
        setRows([]);
        setTruncated(false);
        reportMainMissing.current?.(false);
        setError(err instanceof Error ? err.message : translate("settings.projects.checkouts.loadFailed"));
      })
      .finally(() => {
        if (active && requestSeq.current === seq) setLoading(false);
      });

    return () => {
      active = false;
    };
  }, [client, projectId, workspaceRoot, refreshTick]);

  const reveal = (targetPath: string) => {
    const fn = window.goat2Desktop?.revealInFinder;
    if (!fn) return;
    void fn(targetPath).catch((err: unknown) => {
      projectSettingsToast("error", webT("settings.projects.openFolderFailed"), err instanceof Error ? err.message : webT("settings.projects.errorGeneric"));
    });
  };

  const canReveal = Boolean(window.goat2Desktop?.revealInFinder);

  return (
    <div data-project-checkouts-card="" style={CARD_STYLE}>
      <CardHeader
        title={webT("settings.projects.checkouts.title")}
        description={webT("settings.projects.checkouts.description")}
        action={
          <button
            type="button"
            disabled={loading}
            onClick={() => setRefreshTick((n) => n + 1)}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(loading) }}
          >
            {loading ? webT("settings.projects.checkouts.refreshing") : webT("settings.projects.checkouts.refresh")}
          </button>
        }
      />

      {error ? (
        <p role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), margin: 0 }}>
          <HostErrorText message={error} />
        </p>
      ) : folderMissing ? (
        <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.projects.checkouts.missing")}</p>
      ) : notGitRepo ? (
        <p style={{ ...text(12, MUTED), margin: 0 }}>
          {webT("settings.projects.checkouts.notGitRepo")}
        </p>
      ) : loading && rows.length === 0 ? (
        <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.projects.checkouts.loading")}</p>
      ) : rows.length === 0 ? (
        <p style={{ ...text(12, MUTED), margin: 0 }}>
          {webT("settings.projects.checkouts.empty")}
        </p>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {rows.map((row) => (
            <div key={row.path} data-checkout-row={row.path} style={{ ...SUBTLE_BOX_STYLE, gap: 6 }}>
              <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 10 }}>
                <div style={{ minWidth: 0, display: "flex", flexDirection: "column", gap: 2 }}>
                  <div style={text(13, INK, 500)}>{row.branch ?? webT("settings.projects.checkouts.detachedHead")}</div>
                  <div style={{ ...text(12, MUTED), ...MONO_TEXT }}>{row.path}</div>
                </div>
                {canReveal && !row.missing && (
                  <button
                    type="button"
                    aria-label={webT("settings.projects.checkouts.revealAria", { name: row.branch ?? row.path })}
                    onClick={() => reveal(row.path)}
                    style={SECONDARY_BUTTON}
                  >
                    {webT("settings.projects.checkouts.reveal")}
                  </button>
                )}
              </div>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {row.main && <StatusPill label={webT("settings.projects.checkouts.main")} tone="ready" dot />}
                <StatusPill label={row.managed ? webT("settings.projects.checkouts.managed") : webT("settings.projects.checkouts.manual")} tone="muted" />
                {row.missing && <StatusPill label={webT("settings.projects.checkouts.missing")} tone="warn" dot />}
                {row.dirtyCount !== null && row.dirtyCount > 0 && (
                  <StatusPill label={webT("settings.projects.checkouts.dirty", { count: row.dirtyCount })} tone="warn" />
                )}
                {row.aheadCount !== null && row.aheadCount > 0 && (
                  <StatusPill label={webT("settings.projects.checkouts.ahead", { count: row.aheadCount })} tone="info" />
                )}
                {row.threads.length > 0 && (
                  <StatusPill
                    label={webT(row.threads.length === 1 ? "settings.projects.checkouts.threadsOne" : "settings.projects.checkouts.threadsOther", { count: row.threads.length })}
                    tone="muted"
                  />
                )}
              </div>
            </div>
          ))}
          {truncated && (
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              {webT("settings.projects.checkouts.truncated")}
            </p>
          )}
        </div>
      )}
    </div>
  );
}
