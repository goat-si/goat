import { savedViewsJsonValue } from "./savedViewsJson";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Semaphore from "effect/Semaphore";
import { PullRequestSavedViewIdentity } from "@goat2/client-runtime/pull-request-saved-views";
import {
  PULL_REQUEST_SAVED_VIEWS_MAX_COUNT,
  PULL_REQUEST_VIEW_FIELD_MAX_LENGTH,
} from "@goat2/client/pull-request-saved-views";
import {
  ChannelBotRef,
  EnvironmentId,
  PullRequestInvolvement,
  PullRequestListFilters,
  PullRequestListState,
  type ProviderInstanceId,
  PullRequestMergeMethod,
  type SidebarProjectGroupingMode,
} from "@goat2/contracts";
import { ToolCallVisibility } from "@goat2/contracts/settings";
import type { ComposerEnterBehavior } from "../lib/composerEnterBehavior";
import type { FollowUpBehavior } from "../lib/followUpBehavior";
import { isMicrophoneKind, type MicrophoneEntry } from "../lib/microphonePriority";
import { normalizeThemeId } from "@goat2/shared/themePalettes";
import { MOBILE_THEME_IDS, type MobileThemeId, type MobileThemeMode } from "../lib/mobileTheme";
import * as MobileDatabase from "./mobile-database";
import * as MobileSecureStorage from "./mobile-secure-storage";
import { MobileStorageDecodeError, MobileStorageEncodeError } from "./mobile-storage";
import { writeBootPreferencesMirrorAsync } from "./boot-preferences-cache";

const PREFERENCES_KEY = "goat.preferences";
const PREFERENCES_FALLBACK_KEY = "goat.preferences.fallback";
const isChannelBotRef = Schema.is(ChannelBotRef);

export const PullRequestListControls = Schema.Struct({
  state: PullRequestListState,
  involvement: PullRequestInvolvement,
  filters: PullRequestListFilters,
  projectId: Schema.optional(Schema.String),
  projectEnvironmentId: Schema.optional(Schema.String),
  includeUpstream: Schema.optional(Schema.Boolean),
  sort: Schema.Literals(["updated", "created", "oldest"]),
});
export type PullRequestListControls = typeof PullRequestListControls.Type;

export const PullRequestSavedView = Schema.Struct({
  ...PullRequestSavedViewIdentity.fields,
  environmentId: Schema.NullOr(
    Schema.String.check(Schema.isMaxLength(PULL_REQUEST_VIEW_FIELD_MAX_LENGTH)),
  ),
  controls: Schema.Struct({
    ...PullRequestListControls.fields,
    projectId: Schema.optional(
      Schema.String.check(Schema.isMaxLength(PULL_REQUEST_VIEW_FIELD_MAX_LENGTH)),
    ),
    projectEnvironmentId: Schema.optional(
      Schema.String.check(Schema.isMaxLength(PULL_REQUEST_VIEW_FIELD_MAX_LENGTH)),
    ),
  }),
  query: Schema.String.check(Schema.isMaxLength(PULL_REQUEST_VIEW_FIELD_MAX_LENGTH)),
});
export type PullRequestSavedView = typeof PullRequestSavedView.Type;
const isPullRequestSavedView = Schema.is(PullRequestSavedView);

const ThreadListFilters = Schema.Struct({
  environmentId: Schema.NullOr(EnvironmentId),
  projectKey: Schema.NullOr(Schema.String),
});
export type ThreadListFilters = typeof ThreadListFilters.Type;

const PullRequestListPreferences = Schema.Struct({
  environmentId: Schema.NullOr(Schema.String),
  controls: Schema.Record(Schema.String, PullRequestListControls),
});
export type PullRequestListPreferences = typeof PullRequestListPreferences.Type;

/**
 * The page each workspace tab last showed, reopened when the tab returns with columns. `key` is
 * that page's route key: reopening under the same key reuses the screen a tab kept mounted.
 */
const WorkspaceSelections = Schema.Struct({
  threads: Schema.optional(
    Schema.Struct({
      environmentId: Schema.String,
      threadId: Schema.String,
      key: Schema.optional(Schema.String),
    }),
  ),
  pullRequests: Schema.optional(
    Schema.Struct({
      environmentId: Schema.String,
      projectId: Schema.String,
      repository: Schema.String,
      number: Schema.Number,
      host: Schema.optional(Schema.String),
      key: Schema.optional(Schema.String),
    }),
  ),
  settings: Schema.optional(Schema.String),
  settingsKey: Schema.optional(Schema.String),
  /** A draft the threads tab showed after its last chat; only meaningful in its session. */
  threadsDraft: Schema.optional(Schema.Struct({ key: Schema.String, params: Schema.Unknown })),
});
export type WorkspaceSelections = typeof WorkspaceSelections.Type;

