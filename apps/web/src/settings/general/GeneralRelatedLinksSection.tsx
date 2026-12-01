// Settings › General: read-only Forge capability status and real navigation links to related settings pages.
import {
  useForgeCapability,
  V1SettingsButton,
  V1SettingsRow,
  V1SettingsSection,
} from "@v1/surfaces";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { SettingsPagePath } from "../settingsSearch.ts";

export interface GeneralRelatedLinksSectionProps {
  readonly onOpenSettings?: ((path: SettingsPagePath, hash?: string) => void) | undefined;
}

export function GeneralRelatedLinksSection({
  onOpenSettings,
}: GeneralRelatedLinksSectionProps = {}) {
  const client = useOptionalHostClient();
  const forge: boolean | null | undefined = useForgeCapability(client);

  const forgeStatus =
    forge === true
      ? "Forge integration is active on this host."
      : forge === false
        ? "Forge integration is not available on this host."
        : "Checking host Forge capability…";

  return (
    <V1SettingsSection id="related-settings" title="Related settings">
      <V1SettingsRow
        id="pr-watch-status"
        title="Pull requests & Git integration"
        description="Per-thread pull request watching and Git actions live in each thread's Pull Requests panel."
        status={forgeStatus}
      />

      <V1SettingsRow
        id="related-storage"
        title="Worktree cleanup & storage"
        description="Configure automatic worktree retention rules, snapshots, and disk cleanup."
        control={
          onOpenSettings ? (
            <V1SettingsButton
              onClick={() => onOpenSettings("/settings/storage", "storage-worktrees")}
            >
              Open Storage
            </V1SettingsButton>
          ) : null
        }
      />

      <V1SettingsRow
        id="related-diagnostics"
        title="Diagnostics & developer info"
        description="Inspect live host connection status, build metadata, store counts, and redacted diagnostics."
        control={
          onOpenSettings ? (
            <V1SettingsButton onClick={() => onOpenSettings("/settings/developer")}>
              Open Developer
            </V1SettingsButton>
          ) : null
        }
      />

      <V1SettingsRow
        id="related-updates"
        title="Updates & version"
        description="View app version, build stamp, and open-source notices. Automatic updates are not wired in GOAT 2 yet."
        control={
          onOpenSettings ? (
            <V1SettingsButton onClick={() => onOpenSettings("/settings/about")}>
              Open About
            </V1SettingsButton>
          ) : null
        }
      />
    </V1SettingsSection>
  );
}
