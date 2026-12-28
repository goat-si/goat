// surfaces.ts declarations for the thread composer: uploads, the needs-you dock, run/stop banners, queued runs, the
// TipTap editor and its @ / # / $ / / triggers, prompt stash and composer state (re-exported by surfaces.types.ts).
import type { ReactNode, ComponentType } from "react";
import type { CuaLocale, ThreadComputerUseDockState } from "./surfaces.screens.types.ts";

export interface V1ComposerDraftChips { readonly pullRequestChips: ReadonlyArray<{ readonly tabId: string; readonly title: string; readonly url: string; readonly source: string; readonly isPullRequest?: boolean }>; readonly skillChips: ReadonlyArray<{ readonly name: string; readonly label: string; readonly source: string }> }
export type ComposerUploadItem = { id: string; type: "image" | "file"; name: string; mimeType: string; sizeBytes: number; previewUrl?: string; status: "uploading" | "ready" | "failed"; progress?: number; reason?: string; retryable?: boolean; snapShotContext?: import("./env.d.ts").DesktopSnapShotContext; pasteChipId?: string };
export type ComposerUploads = { available: boolean; add: (files: File[]) => void; addSnapShot?: (result: Extract<import("./env.d.ts").DesktopSnapShotCaptureResult, { readonly ok: true }>) => void; addPastedText?: (input: { readonly pasteChipId: string; readonly fileName: string; readonly text: string }) => string | null; remove: (id: string) => void; removeByPasteChipId?: (pasteChipId: string) => void; retry: (id: string) => void; clearSent: (sentAttachmentIds?: ReadonlyArray<string>, sentPasteChipIds?: ReadonlyArray<string>) => void; readyPasteChipIdsFor?: (sentAttachments: ReadonlyArray<import("@goat2/contracts-rs").ChatAttachmentInput>) => ReadonlySet<string>; items: ComposerUploadItem[]; attachments: import("@goat2/contracts-rs").ChatAttachmentInput[]; pending: boolean; hasFailed: boolean; sendInFlight?: boolean; beginSend?: () => (() => void) | null };
export declare function useComposerAttachmentUploads(input: { threadId: string | null; machine?: import("@goat2/contracts-rs").MachineRef | null | undefined; draftKey?: string | null | undefined; anyThread?: boolean }): ComposerUploads;

/** One open request as the dock reads it: a request.opened line (with its time). */
export type V1DockRequest = import("@goat2/contracts-rs").RequestOpened & { readonly at?: string };
/** What the dock sends back: resolve_request's outcome with answers / optionId. */
export type V1DockResolve = { readonly requestId: string } & (
  | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]> }
  | { readonly outcome: "answered"; readonly text: string }
  | { readonly outcome: "decided"; readonly optionId: string }
  | { readonly outcome: "resend" | "dropped" }
  | { readonly outcome: "accept" | "acceptForSession" | "acceptAlways" | "decline" | "cancel" }
);
/**
 * The needs-you dock (lane F, structure/70): GOAT 2's open requests in the composer's top drawer with v1's panels
 * (ComposerPendingApprovalPanel / Actions, ComposerPendingUserInputPanel, ComposerPrimaryActions). Render drawer inside
 * the composer frame and the returned element inside a V1Boundary.
 */