const PullRequestActivityVisibility = Schema.Struct({
  bots: Schema.Boolean,
  resolved: Schema.Boolean,
});
export type PullRequestActivityVisibility = typeof PullRequestActivityVisibility.Type;

const isThreadListFilters = Schema.is(ThreadListFilters);
const isPullRequestActivityVisibility = Schema.is(PullRequestActivityVisibility);
const isWorkspaceSelections = Schema.is(WorkspaceSelections);
const isPullRequestListPreferences = Schema.is(PullRequestListPreferences);

const ThreadProject = Schema.Struct({
  environmentId: Schema.NonEmptyString,
  projectId: Schema.NonEmptyString,
});
const isThreadProject = Schema.is(ThreadProject);

export interface Preferences {
  readonly homeMode?: "thread" | "bot";
  readonly goatBotRef?: ChannelBotRef;
  /**
   * The computer this device chose for GOAT Bot by hand (switching away from an offline one).
   * It wins over goatBotRef until a bot is confirmed there; the old computer's chat stays on it.
   */
  readonly goatBotEnvironmentId?: EnvironmentId;
  readonly navigationTabOrder?: readonly string[];
  readonly hiddenNavigationTabs?: readonly string[];
  readonly pullRequestHideTestFiles?: boolean;
  /** Which hidden-by-default PR activity is shown: bot comments and resolved or dismissed ones. */
  readonly pullRequestActivityVisibility?: PullRequestActivityVisibility;
  readonly pullRequestMergeMethod?: PullRequestMergeMethod;
  readonly liveActivitiesEnabled?: boolean;
  readonly goatBotLocalAlerts?: boolean;
  /** What local alerts show on the lock screen; unset means "safe_generic" (no thread, bot or message text). */
  readonly goatBotLockScreenPreview?: "safe_generic" | "full";
  readonly themeId?: MobileThemeId;
  readonly lightThemeId?: MobileThemeId;
  readonly darkThemeId?: MobileThemeId;
  readonly themeMode?: MobileThemeMode;
  /** Whether custom theme colors and layout set on the connected computer apply on this phone (default true). */
  readonly syncHostTheme?: boolean;
  readonly baseFontSize?: number;
  readonly terminalFontSize?: number | null;
  readonly markdownFontSize?: number;
  readonly codeFontSize?: number | null;
  readonly codeWordBreak?: boolean;
  readonly mathRenderingEnabled?: boolean;
  readonly connectOnboardingOptOutAccounts?: ReadonlyArray<string>;
  readonly collapsedProjectGroups?: readonly string[];
  readonly dismissedDatabaseStorageNotices?: readonly string[];
  /** Hardware Return behavior is iOS-only. */
  readonly composerEnterBehavior?: ComposerEnterBehavior;
  readonly followUpBehavior?: FollowUpBehavior;
  /** The client `language` setting: a locale code or "system". Unset means English. */
  readonly language?: string;
  readonly microphones?: ReadonlyArray<MicrophoneEntry>;
  readonly projectGroupingEnabled?: boolean;
  readonly projectGroupingMode?: SidebarProjectGroupingMode;
  readonly toolCallVisibility?: ToolCallVisibility;
  readonly workingShelfEnabled?: boolean;
  /** Whether thread lists on this device show GOAT Bot's observation threads; off by default. */
  readonly showGoatBotThreads?: boolean;
  readonly useLastProjectForNewThreads?: boolean;
  readonly lastThreadProject?: typeof ThreadProject.Type;
  readonly modelFavorites?: ReadonlyArray<{
    readonly provider: ProviderInstanceId;
    readonly model: string;
  }>;
  readonly threadListSettledShelfExpanded?: boolean;
  readonly threadListSnoozedShelfExpanded?: boolean;
  readonly threadListWorkingShelfExpanded?: boolean;
  /** Launch groups this device shows expanded, by launcher thread key. */
  readonly threadListLaunchGroupsExpanded?: Readonly<Record<string, boolean>>;
  readonly threadListFilters?: ThreadListFilters;
  readonly pullRequestListFilters?: PullRequestListPreferences;
  /** Whether the computer use readiness details and skill switch are shown. */
  readonly computerUseAdvancedExpanded?: boolean;
  readonly workspaceSelections?: WorkspaceSelections;
  readonly pullRequestSavedViews?: ReadonlyArray<PullRequestSavedView>;
  readonly pullRequestSavedViewsStatus?: "overflow" | "unreadable";
  /** Whether the re-entrant Setup Checklist in Settings is collapsed by the user. */
  readonly onboardingChecklistDismissed?: boolean;
  /** Serialized non-secret onboarding checkpoint for crash/backgrounding resume. */
  readonly onboardingCheckpointJson?: string | null;
  /**
   * Paired computers whose Live voice disclosure this device already showed, as
   * "environmentId|penNodeId". It only skips the disclosure text on a fresh call; grants, scopes
   * and pairing are still checked on every start, and a re-paired computer has a new key.
   */
  readonly liveVoiceConsent?: readonly string[];
}

