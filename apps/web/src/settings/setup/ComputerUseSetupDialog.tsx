// Settings > Computer use setup checklist: helper, Accessibility, Screen Recording and the optional Esc
// stop on macOS (Allow runs the helper's own macOS prompt, then opens the pane), the platform readiness
// rows on Windows and Linux, and read-only rows for another machine, whose grants happen at its screen.
import {
  deriveComputerUseSetupChecklist,
  deriveMacPermissionCause,
  type PermissionPromptOutcome,
  type SetupPane,
  type SetupRow,
  type SetupRowAction,
} from "@goat2/client";
import type { ComputerUsePermissions } from "../../host/computerUsePermissions.ts";
import { derivePlatformReadinessChecklist } from "../../host/computerUseViewModel.ts";
import { useWebLocale, useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { Button, MUTED, text } from "../../providers/ui.tsx";
import { SetupChecklistDialog, type SetupChecklistRowView } from "./SetupChecklistDialog.tsx";

export interface ComputerUseSetupDialogProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly platform: "macos" | "linux" | "windows" | "unknown";
  readonly permissions: ComputerUsePermissions | null;
  /** Another machine's label when the page shows another machine (rows read-only). */
  readonly remoteLabel: string | null;
  readonly lastPrompt: PermissionPromptOutcome | null;
  readonly waitingPane: SetupPane | null;
  readonly busyPane: SetupPane | null;
  readonly error: string | null;
  readonly onAllow: (pane: SetupPane) => void;
  readonly onOpenInputMonitoring: () => void;
  readonly onCheckAgain: () => void;
  readonly onOpenGuide: ((pane: SetupPane) => void) | null;
  readonly onCopy: ((id: string, value: string) => void) | null;
  readonly copiedId: string | null;
}

const ACTION_LABEL: Readonly<Record<SetupRowAction, WebTranslationKey>> = {
  allow_accessibility: "settings.computerUse.setup.allow",
  allow_screen_recording: "settings.computerUse.setup.allow",
  open_input_monitoring: "settings.computerUse.setup.openSettings",
  check_again: "settings.computerUse.setup.checkAgain",
  turn_on_device_support: "settings.computerUse.setup.allow",
  allow_phone_use: "settings.computerUse.setup.allow",
};

