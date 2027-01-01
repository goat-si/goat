import {
  DesktopSnapShotMode,
  DesktopCaptureExtensionState,
  DesktopCaptureHelperState,
  DesktopSnapShotSetupAction,
  DesktopCaptureConfigRequest,
  DesktopCaptureConfigPreview,
} from "./desktopCaptureConfig.ts";
export * from "./desktopCaptureConfig.ts";
import type { DesktopPreviewFindBridge } from "./desktopPreviewFind.ts";
export * from "./desktopPreviewFind.ts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { PreviewCaptureFailureEncoded } from "./previewCapture.ts";
import { SnapShotSource } from "./chatAttachment.ts";
import { EnvironmentId, NonNegativeInt, TrimmedNonEmptyString } from "./baseSchemas.ts";
import { BrowserProfileId } from "./browserProfile.ts";
import type {
  BrowserImportResult,
  BrowserImportSource,
  BrowserImportSourceId,
} from "./browserImport.ts";
import { AuthAccessTokenResult, AuthSessionState } from "./auth.ts";
import { AdvertisedEndpoint } from "./remoteAccess.ts";
import type { DesktopBridgeParts, DesktopCuaPermissionPane } from "./desktopBridgeParts.ts";
import {
  DesktopSshEnvironmentTargetSchema,
  type DesktopSshEnvironmentTarget,
} from "./desktopSshTarget.ts";
import type * as PenMembers from "./penMembers.ts";
import { penEnsureOptionFields } from "./penMembers.ts";
import type { SystemSettingsPane } from "./desktopPermissions.ts";
import {
  type SshHostResult,
  SshHostStatus,
  SshRuntimePhase,
  SshRuntimeUpdateMode,
} from "./sshHost.ts";
import { ExecutionEnvironmentDescriptor } from "./environment.ts";
import type { DesktopCuaGrants, DesktopCuaVerification } from "./cua.ts";
import { type ClientSettings, type QuitConfirmationMode, SnapShotShortcut } from "./settings.ts";
import type { EditorId } from "./editor.ts";
import type { PreviewForwardedShortcut } from "./keybindings.ts";
import type { DesktopPreviewCaptureEvent, DesktopPreviewCursorEvent } from "./desktopBrowser.ts";
import { DesktopPreviewTabIdSchema } from "./desktopBrowser.ts";
import type { AnnotationVoiceBridge, AnnotationVoicePick } from "./previewAnnotationVoice.ts";
export {
  DesktopPreviewRegisterWebviewInputSchema,
  DesktopPreviewTabIdSchema,
} from "./desktopBrowser.ts";
import type {
  DesktopAppActivationRequest,
  DesktopAppActivationResponse,
} from "./desktopAppActivation.ts";

import type { ConfirmDialogOptions } from "./confirmDialog.ts";
import type { ContextMenuShow } from "./contextMenu.ts";
export { ContextMenuItemSchema, ContextMenuSourceSchema } from "./contextMenu.ts";
export type {
  ContextMenuItem,
  ContextMenuItemSchemaType,
  ContextMenuShow,
  ContextMenuSource,
} from "./contextMenu.ts";

export type QuitShortcutHintEvent =
  | { readonly state: "down"; readonly mode: Exclude<QuitConfirmationMode, "direct"> }
  | { readonly state: "up" };

export type DesktopUpdateStatus =
  | "disabled"
  | "idle"
  | "checking"
  | "up-to-date"
  | "up_to_date"
  | "available"
  | "downloading"
  | "staging"
  | "ready"
  | "downloaded"
  | "restarting_confirm_active"
  | "restarting_stopping_work"
  | "restarting_swapping"
  | "relaunching"
  | "error"
  | "error_retryable"
  | "error_permission"
  | "error_disk_space"
  | "error_translocated_or_readonly"
  | "timeout_stalled"
  | "unlinked_bundle_restart_required";

export type DesktopRuntimeArch = "arm64" | "x64" | "other";
export type DesktopTheme = "light" | "dark" | "system";
export type DesktopUpdateChannel = "latest" | "nightly";
export type DesktopAppStageLabel = "Alpha" | "Beta" | "Dev" | "Nightly";

export const DesktopUpdateStatusSchema = Schema.Literals([
  "disabled",
  "idle",
  "checking",
  "up-to-date",
  "up_to_date",
  "available",
  "downloading",
  "staging",
  "ready",
  "downloaded",
  "restarting_confirm_active",
  "restarting_stopping_work",
  "restarting_swapping",
  "relaunching",
  "error",
  "error_retryable",
  "error_permission",
  "error_disk_space",
  "error_translocated_or_readonly",
  "timeout_stalled",
  "unlinked_bundle_restart_required",
]);

export const DesktopUpdateStagingSubPhaseSchema = Schema.Literals([
  "mounting",
  "extracting",
  "verifying_signature",
  "preplacing",
  "cleaning",
]);
export type DesktopUpdateStagingSubPhase = typeof DesktopUpdateStagingSubPhaseSchema.Type;

export const DesktopUpdateProgressSchema = Schema.Struct({
  percent: Schema.NullOr(Schema.Number),
  transferredBytes: Schema.optionalKey(Schema.Number),
  totalBytes: Schema.optionalKey(Schema.Number),
  bytesPerSecond: Schema.optionalKey(Schema.Number),
});
export type DesktopUpdateProgress = typeof DesktopUpdateProgressSchema.Type;

export const DesktopUpdateRestartPhaseSchema = Schema.Struct({
  attemptId: Schema.String,
  startedAtMs: Schema.Number,
  deadlineMs: Schema.Number,
  activeWorkCount: Schema.NullOr(Schema.Number),
  activeWorkLabel: Schema.optionalKey(Schema.String),
  stoppingStep: Schema.optionalKey(
    Schema.Literals(["pausing_runs", "flushing_threads", "closing_helpers", "swapping"]),
  ),
  preStaged: Schema.Boolean,
  stalled: Schema.optionalKey(Schema.Boolean),
});
export type DesktopUpdateRestartPhase = typeof DesktopUpdateRestartPhaseSchema.Type;

export const DesktopUpdateErrorDetailSchema = Schema.Struct({
  context: Schema.Literals(["check", "download", "stage", "restart", "environment"]),
  code: Schema.NullOr(Schema.String),
  message: Schema.String,
  requiredBytes: Schema.optionalKey(Schema.Number),
  availableBytes: Schema.optionalKey(Schema.Number),
  logPath: Schema.optionalKey(Schema.String),
  manualDownloadVersion: Schema.optionalKey(Schema.String),
});
export type DesktopUpdateErrorDetail = typeof DesktopUpdateErrorDetailSchema.Type;
export const DesktopRuntimeArchSchema = Schema.Literals(["arm64", "x64", "other"]);
export const DesktopThemeSchema = Schema.Literals(["light", "dark", "system"]);
export const DesktopUpdateChannelSchema = Schema.Literals(["latest", "nightly"]);
export const DesktopAppStageLabelSchema = Schema.Literals(["Alpha", "Beta", "Dev", "Nightly"]);

export interface DesktopAppBranding {
  baseName: string;
  stageLabel: DesktopAppStageLabel;
  displayName: string;
}

export const DesktopAppBrandingSchema = Schema.Struct({
  baseName: Schema.String,
  stageLabel: DesktopAppStageLabelSchema,
  displayName: Schema.String,
});

export const DesktopCaptureConfigApplied = Schema.Struct({
  backupPath: Schema.NullOr(Schema.String),
  warning: Schema.NullOr(Schema.String),
});
export type DesktopCaptureConfigApplied = typeof DesktopCaptureConfigApplied.Type;

