// @v1/surfaces/settings type declarations: lazy subpath for lifted v1 settings screens and form primitives.
import type { ComponentType, KeyboardEvent as ReactKeyboardEvent, ReactNode } from "react";

export declare function projectTitleNeedsUpdate(
  title: string,
  custom: boolean,
  next: string,
  edited: boolean,
): boolean;
export declare function projectSettingsToast(
  type: "error" | "warning",
  title: string,
  description?: string,
): void;

/** Settings > Appearance (Wave 6-W3, Part 6): reactive theme mode, contrast, diff colors, typography, and motion. */
export declare const AppearanceSettingsScreen: ComponentType;

/** Settings > Developer (#6D): live client & host diagnostics backed by GOAT 2 host selectors, build info, and provider probes. */
export interface DeveloperDiagnosticsData {
  readonly transportState: "open" | "connecting" | "closed";
  readonly demoMode: boolean;
  readonly desktop: boolean;
  readonly everConnected: boolean;
  readonly disconnectCount: number;
  readonly outboxLength: number;
  readonly fromCache: boolean;
  readonly cardsCaughtUp: boolean;
  readonly build: {
    readonly commit: string;
    readonly branch: string;
    readonly builtAt: string;
    readonly dirty?: boolean | undefined;
  } | null;
  readonly store: {
    readonly threads: number;
    readonly activeRunningThreads: number;
    readonly needsYouThreads: number;
    readonly queuedThreads: number;
    readonly failedThreads: number;
    readonly bots: number;
    readonly projects: number;
    readonly projectsAvailable: boolean;
  };
  readonly providers: ReadonlyArray<{
    readonly driver: string;
    readonly enabled: boolean;
    readonly installed: boolean;
    readonly probeStatus: "ready" | "warning" | "error" | "disabled";
    readonly authStatus: "authenticated" | "unauthenticated" | "unknown" | (string & {});
  }> | null;
  readonly providersUnavailable: boolean;
  readonly sessionUptimeMs?: number | undefined;
  readonly capturedAt?: string | undefined;
}
export interface DeveloperSettingsScreenProps {
  readonly data: DeveloperDiagnosticsData;
  readonly onSnapshotCopied?: (json: string) => void;
}
export declare const DeveloperSettingsScreen: ComponentType<DeveloperSettingsScreenProps>;

/** Settings > Shortcuts (W6-W4): Verbatim GOAT 1 KeybindingsSettingsPanel backed by local custom overrides. */
export declare const ShortcutsSettingsScreen: ComponentType;

/** Subset of live client-local settings read/written by Settings > General modular sections. */
export interface GeneralClientSettings {
  readonly mathRenderingEnabled: boolean;
  readonly screenReaderAnnouncements: "status" | "messages" | "everything";
  readonly panelAnimationDurationMs: number;
  readonly diffLayout: "stacked" | "split";
  readonly diffFilesCollapsed: boolean;
  readonly diffIgnoreWhitespace: boolean;
  readonly sidebarProjectGroupingMode: "repository" | "repository_path" | "separate";
  readonly sidebarProjectSortOrder: "updated_at" | "created_at" | "manual";
  readonly sidebarThreadSortOrder: "updated_at" | "created_at";
  readonly browserLinkTarget: "system" | "app";
  readonly browserSearchEngine: "duckduckgo" | "google" | "bing" | "brave" | "kagi" | "ecosia" | "custom";
  readonly browserCustomSearchUrl: string;
  readonly browserDefaultZoomFactor: number;
  readonly browserDefaultAppearance: "system" | "light" | "dark";
  readonly browserRecordingFrameRate: 30 | 60;
  readonly browserRecordingShowKeyPresses: boolean;
  readonly browserRecordingShowMousePresses: boolean;
}

export declare const DEFAULT_GENERAL_CLIENT_SETTINGS: GeneralClientSettings;
export declare function useGeneralClientSettings(): GeneralClientSettings;
export declare function updateGeneralClientSettings(patch: Partial<GeneralClientSettings>): Promise<boolean>;
export declare function useV1DiffHideTestFiles(): readonly [boolean, (next: boolean) => void];
export declare function isValidBrowserSearchUrlTemplate(template: string): boolean;
export declare function scrollToSettingsTarget(targetId: string, options?: { readonly highlight?: boolean }): boolean;