export declare function useV1RequestDock(input: {
  readonly threadId: string | null;
  /** Target machine for remote thread commands (answer_secret_request, handoff_take_over, stop_thread). */
  readonly machine?: import("@goat2/contracts-rs").MachineRef;
  /** Where typed answers are kept across a remount (P1-04.1); the thread id when absent. */
  readonly draftScope?: string | null;
  /** The draft store key that keeps them beyond this page as well (keptDocks.ts); absent: this page only. */
  readonly keptDraftKey?: string | null;
  /** The composer draft store key of the person's message, whose quote stays with it. */
  readonly messageDraftKey?: string | null;
  readonly openRequests: ReadonlyArray<V1DockRequest>;
  readonly requestItems: Readonly<Record<string, import("@goat2/contracts-rs").TurnItem>>;
  readonly resolve: (body: V1DockResolve) => Promise<string | null>;
  readonly draft: string;
  readonly setDraft: (text: string) => void;
  /** No answers can go out (the host is not connected). */
  readonly disabled?: boolean;
  /** The composer holds something else for now (a queued message being edited): the dock leaves the text alone. */
  readonly suspended?: boolean;
  /** The host takes a typed answer to a durable decision (host_status decisionFreeText): decisions take one too. */
  readonly decisionFreeText?: boolean;
  /** Display name of the bot requesting computer use (defaults to "GOAT"). */
  readonly botName?: string;
  /** Opens Settings > Computer use directly from the permission-needed dock card. */
  readonly onOpenComputerUseSettings?: () => void;
  /** Optional locale override for Computer Use dock copy. */
  readonly locale?: CuaLocale;
  /** List every open request in place of the pager; an arrival is marked and never takes the composer. */
  readonly pendingList?: boolean;
  /** Optional Code Mode (`goat_run`) approval context panel rendered beneath the active approval row. */
  readonly renderCodeCellApproval?: (meta: import("@goat2/contracts-rs").CodeCellApprovalMeta) => import("react").ReactNode;
}): {
  readonly active: "approval" | "question" | null;
  readonly drawer: import("react").ReactNode;
  /** The polite region that names an arrival (pendingList); render it outside the drawer, always. */
  readonly arrival: import("react").ReactNode;
  readonly placeholder: string | null;
  readonly inputDisabled: boolean;
  readonly primary: import("react").ReactNode;
  /** The composer input changed (while a question is active, its typed answer). */
  readonly onInput: (text: string) => void;
  readonly submit: (text?: string) => Promise<boolean>;
  /** Some open request's item is not loaded (it is in an older page). */
  readonly missingItems: boolean;
  readonly error: string | null;
  /** Active Computer Use dock status derived from open permission / pause / approval requests. */
  readonly cuaState: ThreadComputerUseDockState;
  /** Resolves an active "Paused, you used the screen" prompt with accept (when one is open). */
  readonly resumeComputerUsePause?: () => void;
  readonly activeRequestId: string | null;
};

/** Thread context payload dropped onto V1ThreadComposer via pointer drag or HTML5 drag-and-drop (W5-S3). */
export interface V1DroppedThreadContextRef {
  readonly threadId: string;
  readonly title?: string | undefined;
  readonly environmentId?: string | undefined;
}

/**
 * The unified two-row composer from v1 (docs/DECISIONS.md 3ac19063e90; lane F, gap G5 / G24): v1 ChatComposer's
 * two-row frame, 1-line auto-growing editor body, and footer with v1's attach button (P5-U2 S24) and optional runtime
 * mode control (hidden in variant="bot"); the GOAT 2 model + effort control and the send/dock action are passed in.
 */
export declare const V1ThreadComposer: ComponentType<{
  readonly variant?: "thread" | "bot" | undefined;
  readonly input: ReactNode;
  readonly picker: ReactNode;
  readonly send: ReactNode;
  readonly onShortcutStop?: (() => void) | undefined;
  readonly banner?: ReactNode;
  readonly bannerDock?: ReactNode;
  readonly statusStrip?: ReactNode;
  readonly drawer?: ReactNode;
  readonly stashBadge?: ReactNode;
  readonly stashMenu?: ReactNode;
  readonly triggerMenu?: ReactNode;
  readonly footerExtra?: ReactNode;
  /** Real after-stop microphone dictation, inserted into this composer's editor. */
  readonly voice?: {
    readonly scopeKey: string;
    readonly disabled?: boolean | undefined;
    readonly onTranscript: (text: string) => void;
  } | undefined;
  /** The thread's runtime mode (card.engine.runtimeMode), or the new thread's. Optional/hidden in variant="bot". */
  readonly interactionMode?: "default" | "plan" | undefined;
  readonly showInteractionModeToggle?: boolean | undefined;
  readonly onToggleInteractionMode?: (() => void) | undefined;
  readonly runtimeMode?: string | undefined;
  /** null: the control is shown but disabled. Optional/hidden in variant="bot". */
  readonly onRuntimeModeChange?: ((mode: import("@goat2/contracts-rs").RuntimeModeKnown) => void) | null | undefined;
  readonly supportedRuntimeModes?: ReadonlyArray<import("@goat2/contracts-rs").RuntimeModeKnown> | undefined;
  readonly providerDriver?: string | null | undefined;
  readonly providerInstanceId?: string | null | undefined;
  readonly providerUsage?: {
    readonly state: "unknown" | "unavailable" | "value";
    readonly stale: boolean;
    readonly checkedAt: string | null;
    readonly label: string | null;
    readonly kind: import("@goat2/contracts-rs").UsageWindowKind | null;
    readonly remainingPercent: number | null;
    readonly low: boolean;
    readonly exhausted: boolean | null;
    readonly resetsAt: string | null;
  } | null | undefined;
  readonly onSwitchModel?: (() => void) | undefined;
  readonly attachments?: ComposerUploads | null | undefined;
  readonly showAttach?: boolean | undefined;
  readonly editorRef?: { readonly current: V1ComposerEditorHandle | null } | undefined;
  /** Pinned skills this thread offers; drawn while `editorRef` takes them. */
  readonly pinnedSkills?: ReadonlyArray<import("./composer/pinnedSkills.ts").PinnedSkill> | undefined;
  readonly folderDropRemote?: boolean | undefined;
  readonly workspaceCwd?: string | null | undefined;
  /** W5-S3: Target identity key for v1 pointer-based thread context drag-and-drop. */
  readonly dropTargetKey?: string | undefined;
  /** W5-S3: Called when one or more threads are dropped onto the composer surface. */
  readonly onDropThreadContext?: ((refs: ReadonlyArray<V1DroppedThreadContextRef>) => void) | null | undefined;
  /** The new thread's toolbar under the composer (v1 context strip). */
  readonly contextStrip?: ReactNode;
}>;