export const DesktopSnapShotState = Schema.Struct({
  mode: DesktopSnapShotMode,
  windows: Schema.optional(Schema.Boolean),
  linuxDesktop: Schema.optional(Schema.Literals(["gnome", "kde", "niri", "hyprland"])),
  linuxBackend: Schema.optional(
    Schema.Literals(["screenshot-portal", "gnome-extension", "niri", "kde", "hyprland", "picker"]),
  ),
  linuxFeedbackAvailable: Schema.optional(Schema.Boolean),
  shortcut: SnapShotShortcut,
  shortcutRegistered: Schema.Boolean,
  shortcutPending: Schema.optional(Schema.Boolean),
  shortcutCanRetry: Schema.optional(Schema.Boolean),
  shortcutLabel: Schema.optional(Schema.String),
  shortcutMessage: Schema.NullOr(Schema.String),
  shortcutBinding: Schema.optional(Schema.String),
  shortcutConfigPath: Schema.optional(Schema.String),
  shortcutActionRegistered: Schema.optional(Schema.Boolean),
  gnomeExtension: Schema.optional(DesktopCaptureExtensionState),
  kdeHelper: Schema.optional(DesktopCaptureHelperState),
  hyprlandHelper: Schema.optional(DesktopCaptureHelperState),
  macPermissions: Schema.optional(
    Schema.Struct({ screenRecording: Schema.Boolean, accessibility: Schema.Boolean }),
  ),
  shortcutVerified: Schema.optional(Schema.Boolean),
  message: Schema.NullOr(Schema.String),
});
export type DesktopSnapShotState = typeof DesktopSnapShotState.Type;

export const DesktopSnapShotShortcutAvailability = Schema.Struct({
  available: Schema.Boolean,
  message: Schema.NullOr(Schema.String),
});
export type DesktopSnapShotShortcutAvailability = typeof DesktopSnapShotShortcutAvailability.Type;

export const DesktopSnapShotId = TrimmedNonEmptyString.check(
  Schema.isMaxLength(64),
  Schema.isPattern(/^[a-f0-9-]+$/i),
);
export type DesktopSnapShotId = typeof DesktopSnapShotId.Type;

/** `id` is absent for failures before a capture exists. */
export const DesktopSnapShotEvent = Schema.Union([
  Schema.Struct({ type: Schema.Literal("requested"), id: DesktopSnapShotId }),
  Schema.Struct({ type: Schema.Literal("started"), id: DesktopSnapShotId }),
  Schema.Struct({ type: Schema.Literal("ready"), id: DesktopSnapShotId }),
  Schema.Struct({ type: Schema.Literal("failed"), id: Schema.optional(DesktopSnapShotId) }),
  Schema.Struct({ type: Schema.Literal("shortcut-changed") }),
]);
export type DesktopSnapShotEvent = typeof DesktopSnapShotEvent.Type;

export const DesktopPendingSnapShot = Schema.Struct({
  id: DesktopSnapShotId,
  name: Schema.String,
  mimeType: Schema.Literal("image/png"),
  sizeBytes: Schema.Int,
  source: SnapShotSource,
});
export type DesktopPendingSnapShot = typeof DesktopPendingSnapShot.Type;

export const DesktopSnapShot = Schema.Struct({
  ...DesktopPendingSnapShot.fields,
  dataUrl: Schema.String,
});
export type DesktopSnapShot = typeof DesktopSnapShot.Type;

export const DesktopSnapShotAnimationDestination = Schema.Struct({
  id: DesktopSnapShotId,
  viewportFrame: Schema.Struct({
    x: Schema.Number,
    y: Schema.Number,
    width: Schema.Number,
    height: Schema.Number,
  }),
  backgroundColor: Schema.String,
  borderColor: Schema.String,
  borderWidth: Schema.Number,
  cornerRadius: Schema.Number,
  details: Schema.optional(
    Schema.Struct({
      appName: SnapShotSource.fields.appName,
      windowTitle: SnapShotSource.fields.windowTitle,
      appIconDataUrl: SnapShotSource.fields.appIconDataUrl,
    }),
  ),
});
export type DesktopSnapShotAnimationDestination = typeof DesktopSnapShotAnimationDestination.Type;

export interface DesktopRuntimeInfo {
  hostArch: DesktopRuntimeArch;
  appArch: DesktopRuntimeArch;
  runningUnderArm64Translation: boolean;
}

export const DesktopUpdateInstallPolicySchema = Schema.Literals([
  "restart-when-idle",
  "install-on-quit",
  "paused",
]);
export type DesktopUpdateInstallPolicy = typeof DesktopUpdateInstallPolicySchema.Type;

export interface AppliedDesktopUpdateInfo {
  readonly fromVersion: string;
  readonly targetVersion: string;
  readonly releaseNotes: ReadonlyArray<DesktopUpdateReleaseNote>;
}

export interface ConfirmUpdateWorkspaceResult {
  readonly confirmed: boolean;
  readonly appliedUpdate?: AppliedDesktopUpdateInfo;
}

export interface DesktopUpdateState {
  epoch?: string;
  seq?: number;
  installPolicy: DesktopUpdateInstallPolicy;
  pendingRestartReason: null | "running-work" | "busy" | "unknown" | "paused";
  pendingUpdate: null | {
    readonly version: string;
    readonly channel: DesktopUpdateChannel;
    readonly downloadedAt: string;
  };
  recoveryStatus: null | "restoring" | "needs-network";
  enabled: boolean;
  status: DesktopUpdateStatus;
  channel: DesktopUpdateChannel;
  currentVersion: string;
  hostArch: DesktopRuntimeArch;
  appArch: DesktopRuntimeArch;
  runningUnderArm64Translation: boolean;
  availableVersion: string | null;
  downloadedVersion: string | null;
  stagedVersion?: string | null;
  stagingPhase?: DesktopUpdateStagingSubPhase | null;
  preStaged?: boolean;
  progress?: DesktopUpdateProgress | null;
  restart?: DesktopUpdateRestartPhase | null;
  errorDetail?: DesktopUpdateErrorDetail | null;
  lastAppliedUpdate?: AppliedDesktopUpdateInfo;
  releaseNotes: ReadonlyArray<DesktopUpdateReleaseNote>;
  omittedReleaseCount: number;
  downloadPercent: number | null;
  checkedAt: string | null;
  message: string | null;
  errorContext: "check" | "download" | "install" | null;
  canRetry: boolean;
  notAppliedVersion?: string;
  installationNotice?: string;
}

export interface DesktopUpdateReleaseNote {
  version: string;
  items: ReadonlyArray<string>;
  totalItems: number;
  /** ISO time from the update feed for the offered version, else `YYYY-MM-DD` from a prerelease version. */
  releasedAt?: string;
  /** Generated summaries only: the highlights paragraph. `items` then holds the fixes. */
  intro?: string;
  /** Generated summaries only, for example "275 changes from 22 contributors". */
  stats?: string;
}

export const DesktopUpdateReleaseNoteSchema = Schema.Struct({
  version: Schema.String,
  items: Schema.Array(Schema.String),
  totalItems: Schema.Number,
  releasedAt: Schema.optionalKey(Schema.String),
  intro: Schema.optionalKey(Schema.String),
  stats: Schema.optionalKey(Schema.String),
});

/** The downloaded update the desktop app will install; persisted in desktop settings. */
export const DesktopUpdatePendingRecordSchema = Schema.NullOr(
  Schema.Struct({
    version: Schema.String,
    channel: DesktopUpdateChannelSchema,
    downloadedAt: Schema.String,
  }),
);

export const AppliedDesktopUpdateInfoSchema = Schema.Struct({
  fromVersion: Schema.String,
  targetVersion: Schema.String,
  releaseNotes: Schema.Array(DesktopUpdateReleaseNoteSchema),
});

export const ConfirmUpdateWorkspaceResultSchema = Schema.Struct({
  confirmed: Schema.Boolean,
  appliedUpdate: Schema.optionalKey(AppliedDesktopUpdateInfoSchema),
});