export class MobilePreferencesLoadError extends Schema.TaggedError<MobilePreferencesLoadError>()(
  "MobilePreferencesLoadError",
  { cause: Schema.Defect() },
) {
  override get message(): string {
    return "Failed to load mobile preferences.";
  }
}

export class MobilePreferencesSaveError extends Schema.TaggedError<MobilePreferencesSaveError>()(
  "MobilePreferencesSaveError",
  { cause: Schema.Defect() },
) {
  override get message(): string {
    return "Failed to save mobile preferences.";
  }
}

interface PreferencesFallback {
  readonly payload: string;
  readonly updatedAt: number;
  readonly preferences: Preferences;
}

export interface LoadedPreferencesResult {
  readonly preferences: Preferences;
  /** True only when storage reads cleanly confirmed the returned preferences (or confirmed empty install). */
  readonly authoritative: boolean;
}

export class MobilePreferencesStore extends Context.Service<
  MobilePreferencesStore,
  {
    readonly load: Effect.Effect<Preferences, MobilePreferencesLoadError>;
    readonly loadWithStatus?: Effect.Effect<LoadedPreferencesResult, MobilePreferencesLoadError>;
    readonly savePatch: (
      patch: Partial<Preferences>,
    ) => Effect.Effect<Preferences, MobilePreferencesSaveError>;
    readonly update: (
      transform: (current: Preferences) => Partial<Preferences>,
    ) => Effect.Effect<Preferences, MobilePreferencesSaveError>;
  }
>()("@goat/mobile/persistence/MobilePreferencesStore") {}

const isPullRequestMergeMethod = Schema.is(PullRequestMergeMethod);

const isToolCallVisibility = Schema.is(ToolCallVisibility);