/** Attached GOAT 1 ComposerBannerStack + ThreadActivityBanners + ComposerTasksBadge for desktop thread composers. */
export interface V1ComposerRunStopBannerInput {
  readonly state: "stopping" | "unresponsive";
  readonly runId: string;
  readonly requestedAt: string;
  readonly background: boolean;
  readonly cloud: boolean;
  readonly forceStopSupported: boolean;
}

export declare const V1ThreadComposerBannerStack: ComponentType<{
  readonly threadId: string;
  readonly card: import("@goat2/contracts-rs").ThreadCard;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly lines: ReadonlyArray<import("@goat2/contracts-rs").LogLine>;
  readonly runningItems: Readonly<Record<string, import("@goat2/contracts-rs").TurnItem>>;
  readonly agents: ReadonlyArray<import("./agents/model.ts").AgentEntry>;
  readonly isRunning: boolean;
  readonly fenced: boolean;
  readonly parentAwaitingUser: boolean;
  readonly hasBlockingTopDrawer: boolean;
  readonly composerHasContent: boolean;
  readonly runStop?: V1ComposerRunStopBannerInput | null;
  readonly providerDriver?: string | { readonly acpRegistry: { readonly agentId: string } } | null | undefined;
  readonly activeRunId?: string | null | undefined;
  readonly providers?: ReadonlyArray<Pick<import("@goat2/contracts-rs").ServerProviderEntry, "instanceId" | "driver">> | null | undefined;
  readonly forceStopping?: boolean;
  readonly onForceStop?: () => void;
  readonly onStopHeldTurn?: () => void;
  readonly stoppingBackgroundWork: boolean;
  readonly currentCheckoutBranch: string | null;
  readonly restoringBranch: boolean;
  readonly onOpenThread: (threadId: string) => void;
  readonly onStopBackgroundWork: () => Promise<void>;
  readonly goalControlPending?: boolean;
  readonly onGoalControl?: (action: import("@goat2/contracts-rs").GoalControlAction, failureMessage: string) => Promise<void>;
  readonly onSendGoalCommand?: (text: string, failureMessage: string) => Promise<void>;
  readonly onRestoreBranch: (branch: string) => void;
  /** The host gave up on the model (card.providerWait exhausted): send the run's messages again (retry_thread). */
  readonly onRetryProviderWait?: (runId: string) => void;
  readonly usageLimit?: import("@goat2/client").UsageLimitRecovery | null;
  readonly onRetryUsageLimit?: (runId: string | null) => Promise<string | null>;
  readonly onDismissUsageLimit?: (requestId: string | null) => Promise<string | null>;
  /** Opens the composer's model picker. */
  readonly onChangeModel?: () => void;
  readonly attachedAbove?: ReactNode;
  readonly hideBackgroundWorkBanner?: boolean | undefined;
  readonly hideCodexHooksBanner?: boolean | undefined;
}>;

/** Attached GOAT 1 QueuedRunsControl surface docked above the composer seam via ComposerBanner.Attachment/Root. */
export declare const V1QueuedMessagesBanner: ComponentType<{
  readonly queued: readonly import("@goat2/contracts-rs").QueuedInput[];
  readonly threadId: string;
  readonly running: boolean;
  readonly canPromoteToSteer?: boolean | undefined;
  readonly machine?: import("@goat2/contracts-rs").MachineRef | undefined;
  readonly run: (
    command: Parameters<import("./host/client.ts").HostClient["command"]>[0],
  ) => Promise<Awaited<ReturnType<import("./host/client.ts").HostClient["command"]>>>;
  readonly edit: (item: import("@goat2/contracts-rs").QueuedInput) => void;
  readonly displayText?: ((text: string) => ReactNode) | undefined;
  readonly editingInputId?: string | null | undefined;
  readonly onCancelEdit?: (() => void) | undefined;
  readonly expanded?: boolean | undefined;
  readonly onExpandedChange?: ((expanded: boolean) => void) | undefined;
  readonly remoteLockedReason?: string | null | undefined;
  readonly queueHeld?: boolean | undefined;
  readonly queueRevision?: number | undefined;
}>;