export const DesktopUpdateStateSchema = Schema.Struct({
  epoch: Schema.optionalKey(Schema.String),
  seq: Schema.optionalKey(Schema.Number),
  // These four fields arrived with automatic updates; defaults keep reports from
  // older desktops and servers decodable during a version transition.
  installPolicy: DesktopUpdateInstallPolicySchema.pipe(
    Schema.withDecodingDefault(Effect.succeed("restart-when-idle" as const)),
  ),
  pendingRestartReason: Schema.NullOr(Schema.Literals(["running-work", "busy", "unknown", "paused"])).pipe(
    Schema.withDecodingDefault(Effect.succeed(null)),
  ),
  pendingUpdate: DesktopUpdatePendingRecordSchema.pipe(
    Schema.withDecodingDefault(Effect.succeed(null)),
  ),
  recoveryStatus: Schema.NullOr(Schema.Literals(["restoring", "needs-network"])).pipe(
    Schema.withDecodingDefault(Effect.succeed(null)),
  ),
  enabled: Schema.Boolean,
  status: DesktopUpdateStatusSchema,
  channel: DesktopUpdateChannelSchema,
  currentVersion: Schema.String,
  hostArch: DesktopRuntimeArchSchema,
  appArch: DesktopRuntimeArchSchema,
  runningUnderArm64Translation: Schema.Boolean,
  availableVersion: Schema.NullOr(Schema.String),
  downloadedVersion: Schema.NullOr(Schema.String),
  stagedVersion: Schema.optionalKey(Schema.NullOr(Schema.String)),
  stagingPhase: Schema.optionalKey(Schema.NullOr(DesktopUpdateStagingSubPhaseSchema)),
  preStaged: Schema.optionalKey(Schema.Boolean),
  progress: Schema.optionalKey(Schema.NullOr(DesktopUpdateProgressSchema)),
  restart: Schema.optionalKey(Schema.NullOr(DesktopUpdateRestartPhaseSchema)),
  errorDetail: Schema.optionalKey(Schema.NullOr(DesktopUpdateErrorDetailSchema)),
  lastAppliedUpdate: Schema.optionalKey(AppliedDesktopUpdateInfoSchema),
  releaseNotes: Schema.Array(DesktopUpdateReleaseNoteSchema),
  omittedReleaseCount: Schema.Number,
  downloadPercent: Schema.NullOr(Schema.Number),
  checkedAt: Schema.NullOr(Schema.String),
  message: Schema.NullOr(Schema.String),
  errorContext: Schema.NullOr(Schema.Literals(["check", "download", "install"])),
  canRetry: Schema.Boolean,
  notAppliedVersion: Schema.optionalKey(Schema.String),
  installationNotice: Schema.optionalKey(Schema.String),
});

export const DesktopCliCommandStateSchema = Schema.Struct({
  supported: Schema.Boolean,
  installedPath: Schema.NullOr(Schema.String),
  onPath: Schema.Boolean,
  shadowedBy: Schema.optionalKey(Schema.String),
  /** The app's bundled `goat` launcher, which runs without Node or a PATH entry. */
  launcherPath: Schema.NullOr(Schema.String),
});
export type DesktopCliCommandState = typeof DesktopCliCommandStateSchema.Type;

/**
 * The saved connection catalog exists but cannot be read. The file stays where it is until the
 * user starts fresh.
 */
export const DesktopConnectionCatalogUnreadableSchema = Schema.Struct({
  catalogPath: Schema.String,
  /** A byte-for-byte copy of the unreadable file, or null when the copy could not be written. */
  backupPath: Schema.NullOr(Schema.String),
  /**
   * `locked`: no key this app can read opens it, usually because another GOAT channel saved it.
   * `damaged`: the file is not a valid catalog.
   */
  reason: Schema.Literals(["locked", "damaged"]),
});
export type DesktopConnectionCatalogUnreadable =
  typeof DesktopConnectionCatalogUnreadableSchema.Type;

export interface DesktopUpdateActionResult {
  accepted: boolean;
  completed: boolean;
  state: DesktopUpdateState;
}

export const DesktopUpdateActionResultSchema = Schema.Struct({
  accepted: Schema.Boolean,
  completed: Schema.Boolean,
  state: DesktopUpdateStateSchema,
});

export interface DesktopUpdateCheckResult {
  checked: boolean;
  state: DesktopUpdateState;
}

export const DesktopUpdateCheckResultSchema = Schema.Struct({
  checked: Schema.Boolean,
  state: DesktopUpdateStateSchema,
});

export const PRIMARY_LOCAL_ENVIRONMENT_ID = "primary";

export interface DesktopEnvironmentBootstrap {
  // Stable backend identity used to reopen routed projects.
  id: string;
  label: string;
  // Actual distro for this run; id stays wsl:default when tracking the default.
  runningDistro?: string | null;
  httpBaseUrl: string | null;
  wsBaseUrl: string | null;
  bootstrapToken?: string;
  // A bearer the renderer uses as is, for a backend the desktop did not launch
  // and so cannot hand a reusable bootstrap token (the host's headless server).
  accessToken?: string;
  accessTokenExpiresAt?: string;
}

export const DesktopEnvironmentBootstrapSchema = Schema.Struct({
  id: Schema.String,
  label: Schema.String,
  runningDistro: Schema.optionalKey(Schema.NullOr(Schema.String)),
  httpBaseUrl: Schema.NullOr(Schema.String),
  wsBaseUrl: Schema.NullOr(Schema.String),
  bootstrapToken: Schema.optionalKey(Schema.String),
  accessToken: Schema.optionalKey(Schema.String),
  accessTokenExpiresAt: Schema.optionalKey(Schema.String),
});

export * from "./desktopSshTarget.ts";

export const DesktopSshHostStatusInputSchema = Schema.Struct({
  target: DesktopSshEnvironmentTargetSchema,
});
export type DesktopSshHostStatusInput = typeof DesktopSshHostStatusInputSchema.Type;

export const DesktopSshRuntimeUpdateInputSchema = Schema.Struct({
  target: DesktopSshEnvironmentTargetSchema,
  mode: Schema.optionalKey(SshRuntimeUpdateMode),
});
export type DesktopSshRuntimeUpdateInput = typeof DesktopSshRuntimeUpdateInputSchema.Type;

export type DesktopSshHostSource = "ssh-config" | "known-hosts";
export const DesktopSshHostSourceSchema = Schema.Literals(["ssh-config", "known-hosts"]);

export interface DesktopDiscoveredSshHost extends DesktopSshEnvironmentTarget {
  source: DesktopSshHostSource;
}

export const DesktopDiscoveredSshHostSchema = Schema.Struct({
  alias: Schema.String,
  hostname: Schema.String,
  username: Schema.NullOr(Schema.String),
  port: Schema.NullOr(Schema.Number),
  source: DesktopSshHostSourceSchema,
});

export interface DesktopSshEnvironmentBootstrap {
  target: DesktopSshEnvironmentTarget;
  httpBaseUrl: string;
  wsBaseUrl: string;
  pairingToken: string | null;
  attachmentId?: string;
  remotePort?: number;
  remoteServerKind?: "app" | "external" | "managed";
  /** GOAT version of the remote server, when the runtime reported one. Source runs omit it. */
  remoteServerVersion?: string;
  /**
   * A replacement the remote host scheduled for the runtime this connection reached, such as
   * a busy older build that will be swapped for this app's build once its work finishes.
   */
  pendingReplacement?: SshRuntimePendingReplacement;
}

export const SshRuntimePendingReplacementSchema = Schema.Struct({
  reason: Schema.Literals(["busy", "unknown", "contended"]),
  detail: Schema.optionalKey(Schema.Literal("recovery-stale")),
  refreshCause: Schema.optionalKey(Schema.Literal("drain_unavailable")),
  /** `capability`: the live runtime cannot issue sessions this app needs, such as memory scopes. */
  replacement: Schema.Literals(["older", "legacy", "incompatible", "capability"]),
  requestedVersion: Schema.String,
  liveVersion: Schema.String,
});
export type SshRuntimePendingReplacement = typeof SshRuntimePendingReplacementSchema.Type;

