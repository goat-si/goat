import type { ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { SettingsRow, SettingsSection } from "../components/settings/settingsLayout";
import { V1WorktreeSettingsSection } from "../WorktreeSettingsSection";
import { V1WorktreeTableSection } from "../WorktreeTableSection";

export function StorageWorktreesSection({
  renderWorktreeSection,
  worktreeLocationRow,
  isRemoteScope,
  environmentLabel,
}: {
  readonly renderWorktreeSection?: ((leadingRow: ReactNode, isRemoteScope: boolean) => ReactNode) | undefined;
  readonly worktreeLocationRow: ReactNode;
  readonly isRemoteScope: boolean;
  readonly environmentLabel: string;
}) {
  const t = useWebT();
  return (
    <>
      {renderWorktreeSection !== undefined ? (
        renderWorktreeSection(worktreeLocationRow, isRemoteScope)
      ) : (
        <>
          <V1WorktreeSettingsSection leadingRow={worktreeLocationRow} />
          {!isRemoteScope ? <V1WorktreeTableSection /> : null}
        </>
      )}
      {isRemoteScope ? (
        <SettingsSection
          id="storage-worktrees-remote"
          title={t("settings.storage.folders.category.worktrees")}
          hideTitle
        >
          <SettingsRow
            title={environmentLabel}
            description={t("settings.storage.worktrees.remoteOnly", { environment: environmentLabel })}
            data-worktrees-remote-only=""
          />
        </SettingsSection>
      ) : null}
    </>
  );
}