/** Collects active direct same-machine child thread targets for stopping pending background subagents. */
export declare function deriveStopAgentsTargetsForChildren(
  parentThreadId: string,
  cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>,
  parentScope?: import("@goat2/contracts-rs").ThreadCard | { readonly nodeId: string } | null,
): ReadonlyArray<import("@goat2/contracts-rs").StopAgentTarget>;

/** Whether provider work an idle turn left running holds the turn open (GOAT 1 backgroundWorkHoldsCompletion over the
 * background-work banner's tasks). The turn stays parked at idle: the banner shows the work, the timeline no live row. */
export declare function pendingBackgroundWorkHoldsTurn(input: {
  readonly parentThreadId: string;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly parentCard?: import("@goat2/contracts-rs").ThreadCard | null | undefined;
  readonly agents?: ReadonlyArray<import("./agents/model.ts").AgentEntry>;
  readonly runningItems?: Readonly<Record<string, import("@goat2/contracts-rs").TurnItem>> | null;
  readonly isParentRunning: boolean;
  readonly fenced: boolean;
  /** This machine's node id (a task another machine delegated never holds a same-id thread here). */
  readonly localNodeId?: string | null | undefined;
}): boolean;

/** Stops pending local direct children via `stop_agents` and pending remote children directly via `stop_thread` with `machine`. */
export declare function stopParentBackgroundWork(input: {
  readonly parentCard: import("@goat2/contracts-rs").ThreadCard;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly localNodeId?: string | null | undefined;
  readonly run: (
    frame:
      | { readonly type: "stop_agents"; readonly threadId: string; readonly targets: import("@goat2/contracts-rs").StopAgentTarget[]; readonly machine?: import("@goat2/contracts-rs").MachineRef }
      | { readonly type: "stop_thread"; readonly threadId: string; readonly machine?: import("@goat2/contracts-rs").MachineRef },
  ) => Promise<unknown>;
}): Promise<void>;

/** The run a thread's card says is active, when the card has folded at least as far as the newest loaded log line. */
export declare function cardActiveRun(
  card:
    | Pick<import("@goat2/contracts-rs").ThreadCard, "status" | "activeRunId" | "activeRunStartedAt" | "appliedSeq" | "fenced">
    | null
    | undefined,
  lines: ReadonlyArray<{ readonly seq: number }>,
): { readonly runId: string | null; readonly startedAt: string | null } | null;

/** Builds a readable inline `composer-thread` chip insertion (`[Thread: <title>](thread:<id>)` or `thread:<host>:<id>`, W5-S3). */
export declare function createV1ThreadChipInsertion(
  threadId: string,
  title: string,
  machineOrHost?: import("@goat2/contracts-rs").MachineRef | string | null,
): V1ComposerChipInsertion;

/** Expands composer capability markdown chips into GOAT 1 `<goat_context version="1">` payloads. */
export declare function expandV1CapabilityChipsForSend(text: string): string;

/** Collapses projected capability payloads back into editable composer capability markdown chips. */
export declare function collapseV1CapabilityContextForDraft(text: string): string;

/** Collapsed pasted-text `.txt` chip stored alongside a composer draft (W5-S1). */
export interface V1LargePasteChip {
  readonly id: string;
  readonly text: string;
  readonly byteLength: number;
  readonly lineCount: number;
  readonly createdAt: string;
  readonly label: string;
  readonly fileName: string;
  readonly preview: string;
  readonly estimatedTokens: number;
  readonly contentHash: string;
  readonly canInlineUnwrap: boolean;
}

/** Persistent stashed prompt entry (W5-S1). */
export interface V1PromptStashEntry {
  readonly id: string;
  readonly createdAt: string;
  readonly prompt: string;
  readonly largePastes: ReadonlyArray<V1LargePasteChip>;
}

/** Trigger kinds detected in the composer (@/#/$//, W5-S2). */
export type V1ComposerTriggerKind = "path" | "pull-request" | "slash-command" | "skill";

/** Trigger match anchored in the TipTap editor document (W5-S2). */
export interface V1ComposerTriggerMatch {
  readonly kind: V1ComposerTriggerKind;
  readonly query: string;
  readonly rangeStart: number;
  readonly rangeEnd: number;
  readonly pmFrom: number;
  readonly pmTo: number;
  readonly hasTrailingSpace: boolean;
}

/** Trigger lifecycle event emitted by V1ComposerEditor (W5-S2). */
export interface V1ComposerTriggerEditorEvent {
  readonly type: "edit" | "caret" | "reset";
  readonly trigger: V1ComposerTriggerMatch | null;
}