function sanitizePreferences(parsed: Preferences): Preferences {
  const preferences: {
    homeMode?: "thread" | "bot";
    goatBotRef?: ChannelBotRef;
    goatBotEnvironmentId?: EnvironmentId;
    navigationTabOrder?: readonly string[];
    hiddenNavigationTabs?: readonly string[];
    pullRequestHideTestFiles?: boolean;
    pullRequestActivityVisibility?: PullRequestActivityVisibility;
    pullRequestMergeMethod?: PullRequestMergeMethod;
    liveActivitiesEnabled?: boolean;
    goatBotLocalAlerts?: boolean;
    goatBotLockScreenPreview?: "safe_generic" | "full";
    themeId?: MobileThemeId;
    lightThemeId?: MobileThemeId;
    darkThemeId?: MobileThemeId;
    themeMode?: MobileThemeMode;
    syncHostTheme?: boolean;
    baseFontSize?: number;
    terminalFontSize?: number | null;
    markdownFontSize?: number;
    codeFontSize?: number | null;
    codeWordBreak?: boolean;
    mathRenderingEnabled?: boolean;
    connectOnboardingOptOutAccounts?: ReadonlyArray<string>;
    collapsedProjectGroups?: readonly string[];
    dismissedDatabaseStorageNotices?: readonly string[];
    composerEnterBehavior?: ComposerEnterBehavior;
    followUpBehavior?: FollowUpBehavior;
    language?: string;
    microphones?: ReadonlyArray<MicrophoneEntry>;
    projectGroupingEnabled?: boolean;
    projectGroupingMode?: SidebarProjectGroupingMode;
    toolCallVisibility?: ToolCallVisibility;
    workingShelfEnabled?: boolean;
    showGoatBotThreads?: boolean;
    useLastProjectForNewThreads?: boolean;
    lastThreadProject?: typeof ThreadProject.Type;
    modelFavorites?: Preferences["modelFavorites"];
    threadListSettledShelfExpanded?: boolean;
    threadListSnoozedShelfExpanded?: boolean;
    threadListWorkingShelfExpanded?: boolean;
    threadListLaunchGroupsExpanded?: Readonly<Record<string, boolean>>;
    threadListFilters?: ThreadListFilters;
    pullRequestListFilters?: PullRequestListPreferences;
    computerUseAdvancedExpanded?: boolean;
    workspaceSelections?: WorkspaceSelections;
    pullRequestSavedViews?: ReadonlyArray<PullRequestSavedView>;
    onboardingChecklistDismissed?: boolean;
    onboardingCheckpointJson?: string | null;
    liveVoiceConsent?: readonly string[];
  } = {};

  if (parsed.homeMode === "thread" || parsed.homeMode === "bot") {
    preferences.homeMode = parsed.homeMode;
  }
  const bot = parsed.goatBotRef;
  if (isChannelBotRef(bot)) {
    preferences.goatBotRef = {
      environmentId: bot.environmentId,
      projectId: bot.projectId,
      threadId: bot.threadId,
    };
  }
  if (typeof parsed.goatBotEnvironmentId === "string" && parsed.goatBotEnvironmentId.length > 0) {
    preferences.goatBotEnvironmentId = EnvironmentId.make(parsed.goatBotEnvironmentId);
  }
  if (Array.isArray(parsed.hiddenNavigationTabs)) {
    preferences.hiddenNavigationTabs = parsed.hiddenNavigationTabs.filter(
      (tab): tab is string => typeof tab === "string",
    );
  }

  if (Array.isArray(parsed.navigationTabOrder)) {
    preferences.navigationTabOrder = parsed.navigationTabOrder.filter(
      (tab): tab is string => typeof tab === "string",
    );
  }

  if (typeof parsed.pullRequestHideTestFiles === "boolean") {
    preferences.pullRequestHideTestFiles = parsed.pullRequestHideTestFiles;
  }

  if (isPullRequestActivityVisibility(parsed.pullRequestActivityVisibility)) {
    preferences.pullRequestActivityVisibility = parsed.pullRequestActivityVisibility;
  }

  if (isPullRequestMergeMethod(parsed.pullRequestMergeMethod)) {
    preferences.pullRequestMergeMethod = parsed.pullRequestMergeMethod;
  }

  if (typeof parsed.goatBotLocalAlerts === "boolean")
    preferences.goatBotLocalAlerts = parsed.goatBotLocalAlerts;
  if (parsed.goatBotLockScreenPreview === "full" || parsed.goatBotLockScreenPreview === "safe_generic")
    preferences.goatBotLockScreenPreview = parsed.goatBotLockScreenPreview;
  if (typeof parsed.liveActivitiesEnabled === "boolean") {
    preferences.liveActivitiesEnabled = parsed.liveActivitiesEnabled;
  }
  if (
    typeof parsed.themeId === "string" &&
    (MOBILE_THEME_IDS as readonly string[]).includes(normalizeThemeId(parsed.themeId))
  ) {
    preferences.themeId = normalizeThemeId(parsed.themeId) as MobileThemeId;
  }
  if (
    typeof parsed.lightThemeId === "string" &&
    (MOBILE_THEME_IDS as readonly string[]).includes(normalizeThemeId(parsed.lightThemeId))
  ) {
    preferences.lightThemeId = normalizeThemeId(parsed.lightThemeId) as MobileThemeId;
  }
  if (
    typeof parsed.darkThemeId === "string" &&
    (MOBILE_THEME_IDS as readonly string[]).includes(normalizeThemeId(parsed.darkThemeId))
  ) {
    preferences.darkThemeId = normalizeThemeId(parsed.darkThemeId) as MobileThemeId;
  }
  if (
    parsed.themeMode === "system" ||
    parsed.themeMode === "light" ||
    parsed.themeMode === "dark"
  ) {
    preferences.themeMode = parsed.themeMode;
  }
  if (typeof parsed.syncHostTheme === "boolean") {
    preferences.syncHostTheme = parsed.syncHostTheme;
  }
  if (typeof parsed.baseFontSize === "number") preferences.baseFontSize = parsed.baseFontSize;
  if (typeof parsed.terminalFontSize === "number" || parsed.terminalFontSize === null) {
    preferences.terminalFontSize = parsed.terminalFontSize;
  }
  if (typeof parsed.markdownFontSize === "number") {
    preferences.markdownFontSize = parsed.markdownFontSize;
  }
  if (typeof parsed.codeFontSize === "number" || parsed.codeFontSize === null) {
    preferences.codeFontSize = parsed.codeFontSize;
  }
  if (typeof parsed.codeWordBreak === "boolean") preferences.codeWordBreak = parsed.codeWordBreak;
  if (typeof parsed.mathRenderingEnabled === "boolean")
    preferences.mathRenderingEnabled = parsed.mathRenderingEnabled;
  if (Array.isArray(parsed.connectOnboardingOptOutAccounts)) {
    preferences.connectOnboardingOptOutAccounts = parsed.connectOnboardingOptOutAccounts.filter(
      (account): account is string => typeof account === "string",
    );
  }
  if (Array.isArray(parsed.collapsedProjectGroups)) {
    preferences.collapsedProjectGroups = parsed.collapsedProjectGroups.filter(
      (key): key is string => typeof key === "string",
    );
  }
  if (Array.isArray(parsed.dismissedDatabaseStorageNotices)) {
    preferences.dismissedDatabaseStorageNotices = parsed.dismissedDatabaseStorageNotices.filter(
      (value): value is string => typeof value === "string",
    );
  }
  if (parsed.composerEnterBehavior === "send" || parsed.composerEnterBehavior === "newline") {
    preferences.composerEnterBehavior = parsed.composerEnterBehavior;
  }
  if (parsed.followUpBehavior === "queue" || parsed.followUpBehavior === "steer") {
    preferences.followUpBehavior = parsed.followUpBehavior;
  }
  if (typeof parsed.language === "string") preferences.language = parsed.language;
  if (Array.isArray(parsed.microphones)) {
    preferences.microphones = parsed.microphones.flatMap((entry): MicrophoneEntry[] => {
      if (typeof entry !== "object" || entry === null || !isMicrophoneKind(entry.kind)) return [];
      if (!("uid" in entry)) return [{ kind: entry.kind }];
      return typeof entry.uid === "string" && typeof entry.name === "string"
        ? [{ kind: entry.kind, uid: entry.uid, name: entry.name }]
        : [];
    });
  }
  if (typeof parsed.projectGroupingEnabled === "boolean") {
    preferences.projectGroupingEnabled = parsed.projectGroupingEnabled;
  }
  if (
    parsed.projectGroupingMode === "repository" ||
    parsed.projectGroupingMode === "repository_path" ||
    parsed.projectGroupingMode === "separate"
  ) {
    preferences.projectGroupingMode = parsed.projectGroupingMode;
  }
  if (isToolCallVisibility(parsed.toolCallVisibility)) {
    preferences.toolCallVisibility = parsed.toolCallVisibility;
  }
  if (typeof parsed.workingShelfEnabled === "boolean") {
    preferences.workingShelfEnabled = parsed.workingShelfEnabled;
  }
  if (typeof parsed.showGoatBotThreads === "boolean") {
    preferences.showGoatBotThreads = parsed.showGoatBotThreads;
  }
  if (typeof parsed.useLastProjectForNewThreads === "boolean") {
    preferences.useLastProjectForNewThreads = parsed.useLastProjectForNewThreads;
  }
  if (isThreadProject(parsed.lastThreadProject)) {
    preferences.lastThreadProject = parsed.lastThreadProject;
  }
  if (Array.isArray(parsed.modelFavorites)) {
    preferences.modelFavorites = parsed.modelFavorites.filter(
      (favorite) =>
        typeof favorite === "object" &&
        favorite !== null &&
        typeof favorite.provider === "string" &&
        favorite.provider.length > 0 &&
        typeof favorite.model === "string" &&
        favorite.model.trim().length > 0,
    );
  }
  if (typeof parsed.threadListSettledShelfExpanded === "boolean") {
    preferences.threadListSettledShelfExpanded = parsed.threadListSettledShelfExpanded;
  }
  if (typeof parsed.threadListSnoozedShelfExpanded === "boolean") {
    preferences.threadListSnoozedShelfExpanded = parsed.threadListSnoozedShelfExpanded;
  }
  if (typeof parsed.threadListWorkingShelfExpanded === "boolean") {
    preferences.threadListWorkingShelfExpanded = parsed.threadListWorkingShelfExpanded;
  }
  if (
    typeof parsed.threadListLaunchGroupsExpanded === "object" &&
    parsed.threadListLaunchGroupsExpanded !== null &&
    !Array.isArray(parsed.threadListLaunchGroupsExpanded)
  ) {
    preferences.threadListLaunchGroupsExpanded = Object.fromEntries(
      Object.entries(parsed.threadListLaunchGroupsExpanded).filter(
        (entry): entry is [string, true] => entry[1] === true,
      ),
    );
  }
  if (typeof parsed.computerUseAdvancedExpanded === "boolean") {
    preferences.computerUseAdvancedExpanded = parsed.computerUseAdvancedExpanded;
  }
  if (isThreadListFilters(parsed.threadListFilters)) {
    preferences.threadListFilters = parsed.threadListFilters;
  }
  if (isPullRequestListPreferences(parsed.pullRequestListFilters)) {
    preferences.pullRequestListFilters = parsed.pullRequestListFilters;
  }
  if (isWorkspaceSelections(parsed.workspaceSelections)) {
    preferences.workspaceSelections = parsed.workspaceSelections;
  }
  if (Array.isArray(parsed.pullRequestSavedViews)) {
    preferences.pullRequestSavedViews = parsed.pullRequestSavedViews
      .slice(0, PULL_REQUEST_SAVED_VIEWS_MAX_COUNT)
      .filter((view) => {
        if (isPullRequestSavedView(view)) return true;
        console.debug("Discarding malformed saved pull request view");
        return false;
      });
  }
  if (typeof parsed.onboardingChecklistDismissed === "boolean") {
    preferences.onboardingChecklistDismissed = parsed.onboardingChecklistDismissed;
  }
  if (
    parsed.onboardingCheckpointJson === null ||
    (typeof parsed.onboardingCheckpointJson === "string" &&
      parsed.onboardingCheckpointJson.length > 0 &&
      parsed.onboardingCheckpointJson.length <= 4_096)
  ) {
    preferences.onboardingCheckpointJson = parsed.onboardingCheckpointJson;
  }
  if (Array.isArray(parsed.liveVoiceConsent)) {
    preferences.liveVoiceConsent = parsed.liveVoiceConsent
      .filter(
        (value): value is string =>
          typeof value === "string" && value.length > 0 && value.length <= 256,
      )
      .slice(-32);
  }
  return preferences;
}