export const DesktopSshEnvironmentBootstrapSchema = Schema.Struct({
  target: DesktopSshEnvironmentTargetSchema,
  httpBaseUrl: Schema.String,
  wsBaseUrl: Schema.String,
  pairingToken: Schema.NullOr(Schema.String),
  attachmentId: Schema.optionalKey(TrimmedNonEmptyString),
  remotePort: Schema.optionalKey(Schema.Number),
  remoteServerKind: Schema.optionalKey(Schema.Literals(["app", "external", "managed"])),
  remoteServerVersion: Schema.optionalKey(Schema.String),
  pendingReplacement: Schema.optionalKey(SshRuntimePendingReplacementSchema),
});

export const DesktopSshRuntimePendingResultSchema = Schema.Struct({
  type: Schema.Literal("ssh-runtime-pending"),
  target: DesktopSshEnvironmentTargetSchema,
  pending: SshRuntimePendingReplacementSchema,
});
export type DesktopSshRuntimePendingResult = typeof DesktopSshRuntimePendingResultSchema.Type;
export type DesktopSshEnvironmentReadyOrPending =
  | DesktopSshEnvironmentBootstrap
  | DesktopSshRuntimePendingResult;

export interface DesktopSshPasswordPromptRequest {
  requestId: string;
  destination: string;
  username: string | null;
  prompt: string;
  expiresAt: string;
}

export const DesktopSshPasswordPromptCancelledType = "ssh-password-prompt-cancelled" as const;

export const DesktopSshPasswordPromptCancelledResultSchema = Schema.Struct({
  type: Schema.Literal(DesktopSshPasswordPromptCancelledType),
  message: Schema.String,
});

const sshPreparationProgressFields = {
  operationId: TrimmedNonEmptyString,
  phase: Schema.NullOr(SshRuntimePhase),
  hostAnswered: Schema.Boolean,
  remainingMs: NonNegativeInt,
  outcome: Schema.optionalKey(Schema.Literals(["ready", "pending", "failed", "superseded"])),
  attachmentId: Schema.optionalKey(TrimmedNonEmptyString),
  runtimeStatus: Schema.optionalKey(SshHostStatus),
};
const sshPreparationProgressShape = Schema.Struct(sshPreparationProgressFields);
const validSshPreparationProgress = Schema.makeFilter(
  (progress: typeof sshPreparationProgressShape.Type) =>
    progress.phase !== null
      ? progress.outcome === undefined &&
        progress.attachmentId === undefined &&
        progress.runtimeStatus === undefined
      : progress.outcome === "ready"
        ? progress.attachmentId !== undefined &&
          progress.runtimeStatus !== undefined &&
          (progress.runtimeStatus.state === "ready" ||
            progress.runtimeStatus.state === "providers_not_ready")
        : progress.outcome !== undefined &&
          progress.attachmentId === undefined &&
          progress.runtimeStatus === undefined,
);
export const DesktopSshPreparationProgressSchema = sshPreparationProgressShape.check(
  validSshPreparationProgress,
);
export type DesktopSshPreparationProgress = typeof DesktopSshPreparationProgressSchema.Type;
export const DesktopSshPreparationProgressEventSchema = Schema.Struct({
  requestId: TrimmedNonEmptyString,
  ...sshPreparationProgressFields,
}).check(validSshPreparationProgress);
export const DesktopSshAttemptContextSchema = Schema.Struct({
  supervisorId: TrimmedNonEmptyString.check(Schema.isMaxLength(128)),
  attemptId: NonNegativeInt,
  routeId: TrimmedNonEmptyString.check(Schema.isMaxLength(1024)),
});
export type DesktopSshAttemptContext = typeof DesktopSshAttemptContextSchema.Type;

export const DesktopSshEnvironmentEnsureOptionsSchema = Schema.Struct({
  ...penEnsureOptionFields,
  preparedAttachmentId: Schema.optionalKey(TrimmedNonEmptyString),
  issuePairingToken: Schema.optionalKey(Schema.Boolean),
  keyOnly: Schema.optionalKey(Schema.Boolean),
});

export const DesktopSshEnvironmentEnsureInputSchema = Schema.Struct({
  requestId: Schema.optionalKey(Schema.String),
  target: DesktopSshEnvironmentTargetSchema,
  options: Schema.optionalKey(DesktopSshEnvironmentEnsureOptionsSchema),
  caller: Schema.optionalKey(Schema.Literals(["saved-connection", "provision"])),
  attemptContext: Schema.optionalKey(DesktopSshAttemptContextSchema),
});

export const DesktopSshEnvironmentEnsureResultSchema = Schema.Union([
  DesktopSshEnvironmentBootstrapSchema,
  DesktopSshRuntimePendingResultSchema,
  DesktopSshPasswordPromptCancelledResultSchema,
]);

export const DesktopSshHttpBaseUrlInputSchema = Schema.Struct({
  httpBaseUrl: Schema.String,
});

export const DesktopSshBearerRequestInputSchema = Schema.Struct({
  httpBaseUrl: Schema.String,
  bearerToken: Schema.String,
});

export const DesktopSshBearerBootstrapInputSchema = Schema.Struct({
  httpBaseUrl: Schema.String,
  credential: Schema.String,
});

export const DesktopSshPasswordPromptResolutionInputSchema = Schema.Struct({
  requestId: Schema.String,
  password: Schema.NullOr(Schema.String),
});

export const PersistedSavedEnvironmentRecordSchema = Schema.Struct({
  environmentId: EnvironmentId,
  label: Schema.String,
  wsBaseUrl: Schema.String,
  httpBaseUrl: Schema.String,
  createdAt: Schema.String,
  lastConnectedAt: Schema.NullOr(Schema.String),
  desktopSsh: Schema.optionalKey(DesktopSshEnvironmentTargetSchema),
  relayManaged: Schema.optionalKey(
    Schema.Struct({
      relayUrl: Schema.String,
    }),
  ),
});
export type PersistedSavedEnvironmentRecord = typeof PersistedSavedEnvironmentRecordSchema.Type;

export type DesktopServerExposureMode = "local-only" | "network-accessible";

export const DesktopServerExposureModeSchema = Schema.Literals([
  "local-only",
  "network-accessible",
]);

export interface DesktopServerExposureState {
  mode: DesktopServerExposureMode;
  endpointUrl: string | null;
  advertisedHost: string | null;
  tailscaleServeEnabled: boolean;
  tailscaleServePort: number;
}

export const DesktopServerExposureStateSchema = Schema.Struct({
  mode: DesktopServerExposureModeSchema,
  endpointUrl: Schema.NullOr(Schema.String),
  advertisedHost: Schema.NullOr(Schema.String),
  tailscaleServeEnabled: Schema.Boolean,
  tailscaleServePort: Schema.Number,
});

export interface PickFolderOptions {
  initialPath?: string | null;
  targetEnvironmentId?: string;
}

export const PickFolderOptionsSchema = Schema.Struct({
  initialPath: Schema.optionalKey(Schema.NullOr(Schema.String)),
  targetEnvironmentId: Schema.optionalKey(Schema.String),
});

/** Oversized files have empty text so the main process never loads their contents. */
export interface PickedThemeFile {
  name: string;
  size: number;
  text: string;
}

export const PickedThemeFileSchema = Schema.Struct({
  name: Schema.String,
  size: Schema.Number,
  text: Schema.String,
});

export interface DesktopWslDistro {
  name: string;
  isDefault: boolean;
  version: 1 | 2;
}

export const DesktopWslDistroSchema = Schema.Struct({
  name: Schema.String,
  isDefault: Schema.Boolean,
  version: Schema.Literals([1, 2]),
});

export interface DesktopWslState {
  enabled: boolean;
  // null means "track the current WSL default distro".
  distro: string | null;
  available: boolean;
  wslOnly: boolean;
  distros: readonly DesktopWslDistro[];
  // Always null in wsl-only mode, which falls back to Windows with a dialog.
  preflightError: string | null;
}