/** Inline chip payload accepted by V1ComposerEditorHandle.replaceTriggerWithChip (W5-S2). */
export type V1ComposerChipInsertion =
  | { readonly type: "composer-mention"; readonly attrs: { readonly path: string; readonly pathKind: "file" | "directory"; readonly label: string; readonly source: string } }
  | { readonly type: "composer-skill"; readonly attrs: { readonly name: string; readonly label: string; readonly source: string } }
  | { readonly type: "composer-model"; readonly attrs: { readonly instanceId: string; readonly model: string; readonly label: string; readonly source: string } }
  | { readonly type: "composer-tab"; readonly attrs: { readonly tabId: string; readonly title: string; readonly url: string; readonly source: string; readonly isPullRequest?: boolean; readonly mentionId?: string } }
  | { readonly type: "composer-thread"; readonly attrs: { readonly threadId: string; readonly host?: string | undefined; readonly machineName?: string | undefined; readonly title: string; readonly source: string } }
  | { readonly type: "composer-bot"; readonly attrs: { readonly botId: string; readonly threadId: string; readonly name: string; readonly source: string } }
  | { readonly type: "composer-app"; readonly attrs: { readonly bundleId: string; readonly name: string; readonly bundlePath?: string | undefined; readonly iconUrl?: string | undefined; readonly windowId: string; readonly windowTitle: string; readonly label: string; readonly source: string } }
  | { readonly type: "composer-capability"; readonly attrs: { readonly capability: "browser" | "computer-use" | "phone"; readonly contextId: "capability_browser" | "capability_computer-use" | "capability_phone"; readonly label: "Browser" | "Computer" | "Phone"; readonly source: string } };

/** 7-source unified composer skill catalog classification (G37 + D-2026-12-01-Q). */
export type V1ComposerSkillSourceKind =
  | "workspace"
  | "goat"
  | "antigravity"
  | "codex"
  | "claude"
  | "agents"
  | "builtIn";

/** 8-kind provider skill source classification (matches GOAT 1 ProviderSkillSourceKind). */
export type V1ProviderSkillSourceKind =
  | "builtin"
  | "goat"
  | "app"
  | "repo"
  | "project"
  | "personal"
  | "system"
  | "other";

/** Provider-discovered skill entry (structurally matches GOAT 1 ServerProviderSkill). */
export interface V1ProviderSkill {
  readonly name: string;
  readonly description?: string | undefined;
  readonly path: string;
  readonly scope?: string | undefined;
  readonly enabled: boolean;
  readonly displayName?: string | undefined;
  readonly shortDescription?: string | undefined;
  readonly userInvocationOnly?: boolean | undefined;
  readonly userInvocable?: boolean | undefined;
  readonly source?: import("@goat2/contracts-rs").SkillSource | undefined;
  readonly harnessId?: string | undefined;
  readonly alsoIn?: ReadonlyArray<import("@goat2/contracts-rs").SkillSource> | undefined;
  readonly alsoInHarnesses?: ReadonlyArray<string> | undefined;
  readonly pluginName?: string | undefined;
  readonly aliases?: ReadonlyArray<string> | undefined;
}

/** Provider-discovered slash command entry (structurally matches GOAT 1 ServerProviderSlashCommand). */
export interface V1ProviderSlashCommand {
  readonly name: string;
  readonly description?: string | undefined;
  readonly input?: { readonly hint: string } | undefined;
}

