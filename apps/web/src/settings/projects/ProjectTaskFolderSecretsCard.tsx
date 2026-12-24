// Settings > Projects > Task Folder & Secrets card (P15-PR5).
// Manages multi-root task folder members and runs non-disclosing `project.secrets_check`.
import { useState, type ReactNode } from "react";
import type { Project, TaskFolderMemberInput } from "@goat2/contracts-rs";
import { useWebT } from "../../i18n/index.ts";
import { ErrorLine, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { CARD_STYLE, PRIMARY_BUTTON, SECONDARY_BUTTON, StatusPill } from "./styles.tsx";

export interface ProjectSecretCheckItem {
  readonly key: string;
  readonly source: string;
  readonly status: string;
  readonly reason?: string | null | undefined;
}

export interface ProjectTaskFolderSecretsCardProps {
  readonly project: Project;
  readonly disabled?: boolean | undefined;
  readonly onSaveMembers?: ((members: readonly TaskFolderMemberInput[]) => Promise<void>) | undefined;
  readonly onCheckSecrets?:
    | ((projectId: string, memberId?: string) => Promise<readonly ProjectSecretCheckItem[]>)
    | undefined;
}

export function ProjectTaskFolderSecretsCard({
  project,
  disabled = false,
  onSaveMembers,
  onCheckSecrets,
}: ProjectTaskFolderSecretsCardProps): ReactNode {
  const t = useWebT();
  const [newPath, setNewPath] = useState("");
  const [savingMember, setSavingMember] = useState(false);
  const [checkingSecrets, setCheckingSecrets] = useState(false);
  const [checks, setChecks] = useState<readonly ProjectSecretCheckItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const members = project.memberRoots ?? [];
  const busy = disabled || savingMember || checkingSecrets;

  const handleAddMember = async () => {
    const trimmed = newPath.trim();
    if (!trimmed || !onSaveMembers) return;
    setSavingMember(true);
    setError(null);
    const next: TaskFolderMemberInput[] = [
      ...members.map((m) => ({ path: m.path, ...(m.primary ? { primary: true } : {}) })),
      { path: trimmed },
    ];
    try {
      await onSaveMembers(next);
      setNewPath("");
    } catch (err: unknown) {
      setError(err instanceof Error && err.message ? err.message : t("settings.projects.secrets.checkFailed"));
    }
    setSavingMember(false);
  };

  const handleRemoveMember = async (memberId: string) => {
    if (!onSaveMembers) return;
    setSavingMember(true);
    setError(null);
    const next: TaskFolderMemberInput[] = members
      .filter((m) => m.id !== memberId)
      .map((m) => ({ path: m.path, ...(m.primary ? { primary: true } : {}) }));
    try {
      await onSaveMembers(next);
    } catch (err: unknown) {
      setError(err instanceof Error && err.message ? err.message : t("settings.projects.secrets.checkFailed"));
    }
    setSavingMember(false);
  };

  const handleCheckSecrets = async () => {
    if (!onCheckSecrets) return;
    setCheckingSecrets(true);
    setError(null);
    try {
      const results = await onCheckSecrets(project.id);
      setChecks(results);
    } catch (err: unknown) {
      setError(err instanceof Error && err.message ? err.message : t("settings.projects.secrets.checkFailed"));
    }
    setCheckingSecrets(false);
  };

  return (
    <section data-project-task-folder-secrets={project.id} style={CARD_STYLE}>
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <h3 style={{ ...text(14, INK, 600), margin: 0 }}>{t("settings.projects.taskFolder.title")}</h3>
        <p style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.projects.taskFolder.description")}</p>
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <div style={text(13, INK, 500)}>{t("settings.projects.taskFolder.membersHeading")}</div>
        {members.length === 0 ? (
          <div data-task-folder-members-empty="" style={text(12, FAINT)}>
            {t("settings.projects.taskFolder.membersEmpty")}
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            {members.map((member) => (
              <div
                key={member.id}
                data-task-folder-member={member.id}
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  padding: "6px 10px",
                  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                  border: `1px solid ${LINE}`,
                }}
              >
                <span style={{ ...text(12, INK, 500), fontFamily: "var(--font-mono, monospace)" }}>
                  {member.path}
                </span>
                {!member.primary && onSaveMembers ? (
                  <button
                    type="button"
                    disabled={busy}
                    data-task-folder-remove={member.id}
                    onClick={() => void handleRemoveMember(member.id)}
                    style={SECONDARY_BUTTON}
                  >
                    {t("settings.projects.taskFolder.removeMember")}
                  </button>
                ) : null}
              </div>
            ))}
          </div>
        )}

        {onSaveMembers ? (
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <input
              type="text"
              data-task-folder-path-input=""
              aria-label={t("settings.projects.taskFolder.memberPathPlaceholder")}
              disabled={busy}
              value={newPath}
              placeholder={t("settings.projects.taskFolder.memberPathPlaceholder")}
              onChange={(e) => setNewPath(e.target.value)}
              style={{
                flex: "1 1 0%",
                padding: "7px 10px",
                borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                border: `1px solid ${LINE}`,
                backgroundColor: "var(--surface-well, var(--goat2-surface, #FFFFFF))",
                color: INK,
                fontSize: 13,
              }}
            />
            <button
              type="button"
              data-task-folder-add-btn=""
              disabled={busy || newPath.trim().length === 0}
              onClick={() => void handleAddMember()}
              style={SECONDARY_BUTTON}
            >
              {t("settings.projects.taskFolder.addMember")}
            </button>
          </div>
        ) : null}
      </div>

      {onCheckSecrets || checks !== null || error ? (
        <div style={{ borderTop: `1px solid ${LINE}`, paddingTop: 12, display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
            <span style={text(13, INK, 500)}>{t("settings.projects.secrets.heading")}</span>
            {onCheckSecrets ? (
              <button
                type="button"
                data-project-secrets-check-btn=""
                disabled={busy}
                onClick={() => void handleCheckSecrets()}
                style={PRIMARY_BUTTON}
              >
                {checkingSecrets
                  ? t("settings.projects.secrets.checking")
                  : t("settings.projects.secrets.checkCta")}
              </button>
            ) : null}
          </div>

          <ErrorLine error={error} />

          {checks !== null ? (
            checks.length === 0 ? (
              <div data-project-secrets-empty="" style={text(12, FAINT)}>
                {t("settings.projects.secrets.empty")}
              </div>
            ) : (
              <div data-project-secrets-results="" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                {checks.map((item) => {
                  const ready = item.status === "ok" || item.status === "ready";
                  return (
                    <div
                      key={item.key}
                      data-project-secret-row={item.key}
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                        padding: "6px 10px",
                        borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
                        border: `1px solid ${LINE}`,
                      }}
                    >
                      <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                        <span style={{ ...text(12, INK, 500), fontFamily: "var(--font-mono, monospace)" }}>
                          {item.key}
                        </span>
                        {item.reason ? <span style={text(12, MUTED)}>{item.reason}</span> : null}
                      </div>
                      <StatusPill
                        label={ready ? t("settings.projects.secrets.ready") : t("settings.projects.secrets.missing")}
                        tone={ready ? "ready" : "danger"}
                        dot
                      />
                    </div>
                  );
                })}
              </div>
            )
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