export const DesktopWslStateSchema = Schema.Struct({
  enabled: Schema.Boolean,
  distro: Schema.NullOr(Schema.String),
  available: Schema.Boolean,
  wslOnly: Schema.Boolean,
  distros: Schema.Array(DesktopWslDistroSchema),
  preflightError: Schema.NullOr(Schema.String),
});

export type DesktopPreviewNavStatus =
  | { kind: "Idle" }
  | { kind: "Loading"; url: string; title: string }
  | { kind: "Success"; url: string; title: string }
  | {
      kind: "LoadFailed";
      url: string;
      title: string;
      code: number;
      description: string;
    };

export type DesktopPreviewColorScheme = "system" | "light" | "dark";

export const DesktopPreviewColorSchemeSchema: Schema.Codec<DesktopPreviewColorScheme> =
  Schema.Literals(["system", "light", "dark"]);

export const FAVICON_DATA_URL_MAX_LENGTH = 8192;
export const FAVICON_CAPTURED_AT_MAX = 8_640_000_000_000_000;

export interface DesktopPreviewFavicon {
  dataUrl: string;
  pageUrl: string;
  capturedAt: number;
}

export interface DesktopPreviewTabState {
  tabId: string;
  webContentsId: number | null;
  navStatus: DesktopPreviewNavStatus;
  canGoBack: boolean;
  canGoForward: boolean;
  zoomFactor: number;
  pictureInPicture: boolean;
  colorScheme: DesktopPreviewColorScheme;
  audioMuted: boolean;
  /** Chromium reports playback even when audioMuted is true. */
  audible: boolean;
  /** A download owned by this guest is still progressing; absent on older hosts. */
  downloading?: boolean;
  controller: "human" | "agent" | "none";
  /** A screenshot or stream of the guest is pending, so the client keeps it painting while hidden. */
  capturing: boolean;
  /** An agent CDP lease or step is active (plus bounded post-step grace); keeps hidden guest painting at 60 Hz. */
  agentActive?: boolean;
  /** An agent holds the tab, so the person's keyboard focus must not stay in it; absent when it may, and on older hosts. */
  keyboardShielded?: boolean;
  /** Additive internal IPC signal; absent on older hosts. */
  unresponsive?: boolean;
  /** Loading has continued for at least ten seconds; absent on older hosts. */
  slowLoading?: boolean;
  favicon?: DesktopPreviewFavicon;
  updatedAt: string;
}

export interface DesktopPreviewOpenLinkEvent {
  tabId: string;
  url: string;
  background: boolean;
}

export const DesktopPreviewRecordingInputSchema = Schema.Union([
  Schema.Struct({
    type: Schema.Literal("pointer"),
    phase: Schema.Literals(["move", "down", "up", "click"]),
    x: Schema.Finite,
    y: Schema.Finite,
    width: Schema.Finite.check(Schema.isGreaterThan(0)),
    height: Schema.Finite.check(Schema.isGreaterThan(0)),
  }),
  Schema.Struct({
    type: Schema.Literal("key"),
    label: Schema.NullOr(Schema.String.check(Schema.isMaxLength(100))),
    held: Schema.Boolean,
    width: Schema.Finite.check(Schema.isGreaterThan(0)),
  }),
  Schema.Struct({ type: Schema.Literal("clear") }),
]);
export type DesktopPreviewRecordingInput = typeof DesktopPreviewRecordingInputSchema.Type;
export interface DesktopPreviewRecordingInputEvent {
  readonly tabId: string;
  readonly input: DesktopPreviewRecordingInput;
}

export interface DesktopPreviewWebviewConfig {
  partition: string;
  /** Sandboxed with contextIsolation off so the picker preload can read the React DevTools hook. */
  webPreferences: string;
  /** Absolute file:// preload URL; null requires disabling element picking. */
  preloadUrl: string | null;
}

export const DesktopPreviewWebviewConfigSchema: Schema.Codec<DesktopPreviewWebviewConfig> =
  Schema.Struct({
    partition: Schema.String,
    webPreferences: Schema.String,
    preloadUrl: Schema.NullOr(Schema.String),
  });

export interface DesktopPreviewAnnotationTheme {
  colorScheme: "light" | "dark";
  radius: string;
  background: string;
  foreground: string;
  popover: string;
  popoverForeground: string;
  primary: string;
  primaryForeground: string;
  muted: string;
  mutedForeground: string;
  accent: string;
  accentForeground: string;
  border: string;
  input: string;
  ring: string;
  fontSans: string;
  fontMono: string;
}

export const DesktopPreviewAnnotationThemeSchema: Schema.Codec<DesktopPreviewAnnotationTheme> =
  Schema.Struct({
    colorScheme: Schema.Literals(["light", "dark"]),
    radius: Schema.String,
    background: Schema.String,
    foreground: Schema.String,
    popover: Schema.String,
    popoverForeground: Schema.String,
    primary: Schema.String,
    primaryForeground: Schema.String,
    muted: Schema.String,
    mutedForeground: Schema.String,
    accent: Schema.String,
    accentForeground: Schema.String,
    border: Schema.String,
    input: Schema.String,
    ring: Schema.String,
    fontSans: Schema.String,
    fontMono: Schema.String,
  });

export interface DesktopPreviewRecordingFrame {
  tabId: string;
  data: string;
  width: number;
  height: number;
  receivedAt: string;
}

export interface DesktopPreviewRecordingArtifact {
  id: string;
  tabId: string;
  path: string;
  mimeType: string;
  sizeBytes: number;
  createdAt: string;
}

export const DesktopPreviewRecordingArtifactSchema: Schema.Codec<DesktopPreviewRecordingArtifact> =
  Schema.Struct({
    id: Schema.String,
    tabId: DesktopPreviewTabIdSchema,
    path: Schema.String,
    mimeType: Schema.String,
    sizeBytes: Schema.Int,
    createdAt: Schema.String,
  });

export interface DesktopPreviewScreenshotArtifact {
  id: string;
  tabId: string;
  path: string;
  mimeType: "image/png";
  sizeBytes: number;
  createdAt: string;
}

export const DesktopPreviewScreenshotArtifactSchema: Schema.Codec<DesktopPreviewScreenshotArtifact> =
  Schema.Struct({
    id: Schema.String,
    tabId: DesktopPreviewTabIdSchema,
    path: Schema.String,
    mimeType: Schema.Literal("image/png"),
    sizeBytes: Schema.Int,
    createdAt: Schema.String,
  });

export interface PickedElementStackFrame {
  functionName: string | null;
  fileName: string | null;
  lineNumber: number | null;
  columnNumber: number | null;
}

export const PickedElementStackFrameSchema: Schema.Codec<PickedElementStackFrame> = Schema.Struct({
  functionName: Schema.NullOr(Schema.String),
  fileName: Schema.NullOr(Schema.String),
  lineNumber: Schema.NullOr(Schema.Number),
  columnNumber: Schema.NullOr(Schema.Number),
});

export interface PickedElementPayload {
  pageUrl: string;
  pageTitle: string | null;
  tagName: string;
  selector: string | null;
  htmlPreview: string;
  componentName: string | null;
  source: PickedElementStackFrame | null;
  stack: ReadonlyArray<PickedElementStackFrame>;
  styles: string;
  pickedAt: string;
}

export const PickedElementPayloadSchema: Schema.Codec<PickedElementPayload> = Schema.Struct({
  pageUrl: Schema.String,
  pageTitle: Schema.NullOr(Schema.String),
  tagName: Schema.String,
  selector: Schema.NullOr(Schema.String),
  htmlPreview: Schema.String,
  componentName: Schema.NullOr(Schema.String),
  source: Schema.NullOr(PickedElementStackFrameSchema),
  stack: Schema.Array(PickedElementStackFrameSchema),
  styles: Schema.String,
  pickedAt: Schema.String,
});