/** Suggestion item rendered by V1ComposerTriggerMenu (W5-S2 + Web-S2/S3 + G37). */
export type V1ComposerTriggerItem =
  | { readonly id: "capability_browser" | "capability_computer-use" | "capability_phone"; readonly kind: "capability"; readonly category: "Capabilities" | "Recent"; readonly capability: "browser" | "computer-use" | "phone"; readonly label: "Browser" | "Computer" | "Phone"; readonly description: string }
  | { readonly id: string; readonly kind: "path"; readonly category: "Files & folders" | "Recent"; readonly path: string; readonly pathKind: "file" | "directory"; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "tab"; readonly category: "Open tabs" | "Recent"; readonly tabId: string; readonly title: string; readonly url: string; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "bot"; readonly category: "Bots" | "Recent"; readonly botId: string; readonly threadId: string; readonly main: boolean; readonly face: import("@goat2/contracts-rs").BotFace; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "thread"; readonly category: "Threads" | "Recent"; readonly threadId: string; readonly title: string; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "model"; readonly category: "Models" | "Recent"; readonly instanceId: string; readonly model: string; readonly driver: string; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "app"; readonly category: "Apps" | "Recent"; readonly bundleId: string; readonly name: string; readonly bundlePath?: string | undefined; readonly iconUrl?: string | undefined; readonly localizedName?: string | undefined; readonly running: boolean; readonly frontmostBeforeGoat?: boolean | undefined; readonly alwaysAllowed?: boolean | undefined; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "window"; readonly category: "Apps" | "Windows"; readonly bundleId: string; readonly appName: string; readonly bundlePath?: string | undefined; readonly iconUrl?: string | undefined; readonly windowId: string; readonly windowTitle: string; readonly nested: boolean; readonly running: boolean; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "category"; readonly category: "Categories"; readonly prefix: "@skill:" | "@app:" | "@file:" | "@thread:" | "@tab:"; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "cua-notice"; readonly category: "Apps"; readonly reason: string; readonly settingsAction?: string | undefined; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "skill"; readonly category: string; readonly name: string; readonly displayName: string; readonly sourceKind: V1ProviderSkillSourceKind; readonly catalogSource?: V1ComposerSkillSourceKind | undefined; readonly harnessId?: string | undefined; readonly alsoIn?: ReadonlyArray<string> | undefined; readonly zone?: "available" | "other" | undefined; readonly pluginName?: string | undefined; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "skill-harness-group"; readonly category: "Other harnesses"; readonly harness: string; readonly count: number; readonly expanded: boolean; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "slash-command"; readonly category: "Commands"; readonly command: "side" | "model" | "fork" | "clear" | "status" | "plan" | "default" | "board" | "secret"; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "provider-slash-command"; readonly category: "Commands"; readonly command: V1ProviderSlashCommand; readonly provider: string; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "issue"; readonly category: "Issues"; readonly number: number; readonly title: string; readonly url: string; readonly state: "open" | "closed"; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "pull-request"; readonly category: "Pull requests"; readonly number: number; readonly title: string; readonly url: string; readonly state?: "open" | "draft" | "merged" | "closed"; readonly label: string; readonly description: string };

/** Imperative handle exposed by V1ComposerEditor (TipTap rich composer core, W5-S1/W5-S2/W5-S3). */
export interface V1ComposerEditorHandle {
  readonly focus: () => void;
  readonly focusAtEnd: () => void;
  readonly insertText: (text: string) => void;
  readonly insertTextAtCursor: (text: string) => void;
  readonly insertChips: (chips: ReadonlyArray<V1ComposerChipInsertion>) => void;
  readonly getValue: () => string;
  readonly getContextRecords: () => import("@goat2/contracts-rs").ComposerContextRecord[];
  readonly setValue: (markdown: string, options?: { readonly focus?: "start" | "end" | false }) => void;
  readonly isCaretAtVisualEdge: (edge: "start" | "end") => boolean;
  readonly replaceTriggerWithChip: (trigger: V1ComposerTriggerMatch, chip: V1ComposerChipInsertion) => void;
  readonly replaceTriggerWithText: (trigger: V1ComposerTriggerMatch, text: string, options?: { readonly appendSpace?: boolean; readonly keepTriggerOpen?: boolean }) => void;
  readonly clearTrigger: (trigger: V1ComposerTriggerMatch) => void;
  readonly openAddSecret?: () => void;
}

export declare function addComposerFolders(input: { readonly folders: ReadonlyArray<File>; readonly editor: V1ComposerEditorHandle | null | undefined; readonly remote?: boolean | undefined }): void;
export declare function notifyFileAttachmentsUnavailable(reason?: string | null): void;

/** TipTap rich composer editor component (W5-S1/W5-S2/W5-S3). */
export declare const V1ComposerEditor: import("react").ForwardRefExoticComponent<
  {
    readonly value: string;
    readonly placeholder: string;
    readonly suggestion?: { readonly text: string; readonly onDismiss: () => void } | null | undefined;
    readonly ariaLabel?: string;
    readonly title?: string | undefined;
    readonly disabled?: boolean;
    readonly isRunning?: boolean;
    readonly enableInlineChips?: boolean;
    readonly largePastes?: ReadonlyArray<V1LargePasteChip>;
    readonly pasteUploadItems?: ReadonlyArray<ComposerUploadItem> | undefined;
    readonly onRetryPasteUpload?: ((uploadId: string) => void) | undefined;
    readonly pasteUploadsAvailable?: boolean | undefined;
    readonly onReplaceLargePaste?: ((id: string, next: V1LargePasteChip) => boolean) | undefined;
    readonly contextRecords?: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>;
    readonly className?: string;
    readonly onChange: (nextValue: string) => void;
    readonly draftIdentity?: string | null | undefined;
    readonly draftChips?: V1ComposerDraftChips | undefined;
    readonly onDraftChipsChange?: ((chips: V1ComposerDraftChips) => void) | undefined;
    readonly onContextRecordsChange?: (records: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>) => void;
    readonly onSubmit: (options?: { readonly alternateModifier?: boolean }) => void;
    readonly onHistoryNavigate?: (direction: "backward" | "forward") => boolean;
    readonly onStash?: () => boolean;
    readonly onLargePaste?: (pastedText: string) => void;
    readonly onRemoveLargePaste?: (id: string) => void;
    readonly onExpandLargePaste?: (id: string) => void;
    readonly onPasteFiles?: (files: ReadonlyArray<File>) => void;
    readonly onPasteFolders?: ((folders: ReadonlyArray<File>) => void) | undefined;
    readonly onTriggerEvent?: (event: V1ComposerTriggerEditorEvent) => void;
    readonly onEditorKeyDown?: (event: KeyboardEvent) => boolean;
    readonly onBackspaceAtStart?: (() => boolean) | undefined;
  } & import("react").RefAttributes<V1ComposerEditorHandle>