function loadedPreferences(parsed: Preferences | null): Preferences {
  const views = parsed?.pullRequestSavedViews;
  const status =
    views !== undefined && !Array.isArray(views)
      ? "unreadable"
      : Array.isArray(views) && views.length > PULL_REQUEST_SAVED_VIEWS_MAX_COUNT
        ? "overflow"
        : undefined;
  return {
    ...(parsed === null ? {} : sanitizePreferences(parsed)),
    ...(status === undefined ? {} : { pullRequestSavedViewsStatus: status }),
  };
}

export const make = Effect.fn("MobilePreferencesStore.make")(function* () {
  const database = yield* MobileDatabase.MobileDatabase;
  const secureStorage = yield* MobileSecureStorage.MobileSecureStorage;
  const lock = yield* Semaphore.make(1);
  let rawSavedViews: unknown;
  let rawSavedViewsJson: string | undefined;
  const lastUpdatedAt = yield* Ref.make(0);

  const parsePayload = (raw: string | null): Preferences | null => {
    if (raw === null || !raw.trim()) return null;
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch (cause) {
      console.warn(
        "[mobile-storage] ignored invalid JSON",
        new MobileStorageDecodeError({ key: PREFERENCES_KEY, cause }),
      );
      return null;
    }
    return typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)
      ? (parsed as Preferences)
      : null;
  };

  const parseFallback = (raw: string | null): PreferencesFallback | null => {
    if (raw === null || !raw.trim()) return null;
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch (cause) {
      console.warn(
        "[mobile-storage] ignored invalid JSON",
        new MobileStorageDecodeError({ key: PREFERENCES_FALLBACK_KEY, cause }),
      );
      return null;
    }
    if (
      typeof parsed !== "object" ||
      parsed === null ||
      !("payload" in parsed) ||
      typeof parsed.payload !== "string" ||
      !("updatedAt" in parsed) ||
      typeof parsed.updatedAt !== "number"
    ) {
      return null;
    }
    const preferences = parsePayload(parsed.payload);
    return preferences === null
      ? null
      : { payload: parsed.payload, updatedAt: parsed.updatedAt, preferences };
  };

  const encode = Effect.fn("MobilePreferencesStore.encode")(function* (
    key: string,
    value: unknown,
  ) {
    return yield* Effect.try({
      try: () => JSON.stringify(value),
      catch: (cause) => new MobileStorageEncodeError({ key, cause }),
    });
  });

  const nextUpdatedAt = Ref.modify(lastUpdatedAt, (last) => {
    const next = Math.max(Date.now(), last + 1);
    return [next, next] as const;
  });

  const saveJson = Effect.fn("MobilePreferencesStore.saveJson")(function* (
    payload: string,
    updatedAt?: number,
  ) {
    const timestamp = updatedAt ?? (yield* nextUpdatedAt);
    yield* Ref.update(lastUpdatedAt, (last) => Math.max(last, timestamp));
    const databaseResult = yield* Effect.result(database.savePreferencesJson(payload, timestamp));
    if (databaseResult._tag === "Failure") {
      yield* Effect.logWarning("Database unavailable; saving preferences to secure storage.").pipe(
        Effect.annotateLogs({ cause: databaseResult.failure }),
      );
      const fallback = yield* encode(PREFERENCES_FALLBACK_KEY, { payload, updatedAt: timestamp });
      yield* secureStorage.setItem(PREFERENCES_FALLBACK_KEY, fallback);
      return;
    }
    yield* secureStorage
      .removeItem(PREFERENCES_FALLBACK_KEY)
      .pipe(
        Effect.catch((error) =>
          Effect.logWarning("Could not remove the mobile preferences fallback.").pipe(
            Effect.annotateLogs({ error }),
          ),
        ),
      );
  });

  const loadUnlocked = Effect.gen(function* () {
    const [databaseResult, fallbackResult] = yield* Effect.all([
      Effect.result(database.loadPreferencesJson), Effect.result(secureStorage.getItem(PREFERENCES_FALLBACK_KEY)),
    ], { concurrency: 2 });
    const databaseAvailable = databaseResult._tag === "Success";
    const storedJson = databaseAvailable
      ? databaseResult.success
      : Option.none<MobileDatabase.StoredPreferencesJson>();
    if (databaseResult._tag === "Failure") {
      yield* Effect.logWarning("Database unavailable; loading fallback preferences.").pipe(
        Effect.annotateLogs({ cause: databaseResult.failure }),
      );
    }
    let fallbackJson: string | null = null;
    if (fallbackResult._tag === "Success") {
      fallbackJson = fallbackResult.success;
    } else if (Option.isNone(storedJson)) {
      return yield* fallbackResult.failure;
    } else {
      yield* Effect.logWarning("Could not inspect the mobile preferences fallback.").pipe(
        Effect.annotateLogs({ error: fallbackResult.failure }),
      );
    }

    const fallback = parseFallback(fallbackJson);
    const storedPreferences = Option.isSome(storedJson)
      ? parsePayload(storedJson.value.payload)
      : null;
    const fallbackIsNewer =
      fallback !== null &&
      (storedPreferences === null ||
        (Option.isSome(storedJson) && fallback.updatedAt > storedJson.value.updatedAt));

    let parsed: Preferences | null = null;
    let sourcePayload: string | null = null;
    if (fallbackIsNewer) {
      parsed = fallback.preferences;
      sourcePayload = fallback.payload;
      yield* Ref.update(lastUpdatedAt, (last) => Math.max(last, fallback.updatedAt));
      if (databaseAvailable) yield* saveJson(fallback.payload, fallback.updatedAt);
    } else if (storedPreferences !== null && Option.isSome(storedJson)) {
      parsed = storedPreferences;
      sourcePayload = storedJson.value.payload;
      yield* Ref.update(lastUpdatedAt, (last) => Math.max(last, storedJson.value.updatedAt));
      if (fallbackJson !== null) {
        yield* secureStorage
          .removeItem(PREFERENCES_FALLBACK_KEY)
          .pipe(
            Effect.catch((error) =>
              Effect.logWarning("Could not remove a stale mobile preferences fallback.").pipe(
                Effect.annotateLogs({ error }),
              ),
            ),
          );
      }
    }

    // Even a successful load may have recovered from a failed read or migrated data.
    // In those cases a waiting reader must still get its own attempt.
    let clean = databaseAvailable && fallbackResult._tag === "Success" && fallbackResult.success === null;
    let legacyJson: string | null = null;
    if (parsed === null) {
      legacyJson = yield* secureStorage.getItem(PREFERENCES_KEY);
      clean = clean && Option.isNone(storedJson) && legacyJson === null;
      const legacyPreferences = parsePayload(legacyJson);
      parsed = legacyPreferences;
      sourcePayload = legacyJson;
      if (legacyJson !== null && legacyPreferences !== null && databaseAvailable) {
        yield* saveJson(legacyJson);
        yield* secureStorage
          .removeItem(PREFERENCES_KEY)
          .pipe(
            Effect.catch((error) =>
              Effect.logWarning("Could not remove migrated mobile preferences.").pipe(
                Effect.annotateLogs({ error }),
              ),
            ),
          );
      }
    }

    rawSavedViews = parsed?.pullRequestSavedViews;
    rawSavedViewsJson = sourcePayload === null ? undefined : savedViewsJsonValue(sourcePayload);
    const loaded = loadedPreferences(parsed);
    const authoritative =
      parsed !== null
        ? fallbackResult._tag === "Success"
        : databaseAvailable &&
          fallbackResult._tag === "Success" &&
          Option.isNone(storedJson) &&
          legacyJson === null;
    if (authoritative) {
      void writeBootPreferencesMirrorAsync(loaded);
    }
    return {
      preferences: loaded,
      authoritative,
      payload: clean ? sourcePayload : undefined,
    };
  });

  // Workspace hydration and the appearance atom can overlap at launch. Only readers
  // already queued for this store's first load keep the group after it settles.
  // Each keeps its own permit and cancellation, and parses its own copy of the payload.
  const freshWithStatus = Effect.map(
    loadUnlocked,
    (result): LoadedPreferencesResult => ({
      preferences: result.preferences,
      authoritative: result.authoritative,
    }),
  );
  let initial: { payload?: string | null } | "settled" | "updated" = {};
  const loadWithStatus = Effect.suspend(() => {
    const group = initial;
    if (typeof group !== "object") return lock.withPermits(1)(freshWithStatus);
    return lock.withPermits(1)(
      Effect.suspend(() => {
        if (initial === "updated") return freshWithStatus;
        if (group.payload !== undefined) {
          return Effect.succeed<LoadedPreferencesResult>({
            preferences: loadedPreferences(parsePayload(group.payload)),
            authoritative: true,
          });
        }
        if (initial !== group) return freshWithStatus;
        return loadUnlocked.pipe(
          Effect.onExit((exit) => Effect.sync(() => {
            if (initial !== group) return;
            initial = "settled";
            if (exit._tag === "Success" && exit.value.payload !== undefined) {
              group.payload = exit.value.payload;
            }
          })),
          Effect.map(
            (result): LoadedPreferencesResult => ({
              preferences: result.preferences,
              authoritative: result.authoritative,
            }),
          ),
        );
      }),
    );
  }).pipe(Effect.mapError((cause) => new MobilePreferencesLoadError({ cause })));
  const load = Effect.map(loadWithStatus, (result) => result.preferences);

  const update = Effect.fn("MobilePreferencesStore.update")(function* (transform) {
    // Close admission before waiting, including for readers queued behind this write.
    initial = "updated";
    return yield* lock
      .withPermits(1)(
        Effect.gen(function* () {
          const { preferences: current } = yield* loadUnlocked;
          const patch = yield* Effect.try({
            try: () => transform(current),
            catch: (cause) => new MobilePreferencesSaveError({ cause }),
          });
          const touched = patch.pullRequestSavedViews !== undefined;
          let updatedViews: ReadonlyArray<unknown> | undefined = patch.pullRequestSavedViews;
          if (updatedViews !== undefined) {
            if (!updatedViews.every(isPullRequestSavedView))
              return yield* new MobilePreferencesSaveError({
                cause: "Invalid saved pull request views",
              });
            if (Array.isArray(rawSavedViews)) {
              const visibleCount = current.pullRequestSavedViews?.length ?? 0;
              if (
                updatedViews.length > visibleCount &&
                rawSavedViews.length >= PULL_REQUEST_SAVED_VIEWS_MAX_COUNT
              )
                return yield* new MobilePreferencesSaveError({ cause: "Saved view limit reached" });
              updatedViews = [
                ...updatedViews,
                ...rawSavedViews.slice(PULL_REQUEST_SAVED_VIEWS_MAX_COUNT),
              ];
            } else if (
              rawSavedViews === undefined &&
              updatedViews.length > PULL_REQUEST_SAVED_VIEWS_MAX_COUNT
            ) {
              return yield* new MobilePreferencesSaveError({ cause: "Saved view limit reached" });
            } else if (rawSavedViews !== undefined && updatedViews.length !== 0) {
              return yield* new MobilePreferencesSaveError({
                cause: "Unreadable saved pull request views",
              });
            }
          }
          const {
            pullRequestSavedViewsStatus: _status,
            pullRequestSavedViews: _views,
            ...rest
          } = { ...current, ...patch };
          const json = yield* encode(PREFERENCES_KEY, rest);
          const savedViewsJson = touched ? JSON.stringify(updatedViews) : rawSavedViewsJson;
          const payload =
            savedViewsJson === undefined
              ? json
              : `${json.slice(0, -1)}${json === "{}" ? "" : ","}"pullRequestSavedViews":${savedViewsJson}}`;
          yield* saveJson(payload);
          const parsed = parsePayload(payload);
          const saved = parsed === null ? {} : sanitizePreferences(parsed);
          void writeBootPreferencesMirrorAsync(saved);
          const finalViews = touched ? updatedViews : rawSavedViews;
          const status =
            Array.isArray(finalViews) && finalViews.length > PULL_REQUEST_SAVED_VIEWS_MAX_COUNT
              ? ("overflow" as const)
              : finalViews !== undefined && !Array.isArray(finalViews)
                ? ("unreadable" as const)
                : undefined;
          return { ...saved, pullRequestSavedViewsStatus: status };
        }),
      )
      .pipe(
        Effect.mapError((cause) =>
          cause instanceof MobilePreferencesSaveError
            ? cause
            : new MobilePreferencesSaveError({ cause }),
        ),
      );
  });

  return MobilePreferencesStore.of({
    load,
    loadWithStatus,
    update,
    savePatch: (patch) => update(() => patch),
  });
});

export const layer = Layer.effect(MobilePreferencesStore, make());