export interface PreviewAnnotationRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export const PreviewAnnotationRectSchema: Schema.Codec<PreviewAnnotationRect> = Schema.Struct({
  x: Schema.Number,
  y: Schema.Number,
  width: Schema.Number,
  height: Schema.Number,
});

export interface PreviewAnnotationPoint {
  x: number;
  y: number;
}

export const PreviewAnnotationPointSchema: Schema.Codec<PreviewAnnotationPoint> = Schema.Struct({
  x: Schema.Number,
  y: Schema.Number,
});

export interface PreviewAnnotationElementTarget {
  id: string;
  element: PickedElementPayload;
  rect: PreviewAnnotationRect;
}

export const PreviewAnnotationElementTargetSchema: Schema.Codec<PreviewAnnotationElementTarget> =
  Schema.Struct({
    id: Schema.String,
    element: PickedElementPayloadSchema,
    rect: PreviewAnnotationRectSchema,
  });

export interface PreviewAnnotationRegionTarget {
  id: string;
  rect: PreviewAnnotationRect;
}

export const PreviewAnnotationRegionTargetSchema: Schema.Codec<PreviewAnnotationRegionTarget> =
  Schema.Struct({
    id: Schema.String,
    rect: PreviewAnnotationRectSchema,
  });

export interface PreviewAnnotationStrokeTarget {
  id: string;
  color: string;
  width: number;
  points: ReadonlyArray<PreviewAnnotationPoint>;
  bounds: PreviewAnnotationRect;
}

export const PreviewAnnotationStrokeTargetSchema: Schema.Codec<PreviewAnnotationStrokeTarget> =
  Schema.Struct({
    id: Schema.String,
    color: Schema.String,
    width: Schema.Number,
    points: Schema.Array(PreviewAnnotationPointSchema),
    bounds: PreviewAnnotationRectSchema,
  });

export interface PreviewAnnotationStyleChange {
  targetId: string;
  selector: string | null;
  property: string;
  previousValue: string;
  value: string;
}

export const PreviewAnnotationStyleChangeSchema: Schema.Codec<PreviewAnnotationStyleChange> =
  Schema.Struct({
    targetId: Schema.String,
    selector: Schema.NullOr(Schema.String),
    property: Schema.String,
    previousValue: Schema.String,
    value: Schema.String,
  });

export interface PreviewAnnotationScreenshot {
  dataUrl: string;
  width: number;
  height: number;
  cropRect: PreviewAnnotationRect;
}

export const PreviewAnnotationScreenshotSchema: Schema.Codec<PreviewAnnotationScreenshot> =
  Schema.Struct({
    dataUrl: Schema.String,
    width: Schema.Number,
    height: Schema.Number,
    cropRect: PreviewAnnotationRectSchema,
  });

export interface PreviewAnnotationPayload {
  id: string;
  pageUrl: string;
  pageTitle: string | null;
  comment: string;
  elements: ReadonlyArray<PreviewAnnotationElementTarget>;
  regions: ReadonlyArray<PreviewAnnotationRegionTarget>;
  strokes: ReadonlyArray<PreviewAnnotationStrokeTarget>;
  styleChanges: ReadonlyArray<PreviewAnnotationStyleChange>;
  screenshot: PreviewAnnotationScreenshot | null;
  createdAt: string;
}

export const PreviewAnnotationPayloadSchema: Schema.Codec<PreviewAnnotationPayload> = Schema.Struct(
  {
    id: Schema.String,
    pageUrl: Schema.String,
    pageTitle: Schema.NullOr(Schema.String),
    comment: Schema.String,
    elements: Schema.Array(PreviewAnnotationElementTargetSchema),
    regions: Schema.Array(PreviewAnnotationRegionTargetSchema),
    strokes: Schema.Array(PreviewAnnotationStrokeTargetSchema),
    styleChanges: Schema.Array(PreviewAnnotationStyleChangeSchema),
    screenshot: Schema.NullOr(PreviewAnnotationScreenshotSchema),
    createdAt: Schema.String,
  },
);

export type PreviewAnnotationSubmission = "attach" | "send";
export const PreviewAnnotationSubmissionSchema: Schema.Codec<PreviewAnnotationSubmission> =
  Schema.Literals(["attach", "send"]);

export interface PreviewAnnotationSubmissionResult {
  annotation: PreviewAnnotationPayload;
  submission: PreviewAnnotationSubmission;
  screenshotFailed?: boolean;
}
export const PreviewAnnotationSubmissionResultSchema: Schema.Codec<PreviewAnnotationSubmissionResult> =
  Schema.Struct({
    annotation: PreviewAnnotationPayloadSchema,
    submission: PreviewAnnotationSubmissionSchema,
    screenshotFailed: Schema.optionalKey(Schema.Boolean),
  });

export const DesktopPreviewTabInputSchema = Schema.Struct({
  tabId: DesktopPreviewTabIdSchema,
});

/** Apply zoom and color scheme at creation to avoid flashing browser defaults. */
export const DesktopPreviewCreateTabInputSchema = Schema.Struct({
  tabId: DesktopPreviewTabIdSchema,
  zoomFactor: Schema.optional(Schema.Number.check(Schema.isGreaterThan(0))),
  colorScheme: Schema.optional(DesktopPreviewColorSchemeSchema),
  serverTab: Schema.optional(
    Schema.Struct({ threadId: TrimmedNonEmptyString, tabId: TrimmedNonEmptyString }),
  ),
});

export interface DesktopPreviewTabDefaults {
  readonly zoomFactor?: number | undefined;
  readonly colorScheme?: DesktopPreviewColorScheme | undefined;
  readonly serverTab?: { readonly threadId: string; readonly tabId: string } | undefined;
}

export const DesktopPreviewNavigateInputSchema = Schema.Struct({
  tabId: DesktopPreviewTabIdSchema,
  url: Schema.String,
});

export const DesktopPreviewConfigInputSchema = Schema.Struct({
  environmentId: EnvironmentId,
  /** Main must derive the partition to ensure its session has UA rewrites and permission handlers. */
  profileId: Schema.optional(BrowserProfileId),
});

export const DesktopPreviewClearDataInputSchema = Schema.Struct({
  environmentId: EnvironmentId,
  /** Omit to clear every profile; otherwise only this profile's partition. */
  profileId: Schema.optional(BrowserProfileId),
});

export const DesktopPreviewSetColorSchemeInputSchema = Schema.Struct({
  tabId: DesktopPreviewTabIdSchema,
  colorScheme: DesktopPreviewColorSchemeSchema,
});

export const DesktopPreviewSetZoomFactorInputSchema = Schema.Struct({
  tabId: DesktopPreviewTabIdSchema,
  zoomFactor: Schema.Number.check(Schema.isGreaterThan(0)),
});

export const DesktopPreviewSetAudioMutedInputSchema = Schema.Struct({
  tabId: DesktopPreviewTabIdSchema,
  audioMuted: Schema.Boolean,
});

export const DesktopPreviewAnnotationThemeInputSchema = Schema.Struct({
  theme: DesktopPreviewAnnotationThemeSchema,
});

export const DesktopPreviewAnnotationSendEnabledInputSchema = Schema.Struct({
  tabId: DesktopPreviewTabIdSchema,
  enabled: Schema.Boolean,
});

export const DesktopPreviewArtifactInputSchema = Schema.Struct({
  path: Schema.String.check(Schema.isTrimmed()).check(Schema.isNonEmpty()),
});

export const DesktopPreviewRecordingSaveInputSchema = Schema.Struct({
  tabId: DesktopPreviewTabIdSchema,
  mimeType: Schema.String.check(Schema.isTrimmed()).check(Schema.isNonEmpty()),
  data: Schema.Uint8Array,
});

/**
 * The machine is suspending, woke from sleep, or the user unlocked the screen.
 * `asleepMs` is how long the machine was suspended before a resume. It is
 * null for suspend/unlock, or when the desktop did not see the matching suspend.
 */
export interface DesktopSystemWakeEvent {
  readonly reason: "suspend" | "resume" | "unlock-screen";
  readonly asleepMs: number | null;
}