>;

/** Floating composer trigger popover (@ / # / $ / /, W5-S2). */
export declare const V1ComposerTriggerMenu: ComponentType<{
  readonly open: boolean;
  readonly triggerKind: V1ComposerTriggerKind | null;
  readonly issueSearchAvailable?: boolean;
  readonly items: ReadonlyArray<V1ComposerTriggerItem>;
  readonly highlightedIndex: number;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly errorText?: string | undefined;
  readonly onRetrySearch?: (() => void) | undefined;
  readonly onHighlightIndex: (index: number) => void;
  readonly onSelect: (item: V1ComposerTriggerItem) => void;
  readonly onDismiss: () => void;
  readonly anchorElement?: HTMLElement | null;
}>;

/** Unified composer trigger orchestration hook (@ / # / $ / /, W5-S2 + Web-S2/S3). */
export declare function useV1ComposerTriggers(input: {
  readonly cwd: string | null;
  readonly pullRequestCwd?: string | null;
  readonly remoteThread?: boolean;
  readonly pullRequestScope?:
    | { readonly kind: "local"; readonly cwd: string }
    | {
        readonly kind: "remote";
        readonly machine: string;
        readonly cwd: string | null;
        readonly machineRef?: import("@goat2/contracts-rs").MachineRef;
      }
    | { readonly kind: "none" };
  readonly threadId: string | null;
  readonly providers?: ReadonlyArray<import("@goat2/contracts-rs").ServerProviderEntry> | null;
  readonly sideChatAvailable: boolean;
  readonly canFork: boolean;
  readonly canClear?: boolean | undefined;
  /** /board: the thread has a board panel to open (host serves boards, thread on this machine). */
  readonly boardAvailable?: boolean | undefined;
  readonly interactionModeEnabled?: boolean | undefined;
  readonly onInteractionModeChange?: ((mode: "default" | "plan") => void) | undefined;
  readonly suspended?: boolean;
  readonly modelCommandOnly?: boolean;
  readonly editorRef: { readonly current: V1ComposerEditorHandle | null };
  readonly onOpenModelPicker?: () => void;
  readonly onForkThread?: () => void;
  readonly onClearSession?: () => void;
  readonly onOpenBoard?: () => void;
  readonly onAddressBot?: ((bot: { readonly botId: string; readonly name: string }) => void) | undefined;
  readonly onOpenComputerUseSettings?: (settingsAction?: string) => void;
  readonly onOpenStatusSheet?: (snapshot: {
    readonly providerModel: string;
    readonly machine: string;
    readonly workspace: string;
    readonly contextUsage: string;
  }) => void;
  readonly providerDriver?: string | null;
  readonly providerSkills?: ReadonlyArray<V1ProviderSkill> | null;
  readonly providerSlashCommands?: ReadonlyArray<V1ProviderSlashCommand> | null;
  readonly compactSlashCommandAvailable?: boolean;
  readonly deliveredBuiltInSkills?: ReadonlyArray<string> | null;
}): {
  readonly open: boolean;
  readonly issueSearchAvailable: boolean;
  readonly trigger: V1ComposerTriggerMatch | null;
  readonly items: ReadonlyArray<V1ComposerTriggerItem>;
  readonly highlightedIndex: number;
  readonly setHighlightedIndex: (index: number) => void;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly errorText?: string | undefined;
  readonly onRetrySearch?: (() => void) | undefined;
  readonly pinnedSkills: ReadonlyArray<import("./composer/pinnedSkills.ts").PinnedSkill>;
  readonly onTriggerEvent: (event: V1ComposerTriggerEditorEvent) => void;
  readonly onEditorKeyDown: (event: KeyboardEvent) => boolean;
  readonly selectItem: (item: V1ComposerTriggerItem) => void;
  readonly dismiss: () => void;
};