/** Lifted v1 settings layout & form primitives for GOAT 2 settings sections inside V1Boundary. */
export declare const V1SettingsSection: ComponentType<{
  readonly id?: string;
  readonly title: string;
  readonly className?: string;
  readonly children: ReactNode;
}>;
export declare const V1SettingsRow: ComponentType<{
  readonly id?: string;
  readonly title: ReactNode;
  readonly description?: ReactNode;
  readonly status?: ReactNode;
  readonly resetAction?: ReactNode;
  readonly control?: ReactNode;
  readonly className?: string;
  readonly children?: ReactNode;
}>;
export declare const V1SettingResetButton: ComponentType<{
  readonly label: string;
  readonly tooltip?: string;
  readonly disabled?: boolean;
  readonly onClick: () => void;
}>;
export declare const V1SettingsSwitch: ComponentType<{
  readonly checked: boolean;
  readonly disabled?: boolean;
  readonly ariaLabel: string;
  readonly onCheckedChange: (checked: boolean) => void;
}>;
export declare const V1SettingsSelect: ComponentType<{
  readonly value: string;
  readonly options: ReadonlyArray<{ readonly value: string; readonly label: string }>;
  readonly ariaLabel: string;
  readonly disabled?: boolean;
  readonly className?: string;
  readonly onValueChange: (value: string) => void;
}>;
export declare const V1SettingsInput: ComponentType<{
  readonly value: string;
  readonly placeholder?: string;
  readonly ariaLabel: string;
  readonly disabled?: boolean;
  readonly className?: string;
  readonly onChange: (value: string) => void;
  readonly onBlur?: (value: string) => void;
  readonly onKeyDown?: (event: ReactKeyboardEvent<HTMLInputElement>) => void;
}>;
export declare const V1SettingsButton: ComponentType<{
  readonly variant?: "outline" | "ghost-muted";
  readonly size?: "sm" | "compact";
  readonly disabled?: boolean;
  readonly ariaLabel?: string;
  readonly className?: string;
  readonly onClick: () => void;
  readonly children: ReactNode;
}>;

/** Settings > General: host general settings, client display/composer/snooze preferences, and unified ModelChip text-generation picker. */
export declare const GeneralSettingsScreen: ComponentType<{
  readonly renderModelPicker?: (props: {
    readonly selection: {
      readonly instanceId: string;
      readonly model: string;
      readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
    };
    readonly disabled: boolean;
    readonly onChange: (next: {
      readonly instanceId: string;
      readonly model: string;
      readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
    }) => void;
  }) => ReactNode;
  readonly topSlot?: ReactNode;
  readonly afterGeneralSlot?: ReactNode;
  readonly confirmationsExtraRows?: ReactNode;
  readonly afterConfirmationsSlot?: ReactNode;
}>;

/** Settings > Skills & MCP (W4-3): AgentToolsSettings, external McpServersSettings, and GlobalSkillsSettings. */
export declare const SkillsMcpSettingsScreen: ComponentType;

export type AboutUpdateInstallPolicy = "restart-when-idle" | "install-on-quit" | "paused";
export interface AboutUpdateStatusProps {
  readonly description: string;
  readonly actionLabel: string | null;
  readonly busy: boolean;
  readonly onAction?: () => void;
  readonly installPolicy?: AboutUpdateInstallPolicy;
  readonly installPolicyDisabled?: boolean;
  readonly onInstallPolicyChange?: (policy: AboutUpdateInstallPolicy) => void;
}
export declare const AboutSettingsScreen: ComponentType<{
  readonly updateStatus?: AboutUpdateStatusProps;
}>;

/** Settings › Notifications (P5-N). */
export declare const NotificationSettingsScreen: ComponentType<{
  readonly threadAlerts: "needs_you" | "needs_you_and_results";
  readonly onThreadAlertsChange: (value: "needs_you" | "needs_you_and_results") => void;
  readonly botAlerts: "needs_you" | "needs_you_and_results" | "off";
  readonly onBotAlertsChange: (value: "needs_you" | "needs_you_and_results" | "off") => void;
  /** A status line under the bot alerts row (a save that failed). */
  readonly botAlertsStatus: string | null;
  readonly botAlertsSaving: boolean;
}>;

/** Settings › Storage (Neon W8). */
export declare const StorageSettingsScreen: ComponentType<{
  readonly diskUsageSection?: ReactNode;
  readonly renderWorktreeSection?: (leadingRow: ReactNode) => ReactNode;
  readonly previewPanel?: ReactNode;
}>;
export declare const V1WorktreeCleanupPreviewPanel: ComponentType;
export declare const V1WorktreeSettingsSection: ComponentType<{ readonly leadingRow?: ReactNode }>;
export declare const V1DiskUsageSection: ComponentType;
export declare const V1WorktreeTableSection: ComponentType;

/** v1's QR renderer (components/ui/qr-code.tsx, vendored Nayuki encoder): Settings › Machines' Pair a device. */
export declare const V1QRCodeSvg: ComponentType<{
  readonly value: string;
  readonly size?: number;
  readonly level?: "L" | "M" | "Q" | "H";
  readonly marginSize?: number;
  readonly title?: string;
}>;