export interface DesktopBridge extends DesktopBridgeParts, PenMembers.DesktopPenBridge {
  getAppBranding: () => DesktopAppBranding | null;
  getRelayTelemetryEnabled?: () => boolean;
  getPathForFile?: (file: File) => string;
  getClientPlatform?: () => string;
  setNotificationBadge?: (badge: { count: number; image: string | null }) => Promise<void>;
  onNotificationBadgeClear?: (listener: () => void) => () => void;
  onTrackpadScrollEnd?: (listener: () => void) => () => void;
  onTrackpadScrollBegin?: (listener: () => void) => () => void;
  /**
   * Renderer `window.focus()` cannot raise an Electron window, and on Wayland
   * only the main process can spend a notification click's activation token.
   */
  revealWindow?: () => Promise<void>;
  /**
   * The OS locale as a BCP-47 tag, which the renderer cannot read for itself:
   * the packaged app ships only the `en-US` Chromium locale pak, so
   * `navigator.language` and the default `Intl` locale are pinned to `en-US`
   * regardless of OS settings.
   */
  getSystemLocale?: () => string | null;
  getLocalEnvironmentBootstraps: () => readonly DesktopEnvironmentBootstrap[];
  getHostEnvironmentId?: () => Promise<string | null>;
  getLocalEnvironmentEnabled?: () => boolean;
  setLocalEnvironmentEnabled?: (enabled: boolean) => Promise<void>;
  getLocalEnvironmentBearerToken: () => Promise<string>;
  getClientSettings: () => Promise<ClientSettings | null>;
  setClientSettings: (settings: ClientSettings) => Promise<void>;
  getConnectionCatalog?: () => Promise<string | null>;
  /** Compare against the document read by this renderer; conflict requires reload and reapply. */
  setConnectionCatalog?: (
    catalog: string,
    expectedCatalog: string | null,
  ) => Promise<boolean | "conflict">;
  /** Null while the catalog is missing or readable. */
  getConnectionCatalogUnreadable?: () => Promise<DesktopConnectionCatalogUnreadable | null>;
  /** Removes the saved catalog. One this app cannot open is copied first, or kept. */
  clearConnectionCatalog?: () => Promise<void>;
  discoverSshHosts: () => Promise<readonly DesktopDiscoveredSshHost[]>;
  resolveSshHost: (alias: string) => Promise<DesktopSshEnvironmentTarget>;
  requestSnapShotPermissions?: (includeAccessibility: boolean) => Promise<void>;
  getSnapShotState?: () => Promise<DesktopSnapShotState>;
  setupSnapShot?: (action: DesktopSnapShotSetupAction) => Promise<void>;
  previewSnapShotConfig?: (
    request: DesktopCaptureConfigRequest,
  ) => Promise<DesktopCaptureConfigPreview | null>;
  applySnapShotConfig?: (previewId: string) => Promise<DesktopCaptureConfigApplied>;
  checkSnapShotShortcut?: (
    shortcut: SnapShotShortcut,
  ) => Promise<DesktopSnapShotShortcutAvailability>;
  setSnapShotShortcutSuppressed?: (suppressed: boolean) => Promise<void>;
  listPendingSnapShots?: () => Promise<readonly DesktopPendingSnapShot[]>;
  readSnapShot?: (id: string) => Promise<DesktopSnapShot>;
  setSnapShotAnimationDestination?: (
    destination: DesktopSnapShotAnimationDestination,
  ) => Promise<void>;
  dismissSnapShotAnimation?: (id: DesktopSnapShotId) => Promise<void>;
  acknowledgeSnapShot?: (id: string) => Promise<void>;
  supportsSshEnvironmentProgress?: true;
  supportsSshPreparationPhases?: true;
  ensureSshEnvironment: (
    target: DesktopSshEnvironmentTarget,
    options?: PenMembers.DesktopPenEnsureOptions & {
      issuePairingToken?: boolean;
      keyOnly?: boolean;
      preparedAttachmentId?: string;
      onHostAnswered?: () => void;
      onPreparationProgress?: (progress: DesktopSshPreparationProgress) => void;
      caller?: "saved-connection" | "provision";
      attemptContext?: DesktopSshAttemptContext;
    },
  ) => Promise<DesktopSshEnvironmentReadyOrPending>;
  getSshHostStatus: (target: DesktopSshEnvironmentTarget) => Promise<SshHostResult>;
  updateSshRuntime: (
    target: DesktopSshEnvironmentTarget,
    mode?: SshRuntimeUpdateMode,
  ) => Promise<SshHostResult>;
  disconnectSshEnvironment: (target: DesktopSshEnvironmentTarget) => Promise<void>;
  fetchSshEnvironmentDescriptor: (httpBaseUrl: string) => Promise<ExecutionEnvironmentDescriptor>;
  bootstrapSshBearerSession: (
    httpBaseUrl: string,
    credential: string,
  ) => Promise<AuthAccessTokenResult>;
  fetchSshSessionState: (httpBaseUrl: string, bearerToken: string) => Promise<AuthSessionState>;
  /** Decode with AuthWebSocketTicketResultJson; Redacted cannot cross the context bridge. */
  issueSshWebSocketTicket: (httpBaseUrl: string, bearerToken: string) => Promise<unknown>;
  onSshPasswordPrompt: (listener: (request: DesktopSshPasswordPromptRequest) => void) => () => void;
  /** Fires with a prompt's request id once it is answered, cancelled, expired or abandoned. */
  onSshPasswordPromptSettled: (listener: (requestId: string) => void) => () => void;
  resolveSshPasswordPrompt: (requestId: string, password: string | null) => Promise<void>;
  getServerExposureState: () => Promise<DesktopServerExposureState>;
  setServerExposureMode: (mode: DesktopServerExposureMode) => Promise<DesktopServerExposureState>;
  setTailscaleServeEnabled: (input: {
    readonly enabled: boolean;
    readonly port?: number;
  }) => Promise<DesktopServerExposureState>;
  getAdvertisedEndpoints: () => Promise<readonly AdvertisedEndpoint[]>;
  getWslState: () => Promise<DesktopWslState>;
  setWslBackendEnabled: (enabled: boolean) => Promise<DesktopWslState>;
  setWslDistro: (distro: string | null) => Promise<DesktopWslState>;
  setWslOnly: (enabled: boolean) => Promise<DesktopWslState>;
  pickFolder: (options?: PickFolderOptions) => Promise<string | null>;
  pickProjectFavicon?: (initialPath?: string) => Promise<string | null>;
  pickThemeFiles?: () => Promise<readonly PickedThemeFile[] | null>;
  setTheme: (theme: DesktopTheme) => Promise<void>;
  showContextMenu: ContextMenuShow;
  receiveProviderAuthCallback?: (authorizationUrl: string) => Promise<string>;
  cancelProviderAuthCallback?: (authorizationUrl: string) => Promise<void>;
  openExternal: (url: string) => Promise<boolean>;
  openSystemSettings?: (pane: SystemSettingsPane) => Promise<boolean>;
  checkSystemPermission?: (pane: SystemSettingsPane) => Promise<boolean>;
  restartCuaDriver?: () => Promise<void>;
  /** Restarts the local driver and proves its macOS grants from inside the driver. */
  verifyCuaDriver?: () => Promise<DesktopCuaVerification>;
  /** The grants of the app computer use runs as (the helper when shipped), without prompting. */
  checkCuaGrants?: () => Promise<DesktopCuaGrants>;
  /** Opens the pane plus a panel to drag that app into its list; false if it did not open. */
  openCuaPermissionGuide?: (pane: DesktopCuaPermissionPane) => Promise<boolean>;
  revealCuaGrantTarget?: () => Promise<void>;
  relaunchForCuaGrants?: () => Promise<void>;
  /** Older builds lack this; fall back to VS Code only. */
  probeRemoteEditors?: () => Promise<readonly EditorId[]>;
  pasteAsText?: () => Promise<void>;
  onMenuAction: (listener: (action: string) => void) => () => void;
  onSnapShotEvent?: (listener: (event: DesktopSnapShotEvent) => void) => () => void;
  /** Sleep and screen-lock wakeups. Optional: older desktop builds never emit them. */
  onSystemWake?: (listener: (event: DesktopSystemWakeEvent) => void) => () => void;
  /**
   * Quit-confirmation hint pushes. Optional: older desktop builds never emit
   * them.
   */
  onQuitShortcut?: (listener: (event: QuitShortcutHintEvent) => void) => () => void;
  getWindowFullscreenState: () => boolean;
  onWindowFullscreenStateChange: (listener: (fullscreen: boolean) => void) => () => void;
  /** App window zoom; older desktop shells omit this method. */
  getWindowZoomFactor?: () => number;
  getUpdateState: () => Promise<DesktopUpdateState>;
  setUpdateChannel: (channel: DesktopUpdateChannel) => Promise<DesktopUpdateState>;
  setUpdateInstallPolicy: (policy: DesktopUpdateInstallPolicy) => Promise<DesktopUpdateState>;
  checkForUpdate: () => Promise<DesktopUpdateCheckResult>;
  downloadUpdate: () => Promise<DesktopUpdateActionResult>;
  installUpdate: () => Promise<DesktopUpdateActionResult>;
  onUpdateState: (listener: (state: DesktopUpdateState) => void) => () => void;
  cliCommand?: {
    getState: () => Promise<DesktopCliCommandState>;
    install: () => Promise<DesktopCliCommandState>;
    uninstall: () => Promise<DesktopCliCommandState>;
  };
  webLinks?: {
    setReady: (ready: boolean) => Promise<void>;
    onOpen: (listener: (url: string) => void) => () => void;
  };
  appActivation?: {
    setReady: (ready: boolean) => Promise<void>;
    complete: (response: DesktopAppActivationResponse) => Promise<void>;
    onRequest: (listener: (request: DesktopAppActivationRequest) => void) => () => void;
  };
  preview?: DesktopPreviewBridge;
}