export declare function useV1ProviderCommands(entry: import("@goat2/contracts-rs").ServerProviderEntry | undefined, cwd: string | null): {
  readonly commands: ReadonlyArray<V1ProviderSlashCommand>;
  readonly skills: ReadonlyArray<V1ProviderSkill>;
  readonly refresh: () => void;
};

/** Prompt Stash badge, drawer menu, and footer stash button (W5-S1). */
export declare const V1ComposerStashBadge: ComponentType<{
  readonly count: number;
  readonly menuOpen: boolean;
  readonly onToggleMenu: () => void;
}>;
export declare const V1ComposerStashMenu: ComponentType<{
  readonly entries: ReadonlyArray<V1PromptStashEntry>;
  readonly shortcutLabel: string;
  readonly onRestore: (entry: V1PromptStashEntry) => void;
  readonly onDelete: (entry: V1PromptStashEntry) => void;
  readonly onClose: () => void;
}>;

/** Unified thread composer state hook (draft persistence, large pastes, ArrowUp/Down history, Prompt Stash; W5-S1). */
export declare function useV1ThreadComposerState(input: {
  readonly threadId: string | null;
  readonly draftKey?: string | null;
  readonly chatKey?: string | null;
  readonly timelinePrompts?: ReadonlyArray<string>;
  readonly editorRef: { readonly current: V1ComposerEditorHandle | null };
  readonly suspended?: boolean;
  readonly botTargets?: boolean | undefined;
  readonly onPasteUpload?: ((chip: V1LargePasteChip) => void) | undefined;
  readonly onReleasePasteUpload?: ((chipId: string) => void) | undefined;
  readonly pasteUploadsAvailable?: boolean | undefined;
  readonly pasteUploadChipIds?: ReadonlyArray<string> | undefined;
  readonly pasteUploadsHeld?: boolean | undefined;
}): {
  readonly draftKey: string;
  readonly draft: string;
  readonly setDraft: (update: string | ((current: string) => string)) => void;
  readonly largePastes: ReadonlyArray<V1LargePasteChip>;
  readonly setLargePastes: (next: ReadonlyArray<V1LargePasteChip>) => void;
  readonly contextRecords: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>;
  readonly draftChips?: V1ComposerDraftChips | undefined;
  readonly setDraftChips: (chips: V1ComposerDraftChips) => void;
  readonly setContextRecords: (next: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>) => void;
  readonly botTarget: { readonly botId: string; readonly name: string } | null;
  readonly setBotTarget: (target: { readonly botId: string; readonly name: string } | null) => void;
  readonly quotedMessage: import("@goat2/contracts-rs").QuotedMessage | null;
  readonly setQuotedMessage: (quote: import("@goat2/contracts-rs").QuotedMessage | null) => void;
  readonly hasContent: boolean;
  readonly handleLargePaste: (pastedText: string) => void;
  readonly removeLargePaste: (chipId: string) => void;
  readonly expandLargePaste: (chipId: string) => void;
  readonly replaceLargePaste: (chipId: string, next: V1LargePasteChip) => boolean;
  readonly buildSubmitPayload: (
    textOverride?: string,
    uploadedPasteChipIds?: ReadonlySet<string>,
  ) => string;
  readonly snapshotForSend: () => {
    readonly text: string;
    readonly largePastes: ReadonlyArray<V1LargePasteChip>;
    readonly contextRecords: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>;
    readonly botTarget: { readonly botId: string; readonly name: string } | null;
    readonly quotedMessage: import("@goat2/contracts-rs").QuotedMessage | null;
  };
  readonly restoreAfterFailedSend: (snapshot: {
    readonly text: string;
    readonly largePastes: ReadonlyArray<V1LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>;
    readonly quotedMessage?: import("@goat2/contracts-rs").QuotedMessage | null;
  }) => void;
  readonly clearAfterSend: (sentText: string, sentPastes?: ReadonlyArray<V1LargePasteChip>, sentQuote?: import("@goat2/contracts-rs").QuotedMessage | null) => void;
  readonly recordSent: (prompt: string, createdThreadKey?: string, keepInHistory?: boolean) => void;
  readonly navigateHistory: (direction: "backward" | "forward") => boolean;
  readonly stashEntries: ReadonlyArray<V1PromptStashEntry>;
  readonly stashMenuOpen: boolean;
  readonly setStashMenuOpen: (open: boolean | ((prev: boolean) => boolean)) => void;
  readonly stashShortcutLabel: string;
  readonly stashCurrentDraft: () => boolean;
  readonly restoreStashEntry: (entry: V1PromptStashEntry) => void;
  readonly deleteStashEntry: (entry: V1PromptStashEntry) => void;
};
