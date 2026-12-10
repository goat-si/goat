// GOAT 2 seam (P5-10): Settings > Storage preview of the pinned worktree rules the host adds to agents in
// GOAT-managed worktrees (crates/goat2-host-worktree/src/worktree/agent_rules.rs). The text comes from
// @goat2/contracts-rs, which the host's formatter is tested against, so the preview is what agents get.
import { formatPinnedWorktreeInstructions } from "@goat2/contracts-rs";
import { useWebT } from "../../../i18n/index.ts";
import { SettingsSection } from "../../components/settings/settingsLayout";

const BUILT_IN_PREVIEW = formatPinnedWorktreeInstructions([]);

export function WorktreeAgentRulesPreview({ remote = false }: { readonly remote?: boolean }) {
  const t = useWebT();
  return (
    <SettingsSection id="storage-worktree-rules" title={t("settings.storage.worktreeRules.title")}>
      <div className="space-y-2 px-3 py-2.5 sm:px-4">
        <p className="text-xs text-muted-foreground">{t("settings.storage.worktreeRules.description")}</p>
        <pre
          aria-label={t("settings.storage.worktreeRules.previewLabel")}
          data-worktree-rules-preview=""
          className="max-h-64 overflow-auto rounded-md border border-border/60 p-3 font-mono text-xs whitespace-pre-wrap wrap-anywhere text-foreground/80 select-text"
        >
          {BUILT_IN_PREVIEW}
        </pre>
        <p className="text-xs text-muted-foreground">
          {t("settings.storage.worktreeRules.projectRules", { field: "worktree.agentRules", file: "goat.json" })}
        </p>
        {remote ? (
          <p data-worktree-rules-remote="" className="text-xs text-muted-foreground">
            {t("settings.storage.worktreeRules.remoteNote")}
          </p>
        ) : null}
      </div>
    </SettingsSection>
  );
}