export function ComputerUseSetupDialog(props: ComputerUseSetupDialogProps) {
  const t = useWebT();
  const locale = useWebLocale();
  const remote = props.remoteLabel !== null;
  const platformItems =
    props.platform === "linux" || props.platform === "windows"
      ? derivePlatformReadinessChecklist(props.platform, props.permissions, locale).items
      : undefined;
  const list = deriveComputerUseSetupChecklist(
    {
      platform: props.platform,
      permissions: props.permissions,
      remote,
      waitingPane: props.waitingPane,
      lastPrompt: props.lastPrompt,
      ...(platformItems ? { platformItems } : {}),
    },
    (key, vars) => t(key, vars),
  );
  const cause =
    props.platform === "macos" && !remote ? deriveMacPermissionCause(props.permissions, props.lastPrompt, (key, vars) => t(key, vars)) : null;
  const statusLabel = (row: SetupRow): string => {
    if (row.status === "optional") return t("settings.computerUse.setup.optional");
    if (remote && row.status !== "blocked") return t("settings.computerUse.setup.pendingOn", { machine: props.remoteLabel ?? "" });
    if (row.status === "waiting") return t("settings.computerUse.setup.waiting");
    return "";
  };
  const name = props.permissions?.grantee?.name?.trim() || "GOAT 2 Computer Use";
  const macosControlPane =
    props.platform === "macos" ? props.permissions?.panes?.accessibility?.name?.trim() ?? "" : "";
  const isMacos273ProtectionPane = macosControlPane === "System & App Protection Override";
  const isMacos270ControlPane = macosControlPane === "Device Control and Data Access";
  const accessibilityTitle = isMacos273ProtectionPane
    ? t("settings.computerUse.setup.accessibility.titleMacos273")
    : isMacos270ControlPane
      ? t("settings.computerUse.setup.accessibility.titleMacos270")
      : t("settings.computerUse.setup.accessibility.title");
  const accessibilityMacosNote = isMacos273ProtectionPane
    ? t("settings.computerUse.setup.accessibility.macos273Note", { name })
    : isMacos270ControlPane
      ? t("settings.computerUse.setup.accessibility.macos270Note", { name })
      : undefined;
  const rows: SetupChecklistRowView[] = list.rows.map((row) => {
    const isAccessibilityRow = props.platform === "macos" && row.id === "accessibility";
    return {
      id: row.id,
      status: row.status,
      title: isAccessibilityRow ? accessibilityTitle : row.title,
      detail: row.detail,
      note:
        isAccessibilityRow && row.status !== "ready" && accessibilityMacosNote
          ? accessibilityMacosNote
          : row.note,
      statusLabel: statusLabel(row),
      actionLabel: row.action ? t(ACTION_LABEL[row.action]) : null,
      actionBusy:
        (row.action === "allow_accessibility" && props.busyPane === "accessibility") ||
        (row.action === "allow_screen_recording" && props.busyPane === "screen-recording"),
    };
  });
  const onAction = (rowId: string) => {
    const action = list.rows.find((row) => row.id === rowId)?.action;
    if (action === "allow_accessibility") props.onAllow("accessibility");
    else if (action === "allow_screen_recording") props.onAllow("screen-recording");
    else if (action === "open_input_monitoring") props.onOpenInputMonitoring();
    else if (action === "check_again") props.onCheckAgain();
  };

  return (
    <SetupChecklistDialog
      open={props.open}
      kind="computer-use"
      title={t("settings.computerUse.setup.title")}
      subtitle={
        remote
          ? t("settings.computerUse.setup.subtitleRemote", { machine: props.remoteLabel ?? "" })
          : t("settings.computerUse.setup.subtitle")
      }
      progressLabel={t("settings.computerUse.setup.progress", { ready: list.readyCount, total: list.requiredCount })}
      complete={list.complete}
      rows={rows}
      readyLabel={t("settings.computerUse.setup.allowed")}
      allSetLabel={t("settings.computerUse.setup.allSet")}
      doneLabel={t("settings.computerUse.setup.done")}
      laterLabel={t("settings.computerUse.setup.later")}
      closeLabel={t("settings.computerUse.setup.close")}
      error={props.error}
      onAction={onAction}
      onClose={props.onClose}
    >
      {cause ? (
        <details className="goat2-setup-recovery" data-setup-recovery={cause.kind}>
          <summary>{t("settings.computerUse.setup.recovery.title")}</summary>
          <div style={{ display: "flex", flexDirection: "column", gap: 8, paddingTop: 8 }}>
            <p data-setup-cause={cause.kind} style={{ ...text(12, MUTED), margin: 0 }}>
              {cause.line}
            </p>
            {cause.resetCommands.map((command, index) => (
              <div key={command} className="goat2-setup-code" data-setup-reset-command="">
                <code>{command}</code>
                {props.onCopy ? (
                  <Button onClick={() => props.onCopy?.(`setup-reset-${index}`, command)} label={`${t("settings.computerUse.setup.recovery.copy")}: ${command}`}>
                    {props.copiedId === `setup-reset-${index}`
                      ? t("settings.computerUse.setup.recovery.copied")
                      : t("settings.computerUse.setup.recovery.copy")}
                  </Button>
                ) : null}
              </div>
            ))}
            {cause.otherCopies.length > 0 ? (
              <div data-setup-other-copies="" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <span style={text(12, MUTED, 500)}>{t("settings.computerUse.setup.recovery.otherCopies")}</span>
                {cause.otherCopies.map((path) => (
                  <div key={path} className="goat2-setup-code">
                    <code>{path}</code>
                  </div>
                ))}
              </div>
            ) : null}
            {props.onOpenGuide ? (
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <span style={text(12, MUTED)}>{t("settings.computerUse.setup.recovery.guideHint", { name })}</span>
                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                  <Button onClick={() => props.onOpenGuide?.("accessibility")} label={`${t("settings.computerUse.setup.recovery.openGuide")}: ${accessibilityTitle}`}>
                    {accessibilityTitle}
                  </Button>
                  <Button onClick={() => props.onOpenGuide?.("screen-recording")} label={`${t("settings.computerUse.setup.recovery.openGuide")}: ${t("settings.computerUse.setup.screenRecording.title")}`}>
                    {t("settings.computerUse.setup.screenRecording.title")}
                  </Button>
                </div>
              </div>
            ) : null}
          </div>
        </details>
      ) : null}
    </SetupChecklistDialog>
  );
}