/** Renderer callback invoked by Electron with a fresh user gesture before display-media capture. */
export const DESKTOP_PREVIEW_RECORDING_CAPTURE_TRIGGER = "__goat2DesktopPreviewRecordingCapture";
export interface DesktopPreviewBridge extends AnnotationVoiceBridge, DesktopPreviewFindBridge {
  setForwardedShortcuts?: (shortcuts: ReadonlyArray<PreviewForwardedShortcut>) => Promise<void>;
  createTab: (tabId: string, defaults?: DesktopPreviewTabDefaults) => Promise<void>;
  closeTab: (tabId: string) => Promise<void>;
  reserveIdleTabClose: (tabId: string, guest: number, version: number) => Promise<string | null>;
  beginIdleTabCleanup: (tabId: string, id: string, version: number) => Promise<boolean>;
  requestIdleTabCloseCancel: (tabId: string, id: string, version: number) => Promise<void>;
  finishIdleTabClose: (tabId: string, id: string, version: number) => Promise<boolean>;
  cancelIdleTabClose: (tabId: string, id: string, version: number) => Promise<void>;
  registerWebview: (tabId: string, guestId: number, reportDraw?: boolean) => Promise<void>;
  navigate: (tabId: string, url: string) => Promise<void>;
  goBack: (tabId: string) => Promise<void>;
  goForward: (tabId: string) => Promise<void>;
  refresh: (tabId: string) => Promise<void>;
  /** Absent in desktop apps older than Stop; the web shows Stop only when it is here. */
  stopLoading?: (tabId: string) => Promise<void>;
  zoomIn: (tabId: string) => Promise<void>;
  zoomOut: (tabId: string) => Promise<void>;
  resetZoom: (tabId: string) => Promise<void>;
  setZoomFactor: (tabId: string, zoomFactor: number) => Promise<void>;
  hardReload: (tabId: string) => Promise<void>;
  setColorScheme: (tabId: string, colorScheme: DesktopPreviewColorScheme) => Promise<void>;
  setAudioMuted: (tabId: string, audioMuted: boolean) => Promise<void>;
  /** handedBack: the person gave the tab back. Left out when the app ends a takeover by itself. */
  setExplicitHumanTakeover?: (tabId: string, active: boolean, handedBack?: boolean) => Promise<void>;
  /** Tells the tab's server whether its webview is on screen. */
  setShown: (tabId: string, shown: boolean) => Promise<void>;
  setCaptureDrawn?: (tabId: string, webContentsId: number, drawn: boolean) => Promise<void>;
  openDevTools: (tabId: string) => Promise<void>;
  clearCookies: (environmentId: EnvironmentId, profileId?: string) => Promise<void>;
  clearCache: (environmentId: EnvironmentId, profileId?: string) => Promise<void>;
  getPreviewConfig: (
    environmentId: EnvironmentId,
    profileId?: string,
  ) => Promise<DesktopPreviewWebviewConfig>;
  listBrowserProfileOrigins: (
    environmentId: EnvironmentId,
    profileId: string,
  ) => Promise<ReadonlyArray<string>>;
  listBrowserImportSources: () => Promise<ReadonlyArray<BrowserImportSource>>;
  importBrowserCookies: (input: {
    readonly environmentId: EnvironmentId;
    readonly sourceId: BrowserImportSourceId;
    readonly sourceProfileDirectory: string;
    readonly targetProfileId: string;
    readonly origins?: ReadonlyArray<string>;
  }) => Promise<BrowserImportResult>;
  setAnnotationTheme: (theme: DesktopPreviewAnnotationTheme) => Promise<void>;
  setAnnotationSendEnabled: (tabId: string, enabled: boolean) => Promise<void>;
  /** Resolves with the annotation and attach/send intent, or null on cancellation. Rejects if activation fails. */
  pickElement: AnnotationVoicePick;
  cancelPickElement: (tabId: string) => Promise<void>;
  captureScreenshot: (
    tabId: string,
  ) => Promise<DesktopPreviewScreenshotArtifact | PreviewCaptureFailureEncoded>;
  revealArtifact: (path: string) => Promise<void>;
  copyArtifactToClipboard: (path: string) => Promise<void>;
  pictureInPicture: {
    open: (tabId: string) => Promise<void>;
    close: (tabId: string) => Promise<void>;
  };
  recording: {
    onInput: (listener: (event: DesktopPreviewRecordingInputEvent) => void) => () => void;
    startScreencast: (tabId: string) => Promise<void | PreviewCaptureFailureEncoded>;
    stopScreencast: (tabId: string) => Promise<void>;
    save: (
      tabId: string,
      mimeType: string,
      data: Uint8Array,
    ) => Promise<DesktopPreviewRecordingArtifact>;
    onFrame: (listener: (frame: DesktopPreviewRecordingFrame) => void) => () => void;
  };
  onStateChange: (listener: (tabId: string, state: DesktopPreviewTabState) => void) => () => void;
  onPointerEvent: (listener: (event: DesktopPreviewCursorEvent) => void) => () => void;
  onServerTabCapture: (listener: (event: DesktopPreviewCaptureEvent) => void) => () => void;
  onOpenLink: (listener: (event: DesktopPreviewOpenLinkEvent) => void) => () => void;
}

export interface LocalApi {
  dialogs: {
    pickFolder: (options?: PickFolderOptions) => Promise<string | null>;
    confirm: (message: string, options?: ConfirmDialogOptions) => Promise<boolean>;
  };
  shell: {
    openExternal: (url: string) => Promise<void>;
    openSystemSettings: (pane: SystemSettingsPane) => Promise<void>;
  };
  contextMenu: {
    show: ContextMenuShow;
    close: () => Promise<void>;
  };
  persistence: {
    getClientSettings: () => Promise<ClientSettings | null>;
    setClientSettings: (settings: ClientSettings) => Promise<void>;
  };
}
