import Foundation
import os
import SwiftUI

/// The 9 canonical locales shipped across GOAT 2 Native (iOS & Android) in parity with RN catalogs.
public enum GoatSupportedLocale: String, CaseIterable, Sendable, Hashable, Codable {
    case de = "de"
    case en = "en"
    case es = "es"
    case fr = "fr"
    case ja = "ja"
    case ko = "ko"
    case ptBR = "pt-BR"
    case ru = "ru"
    case zh = "zh"

    public static let defaultLocale: GoatSupportedLocale = .en

    /// Native display name shown in language pickers regardless of current UI locale.
    public var nativeDisplayName: String {
        switch self {
        case .de: return "Deutsch"
        case .en: return "English"
        case .es: return "Español"
        case .fr: return "Français"
        case .ja: return "日本語"
        case .ko: return "한국어"
        case .ptBR: return "Português (Brasil)"
        case .ru: return "Русский"
        case .zh: return "中文"
        }
    }

    /// Corresponding Android `res/` qualifier directory for cross-platform parity verification.
    public var androidResourceDirectory: String {
        switch self {
        case .en: return "values"
        case .ptBR: return "values-pt-rBR"
        default: return "values-\(rawValue)"
        }
    }

    public var isKorean: Bool { self == .ko }

    /// Resolves any BCP-47 / POSIX locale identifier (e.g. `ko_KR`, `pt-BR`, `zh-Hans-CN`) safely.
    public static func resolve(identifier: String) -> GoatSupportedLocale {
        let normalized = identifier
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "_", with: "-")
            .lowercased()
        guard !normalized.isEmpty else { return .defaultLocale }

        if normalized == "pt-br" || normalized.hasPrefix("pt-br-") || normalized == "pt" || normalized.hasPrefix("pt-") {
            return .ptBR
        }

        let primary = normalized.split(separator: "-").first.map(String.init) ?? normalized
        switch primary {
        case "de": return .de
        case "en": return .en
        case "es": return .es
        case "fr": return .fr
        case "ja": return .ja
        case "ko": return .ko
        case "ru": return .ru
        case "zh": return .zh
        default: return .defaultLocale
        }
    }

    public static func resolve(from locale: Locale) -> GoatSupportedLocale {
        if let code = locale.language.languageCode?.identifier, !code.isEmpty {
            if code.lowercased() == "pt" {
                return .ptBR
            }
            let resolved = resolve(identifier: code)
            if resolved != .defaultLocale || code.lowercased() == "en" {
                return resolved
            }
        }
        return resolve(identifier: locale.identifier)
    }
}

/// Strongly-typed localization keys synced 1:1 with `Resources/Localizable.xcstrings`
/// and Android `res/values*/strings.xml`.
public enum GoatL10nKey: String, CaseIterable, Sendable, Hashable {
    // MARK: - GenUI
    case genuiPreparing = "genui_preparing"
    case genuiDismissed = "genui_dismissed"
    case genuiRestore = "genui_restore"
    case genuiDismiss = "genui_dismiss"
    case genuiCopied = "genui_copied"
    case genuiCopy = "genui_copy"
    case genuiReset = "genui_reset"
    case genuiShow = "genui_show"
    case genuiHide = "genui_hide"
    // MARK: - Tabs & Baseline Actions
    case tabBots = "tab_bots"
    case tabThreads = "tab_threads"
    case tabInbox = "tab_inbox"
    case tabLibrary = "tab_library"
    case actionNewThread = "action_new_thread"
    case actionPairMachine = "action_pair_machine"
    case actionOpenAccount = "action_open_account"
    case actionBack = "action_back"
    // MARK: - Common Actions
    case actionSend = "action_send"
    case actionCancel = "action_cancel"
    case actionSave = "action_save"
    case actionDelete = "action_delete"
    case actionRetry = "action_retry"
    case actionRefresh = "action_refresh"
    case actionSearch = "action_search"
    case actionCopy = "action_copy"
    case actionShare = "action_share"
    case actionClose = "action_close"
    case actionDone = "action_done"
    case actionEdit = "action_edit"
    case actionAdd = "action_add"
    case actionRemove = "action_remove"
    case actionConfirm = "action_confirm"
    case actionContinue = "action_continue"
    case actionConnect = "action_connect"
    case actionDisconnect = "action_disconnect"
    case actionDismiss = "action_dismiss"
    case actionUndo = "action_undo"
    case actionOpen = "action_open"
    case actionApply = "action_apply"
    // MARK: - Common States & Errors
    case commonLoading = "common_loading"
    case commonOffline = "common_offline"
    case commonOnline = "common_online"
    case commonError = "common_error"
    case commonCopied = "common_copied"
    case commonSaved = "common_saved"
    case commonAll = "common_all"
    case commonNone = "common_none"
    case commonUnknown = "common_unknown"
    case commonToday = "common_today"
    case commonYesterday = "common_yesterday"
    case commonJustNow = "common_just_now"
    case commonActive = "common_active"
    case commonCurrent = "common_current"
    case errorGeneric = "error_generic"
    case errorWithMessage = "error_with_message"
    case errorAccessDenied = "error_access_denied"
    case errorExpired = "error_expired"
    case errorFailed = "error_failed"
    case errorComputerOffline = "error_computer_offline"
    case errorHostUnreachable = "error_host_unreachable"
    case errorCheckConnection = "error_check_connection"
    case errorRequestTimedOut = "error_request_timed_out"
    case errorNotFound = "error_not_found"
    // MARK: - Threads
    case threadsTitle = "threads_title"
    case threadsSearchPlaceholder = "threads_search_placeholder"
    case threadsAllHosts = "threads_all_hosts"
    case threadsPinned = "threads_pinned"
    case threadsArchived = "threads_archived"
    case threadsArchivedTitle = "threads_archived_title"
    case threadsArchivedCount = "threads_archived_count"
    case threadsUnread = "threads_unread"
    case threadsEmpty = "threads_empty"
    case threadsOpen = "threads_open"
    case threadsArchive = "threads_archive"
    case threadsUnarchive = "threads_unarchive"
    case threadsPin = "threads_pin"
    case threadsUnpin = "threads_unpin"
    case threadsLoadMore = "threads_load_more"
    case threadsLatest = "threads_latest"
    case threadsOnHost = "threads_on_host"
    case threadsStreamingResponse = "threads_streaming_response"
    // MARK: - Bots
    case botsTitle = "bots_title"
    case botsAll = "bots_all"
    case botsShared = "bots_shared"
    case botsNew = "bots_new"
    case botsAddCustom = "bots_add_custom"
    case botsActivity = "bots_activity"
    case botsNameLabel = "bots_name_label"
    case botsBindingsCount = "bots_bindings_count"
    case botsAlertsOnHost = "bots_alerts_on_host"
    case botsQuickPrompt = "bots_quick_prompt"
    case botsQuickStarters = "bots_quick_starters"
    case botsStatusIdle = "bots_status_idle"
    case botsStatusRunning = "bots_status_running"
    // MARK: - Inbox
    case inboxTitle = "inbox_title"
    case inboxNeedsYou = "inbox_needs_you"
    case inboxSnoozed = "inbox_snoozed"
    case inboxApprove = "inbox_approve"
    case inboxDeny = "inbox_deny"
    case inboxAnswer = "inbox_answer"
    case inboxAnswerToContinue = "inbox_answer_to_continue"
    case inboxSnooze = "inbox_snooze"
    case inboxUnsnooze = "inbox_unsnooze"
    case inboxMarkRead = "inbox_mark_read"
    case inboxMarkAllRead = "inbox_mark_all_read"
    case inboxApprovalNeeded = "inbox_approval_needed"
    case inboxApprovalNeededOnHost = "inbox_approval_needed_on_host"
    case inboxAwaitingApproval = "inbox_awaiting_approval"
    case inboxWriteAnswerPlaceholder = "inbox_write_answer_placeholder"
    case inboxInspectLiveRun = "inbox_inspect_live_run"
    case inboxRequiresBiometric = "inbox_requires_biometric"
    // MARK: - Library
    case libraryTitle = "library_title"
    case libraryWorkspaceTitle = "library_workspace_title"
    case libraryConnectedMachines = "library_connected_machines"
    case libraryConnected = "library_connected"
    case libraryClearCache = "library_clear_cache"
    case libraryClearCaches = "library_clear_caches"
    case libraryClearCachedDataSize = "library_clear_cached_data_size"
    case librarySwitchManage = "library_switch_manage"
    case libraryNoPairedMachines = "library_no_paired_machines"
    // MARK: - Pairing
    case pairingTitle = "pairing_title"
    case pairingAddHost = "pairing_add_host"
    case pairingScanQr = "pairing_scan_qr"
    case pairingPasteLink = "pairing_paste_link"
    case pairingCodeLabel = "pairing_code_label"
    case pairingCodeValue = "pairing_code_value"
    case pairingExpired = "pairing_expired"
    case pairingCheckingStatus = "pairing_checking_status"
    case pairingCancel = "pairing_cancel"
    case pairingConnectViaLink = "pairing_connect_via_link"
    case pairingConnectWithCode = "pairing_connect_with_code"
    case pairingRemoveHost = "pairing_remove_host"
    case pairingRetryMigration = "pairing_retry_migration"
    // MARK: - Composer
    case composerPlaceholder = "composer_placeholder"
    case composerStop = "composer_stop"
    case composerAttachments = "composer_attachments"
    case composerAttachFile = "composer_attach_file"
    case composerSettingsTitle = "composer_settings_title"
    case composerOfflineOutbox = "composer_offline_outbox"
    case composerCancelQueued = "composer_cancel_queued"
    case composerCopyCodeBlock = "composer_copy_code_block"
    case composerQueuedNotice = "composer_queued_notice"
    case composerQueueFailed = "composer_queue_failed"
    // MARK: - Model Picker
    case modelPickerModel = "model_picker_model"
    case modelPickerChooseModel = "model_picker_choose_model"
    case modelPickerEffort = "model_picker_effort"
    case modelPickerReasoningEffort = "model_picker_reasoning_effort"
    case modelPickerExecutionMode = "model_picker_execution_mode"
    case modelPickerRuntimeMode = "model_picker_runtime_mode"
    case modelPickerProvider = "model_picker_provider"
    case modelPickerAllProviders = "model_picker_all_providers"
    case modelPickerDefault = "model_picker_default"
    case modelPickerBackupModels = "model_picker_backup_models"
    case modelPickerEffortLow = "model_picker_effort_low"
    case modelPickerEffortMedium = "model_picker_effort_medium"
    case modelPickerEffortHigh = "model_picker_effort_high"
    // MARK: - Usage
    case usageTitle = "usage_title"
    case usageTokens = "usage_tokens"
    case usageCachedInput = "usage_cached_input"
    case usageCacheRead = "usage_cache_read"
    case usageCacheWrite = "usage_cache_write"
    case usageCacheSavings = "usage_cache_savings"
    case usageCost = "usage_cost"
    case usageSession = "usage_session"
    case usageAcrossSessions = "usage_across_sessions"
    case usageCachedCopyTime = "usage_cached_copy_time"
    case usageResetsTime = "usage_resets_time"
    case usageContextWindow = "usage_context_window"
    // MARK: - Diff Viewer
    case diffTitle = "diff_title"
    case diffCopyHunk = "diff_copy_hunk"
    case diffRefresh = "diff_refresh"
    case diffNoChanges = "diff_no_changes"
    case diffBinaryBadge = "diff_binary_badge"
    case diffUnified = "diff_unified"
    case diffSplit = "diff_split"
    case diffFilesChangedCount = "diff_files_changed_count"
    // MARK: - Files Browser
    case filesTitle = "files_title"
    case filesRefresh = "files_refresh"
    case filesSearchPlaceholder = "files_search_placeholder"
    case filesCopyPath = "files_copy_path"
    case filesTooLargePreview = "files_too_large_preview"
    case filesClosePreview = "files_close_preview"
    case filesEmptyDirectory = "files_empty_directory"
    // MARK: - Terminal
    case terminalTitle = "terminal_title"
    case terminalCommand = "terminal_command"
    case terminalNewSession = "terminal_new_session"
    case terminalClearScrollback = "terminal_clear_scrollback"
    case terminalScrollbackCleared = "terminal_scrollback_cleared"
    case terminalKillSession = "terminal_kill_session"
    case terminalRunCommandPlaceholder = "terminal_run_command_placeholder"
    case terminalRun = "terminal_run"
    // MARK: - Pull Requests
    case prTitle = "pr_title"
    case prStatusOpen = "pr_status_open"
    case prStatusMerged = "pr_status_merged"
    case prStatusClosed = "pr_status_closed"
    case prStatusDraft = "pr_status_draft"
    case prChecksPassed = "pr_checks_passed"
    case prChecksFailed = "pr_checks_failed"
    case prMerge = "pr_merge"
    case prActions = "pr_actions"
    case prApproveAndSend = "pr_approve_and_send"
    case prRefreshBeforeMerge = "pr_refresh_before_merge"
    case prRequestChanges = "pr_request_changes"
    case prNoChecks = "pr_no_checks"
    case prNoComments = "pr_no_comments"
    // MARK: - Git Write
    case gitwriteTitle = "gitwrite_title"
    case gitwriteBranch = "gitwrite_branch"
    case gitwriteWorktree = "gitwrite_worktree"
    case gitwriteCreateWorktree = "gitwrite_create_worktree"
    case gitwriteCommit = "gitwrite_commit"
    case gitwriteCommitMessage = "gitwrite_commit_message"
    case gitwriteDiscardChanges = "gitwrite_discard_changes"
    case gitwriteBranchesWorktrees = "gitwrite_branches_worktrees"
    case gitwriteSwitchBranch = "gitwrite_switch_branch"
    case gitwriteCreateBranch = "gitwrite_create_branch"
    case gitwriteAmendCommit = "gitwrite_amend_commit"
    case gitwriteStagedChanges = "gitwrite_staged_changes"
    case gitwriteWorkingTree = "gitwrite_working_tree"
    case gitwriteApplyingChange = "gitwrite_applying_change"
    // MARK: - Notes
    case notesTitle = "notes_title"
    case notesPreview = "notes_preview"
    case notesDelete = "notes_delete"
    case notesEmpty = "notes_empty"
    case notesNew = "notes_new"
    case notesTitlePlaceholder = "notes_title_placeholder"
    case notesBodyPlaceholder = "notes_body_placeholder"
    case notesAddTag = "notes_add_tag"
    case notesRevisionConflict = "notes_revision_conflict"
    case notesNothingToPreview = "notes_nothing_to_preview"
    // MARK: - Memory
    case memoryTitle = "memory_title"
    case memoryPlural = "memory_plural"
    case memoryRefresh = "memory_refresh"
    case memoryReadOnly = "memory_read_only"
    case memoryEdit = "memory_edit"
    case memoryFieldTitle = "memory_field_title"
    case memorySearchPlaceholder = "memory_search_placeholder"
    case memoryIncompleteSearch = "memory_incomplete_search"
    case memoryRetryScan = "memory_retry_scan"
    case memoryTagsLabel = "memory_tags_label"
    // MARK: - Media Studio
    case mediaStudioTitle = "media_studio_title"
    case mediaStudioPrompt = "media_studio_prompt"
    case mediaStudioGenerate = "media_studio_generate"
    case mediaStudioKindImage = "media_studio_kind_image"
    case mediaStudioKindVideo = "media_studio_kind_video"
    case mediaStudioKindAudio = "media_studio_kind_audio"
    case mediaStudioAspectRatio = "media_studio_aspect_ratio"
    case mediaStudioGenerating = "media_studio_generating"
    case mediaStudioGallery = "media_studio_gallery"
    case mediaStudioActiveJobs = "media_studio_active_jobs"
    case mediaStudioAssetPreview = "media_studio_asset_preview"
    case mediaStudioDeleteAsset = "media_studio_delete_asset"
    // MARK: - Live View
    // MARK: - Settings
    case settingsTitle = "settings_title"
    case settingsAppearance = "settings_appearance"
    case settingsThemeLight = "settings_theme_light"
    case settingsThemeDark = "settings_theme_dark"
    case settingsThemeSystem = "settings_theme_system"
    case settingsLanguage = "settings_language"
    case settingsPrivacy = "settings_privacy"
    case settingsAccount = "settings_account"
    case settingsSignOut = "settings_sign_out"
    case settingsSignIn = "settings_sign_in"
    case settingsInterface = "settings_interface"
    case settingsOptions = "settings_options"
    case settingsDecisions = "settings_decisions"
    case settingsLockScreenPrivacy = "settings_lock_screen_privacy"
    case settingsProtectedApps = "settings_protected_apps"
    case settingsPrivacyAndSecurity = "settings_privacy_and_security"
    // MARK: - Machines
    case machinesTitle = "machines_title"
    case machinesAll = "machines_all"
    case machinesChoose = "machines_choose"
    case machinesHome = "machines_home"
    case machinesReconnect = "machines_reconnect"
    case machinesForget = "machines_forget"
    case machinesConnecting = "machines_connecting"
    case machinesConnectionsTitle = "machines_connections_title"
    case machinesSetHome = "machines_set_home"
    case machinesReAdd = "machines_re_add"
    case machinesRecentlyForgotten = "machines_recently_forgotten"
    // MARK: - Fleet Control
    case fleetTitle = "fleet_title"
    case fleetControlTitle = "fleet_control_title"
    case fleetRunNow = "fleet_run_now"
    case fleetPause = "fleet_pause"
    case fleetResume = "fleet_resume"
    case fleetSchedule = "fleet_schedule"
    case fleetScheduledTasks = "fleet_scheduled_tasks"
    case fleetLoadTasksFailed = "fleet_load_tasks_failed"
    case fleetLastRun = "fleet_last_run"
    case fleetActiveBots = "fleet_active_bots"
    case fleetScheduledRuns = "fleet_scheduled_runs"
    // MARK: - Notifications
    case notificationsTitle = "notifications_title"
    case notificationsAllow = "notifications_allow"
    case notificationsEnable = "notifications_enable"
    case notificationsSystemSettingsHint = "notifications_system_settings_hint"
    case notificationsQuietHours = "notifications_quiet_hours"
    case notificationsBypassQuietHours = "notifications_bypass_quiet_hours"
    case notificationsDeliveryQuietHours = "notifications_delivery_quiet_hours"
    case notificationsEmpty = "notifications_empty"
    // MARK: - Diagnostics
    case diagnosticsTitle = "diagnostics_title"
    case diagnosticsCopy = "diagnostics_copy"
    case diagnosticsCrashLogUnavailable = "diagnostics_crash_log_unavailable"
    case diagnosticsVersion = "diagnostics_version"
    case diagnosticsDeleteVersionsConfirm = "diagnostics_delete_versions_confirm"
    case diagnosticsRuntimeHealth = "diagnostics_runtime_health"
    case diagnosticsVolatileCache = "diagnostics_volatile_cache"
    case diagnosticsClearVolatileCache = "diagnostics_clear_volatile_cache"
    case diagnosticsExportBundle = "diagnostics_export_bundle"
    case diagnosticsNoRecentLogs = "diagnostics_no_recent_logs"
    // MARK: - Adaptive Workspace (Android large screens)
    case adaptiveConnectHubDetail = "adaptive_connect_hub_detail"
    case adaptiveConnectHubTitle = "adaptive_connect_hub_title"
    case notificationsLockScreenHideTitle = "notifications_lock_screen_hide_title"
    case notificationsLockScreenHideDetail = "notifications_lock_screen_hide_detail"
    case notificationsAgentAlertsTitle = "notifications_agent_alerts_title"
    case notificationsAgentScopeAll = "notifications_agent_scope_all"
    case notificationsAgentScopeAllDetail = "notifications_agent_scope_all_detail"
    case notificationsAgentScopeOwned = "notifications_agent_scope_owned"
    case notificationsAgentScopeOwnedDetail = "notifications_agent_scope_owned_detail"
    case notificationsAgentScopeUpdateHost = "notifications_agent_scope_update_host"
    case notificationsGenericBotReply = "notifications_generic_bot_reply"
    case notificationsGenericNeedsAttention = "notifications_generic_needs_attention"
    case notificationsGenericTurnFinished = "notifications_generic_turn_finished"
    case notificationsGenericTurnFailed = "notifications_generic_turn_failed"
    case settingsHostSettingNotSaved = "settings_host_setting_not_saved"
    case adaptiveCopyPrFailure = "adaptive_copy_pr_failure"
    case adaptiveCopyPrSuccess = "adaptive_copy_pr_success"
    case adaptiveCopyThreadFailure = "adaptive_copy_thread_failure"
    case adaptiveCopyThreadSuccess = "adaptive_copy_thread_success"
    case adaptiveCopyTryAgain = "adaptive_copy_try_again"
    case adaptiveEmptyPullRequestDetail = "adaptive_empty_pull_request_detail"
    case adaptiveEmptyPullRequestTitle = "adaptive_empty_pull_request_title"
    case adaptiveEmptySettingDetail = "adaptive_empty_setting_detail"
    case adaptiveEmptySettingTitle = "adaptive_empty_setting_title"
    case adaptiveEmptyThreadDetail = "adaptive_empty_thread_detail"
    case adaptiveEmptyThreadTitle = "adaptive_empty_thread_title"
    case adaptivePendingBadge = "adaptive_pending_badge"
    case adaptiveRailClose = "adaptive_rail_close"
    case adaptiveRailNavigation = "adaptive_rail_navigation"
    case adaptiveScanQrCode = "adaptive_scan_qr_code"
    // MARK: - Command Palette
    case paletteAddProject = "palette_add_project"
    case paletteAppearance = "palette_appearance"
    case paletteArchivedThreads = "palette_archived_threads"
    case paletteClose = "palette_close"
    case paletteCopyReference = "palette_copy_reference"
    case paletteCopyThreadId = "palette_copy_thread_id"
    case paletteGoToFile = "palette_go_to_file"
    case paletteHintBranch = "palette_hint_branch"
    case paletteHintEnvironment = "palette_hint_environment"
    case paletteHintProject = "palette_hint_project"
    case paletteInMessages = "palette_in_messages"
    case paletteManageEnvironments = "palette_manage_environments"
    case paletteNewThreadIn = "palette_new_thread_in"
    case paletteNewThreadInProject = "palette_new_thread_in_project"
    case paletteNoResults = "palette_no_results"
    case paletteOpenMemory = "palette_open_memory"
    case paletteOpenNotes = "palette_open_notes"
    case paletteOpenSettings = "palette_open_settings"
    case paletteOpenTerminal = "palette_open_terminal"
    case paletteReviewChanges = "palette_review_changes"
    case paletteScheduledTasks = "palette_scheduled_tasks"
    case paletteSearchFailed = "palette_search_failed"
    case paletteSearchLabel = "palette_search_label"
    case paletteSearchPlaceholder = "palette_search_placeholder"
    case paletteSearching = "palette_searching"
    case paletteSearchingMessages = "palette_searching_messages"
    case paletteUntitledThread = "palette_untitled_thread"
    case paletteUsage = "palette_usage"
    // MARK: - Scheduled Tasks & GOAT Bot Routines (R16-17)
    case scheduledTasksWebhookSigningSecretTitle = "scheduled_tasks_webhook_signing_secret_title"
    case scheduledTasksWebhookSecretOnceWarning = "scheduled_tasks_webhook_secret_once_warning"
    case scheduledTasksCopySecret = "scheduled_tasks_copy_secret"
    case scheduledTasksRotateSigningSecret = "scheduled_tasks_rotate_signing_secret"
    case scheduledTasksRotateSigningSecretTitle = "scheduled_tasks_rotate_signing_secret_title"
    case scheduledTasksRotateSigningSecretDetail = "scheduled_tasks_rotate_signing_secret_detail"
    case scheduledTasksRotateSigningSecretFailed = "scheduled_tasks_rotate_signing_secret_failed"
    case scheduledTasksRotateSigningSecretAlreadyRevealed = "scheduled_tasks_rotate_signing_secret_already_revealed"
    case scheduledTasksFixedContextNote = "scheduled_tasks_fixed_context_note"
    case scheduledTasksWebhookScheduleReadOnly = "scheduled_tasks_webhook_schedule_read_only"
    // MARK: - GOAT Bot routines (RN MobileBotRoutines.tsx)
    case goatBotRoutineDeleteTitle = "goat_bot_routine_delete_title"
    case goatBotRoutineDeleteFailed = "goat_bot_routine_delete_failed"
    case goatBotRoutineRotateFromEdit = "goat_bot_routine_rotate_from_edit"

    /// Canonical English fallback value used if the key is absent from the active bundle table.
    public var defaultValue: String {
        switch self {
        case .genuiPreparing: return "Preparing"
        case .genuiDismissed: return "Dismissed"
        case .genuiRestore: return "Restore"
        case .genuiDismiss: return "Dismiss"
        case .genuiCopied: return "Copied"
        case .genuiCopy: return "Copy"
        case .genuiReset: return "Reset"
        case .genuiShow: return "Show"
        case .genuiHide: return "Hide"
        case .tabBots: return "Bots"
        case .tabThreads: return "Threads"
        case .tabInbox: return "Inbox"
        case .tabLibrary: return "Library"
        case .actionNewThread: return "New thread"
        case .actionPairMachine: return "Pair machine"
        case .actionOpenAccount: return "Account and connections"
        case .actionBack: return "Back"
        case .actionSend: return "Send"
        case .actionCancel: return "Cancel"
        case .actionSave: return "Save"
        case .actionDelete: return "Delete"
        case .actionRetry: return "Retry"
        case .actionRefresh: return "Refresh"
        case .actionSearch: return "Search"
        case .actionCopy: return "Copy"
        case .actionShare: return "Share"
        case .actionClose: return "Close"
        case .actionDone: return "Done"
        case .actionEdit: return "Edit"
        case .actionAdd: return "Add"
        case .actionRemove: return "Remove"
        case .actionConfirm: return "Confirm"
        case .actionContinue: return "Continue"
        case .actionConnect: return "Connect"
        case .actionDisconnect: return "Disconnect"
        case .actionDismiss: return "Dismiss"
        case .actionUndo: return "Undo"
        case .actionOpen: return "Open"
        case .actionApply: return "Apply"
        case .commonLoading: return "Loading"
        case .commonOffline: return "Offline"
        case .commonOnline: return "Online"
        case .commonError: return "Error"
        case .commonCopied: return "Copied"
        case .commonSaved: return "Saved"
        case .commonAll: return "All"
        case .commonNone: return "None"
        case .commonUnknown: return "Unknown"
        case .commonToday: return "Today"
        case .commonYesterday: return "Yesterday"
        case .commonJustNow: return "just now"
        case .commonActive: return "Active"
        case .commonCurrent: return "Current"
        case .errorGeneric: return "An error occurred."
        case .errorWithMessage: return "Error: %@"
        case .errorAccessDenied: return "Access denied"
        case .errorExpired: return "Expired"
        case .errorFailed: return "Failed"
        case .errorComputerOffline: return "Computer offline"
        case .errorHostUnreachable: return "Computer is unreachable or asleep"
        case .errorCheckConnection: return "Check your host connection and try again."
        case .errorRequestTimedOut: return "Request timed out."
        case .errorNotFound: return "Not found"
        case .threadsTitle: return "Threads"
        case .threadsSearchPlaceholder: return "Search threads"
        case .threadsAllHosts: return "All hosts"
        case .threadsPinned: return "Pinned"
        case .threadsArchived: return "Archived"
        case .threadsArchivedTitle: return "Archived threads"
        case .threadsArchivedCount: return "Archived (%lld)"
        case .threadsUnread: return "Unread"
        case .threadsEmpty: return "No threads yet"
        case .threadsOpen: return "Open thread"
        case .threadsArchive: return "Archive"
        case .threadsUnarchive: return "Unarchive"
        case .threadsPin: return "Pin"
        case .threadsUnpin: return "Unpin"
        case .threadsLoadMore: return "Load more"
        case .threadsLatest: return "Latest"
        case .threadsOnHost: return "Thread on %@"
        case .threadsStreamingResponse: return "Streaming response"
        case .botsTitle: return "Bots"
        case .botsAll: return "All bots"
        case .botsShared: return "Shared"
        case .botsNew: return "New bot"
        case .botsAddCustom: return "Add custom bot"
        case .botsActivity: return "Bot activity"
        case .botsNameLabel: return "Bot: %@"
        case .botsBindingsCount: return "Bot bindings (%lld)"
        case .botsAlertsOnHost: return "Bot alerts on %@"
        case .botsQuickPrompt: return "Quick prompt"
        case .botsQuickStarters: return "Quick starters"
        case .botsStatusIdle: return "Idle"
        case .botsStatusRunning: return "Running"
        case .inboxTitle: return "Inbox"
        case .inboxNeedsYou: return "Needs you"
        case .inboxSnoozed: return "Snoozed"
        case .inboxApprove: return "Approve"
        case .inboxDeny: return "Deny"
        case .inboxAnswer: return "Answer"
        case .inboxAnswerToContinue: return "Answer to continue"
        case .inboxSnooze: return "Snooze"
        case .inboxUnsnooze: return "Unsnooze"
        case .inboxMarkRead: return "Mark read"
        case .inboxMarkAllRead: return "Mark all read"
        case .inboxApprovalNeeded: return "Approval needed"
        case .inboxApprovalNeededOnHost: return "Approval needed on %@."
        case .inboxAwaitingApproval: return "Awaiting approval"
        case .inboxWriteAnswerPlaceholder: return "Write an answer…"
        case .inboxInspectLiveRun: return "Inspect live run"
        case .inboxRequiresBiometric: return "Requires Face ID"
        case .libraryTitle: return "Library"
        case .libraryWorkspaceTitle: return "Workspace library"
        case .libraryConnectedMachines: return "Connected machines"
        case .libraryConnected: return "Connected"
        case .libraryClearCache: return "Clear Cache"
        case .libraryClearCaches: return "Clear caches"
        case .libraryClearCachedDataSize: return "Clear %@ of cached data"
        case .librarySwitchManage: return "Switch / Manage"
        case .libraryNoPairedMachines: return "No paired machines yet. Pair a computer to sync bots and threads."
        case .pairingTitle: return "Pair a GOAT 2 host"
        case .pairingAddHost: return "Add host"
        case .pairingScanQr: return "Scan QR code"
        case .pairingPasteLink: return "Paste pairing link"
        case .pairingCodeLabel: return "Pairing code"
        case .pairingCodeValue: return "Code: %@"
        case .pairingExpired: return "Pairing link or code expired"
        case .pairingCheckingStatus: return "Checking pairing status…"
        case .pairingCancel: return "Cancel pairing"
        case .pairingConnectViaLink: return "Connect via link"
        case .pairingConnectWithCode: return "Connect with code"
        case .pairingRemoveHost: return "Remove host"
        case .pairingRetryMigration: return "Retry migration"
        case .composerPlaceholder: return "Reply, @mention, or /command"
        case .composerStop: return "Stop"
        case .composerAttachments: return "Attachments"
        case .composerAttachFile: return "Attach file"
        case .composerSettingsTitle: return "Composer Settings"
        case .composerOfflineOutbox: return "Offline · Outbox"
        case .composerCancelQueued: return "Cancel queued message"
        case .composerCopyCodeBlock: return "Copy code block"
        case .composerQueuedNotice: return "Your message waits and runs after the current turn finishes."
        case .composerQueueFailed: return "Could not queue message. Try again."
        case .modelPickerModel: return "Model"
        case .modelPickerChooseModel: return "Choose model"
        case .modelPickerEffort: return "Effort"
        case .modelPickerReasoningEffort: return "Reasoning effort"
        case .modelPickerExecutionMode: return "Execution mode"
        case .modelPickerRuntimeMode: return "Runtime mode"
        case .modelPickerProvider: return "Provider"
        case .modelPickerAllProviders: return "All providers"
        case .modelPickerDefault: return "Default"
        case .modelPickerBackupModels: return "Backup models"
        case .modelPickerEffortLow: return "Low"
        case .modelPickerEffortMedium: return "Medium"
        case .modelPickerEffortHigh: return "High"
        case .usageTitle: return "Usage"
        case .usageTokens: return "Tokens"
        case .usageCachedInput: return "Cached input"
        case .usageCacheRead: return "Cache read"
        case .usageCacheWrite: return "Cache write"
        case .usageCacheSavings: return "Cache savings"
        case .usageCost: return "Cost"
        case .usageSession: return "Session"
        case .usageAcrossSessions: return "Across %lld sessions"
        case .usageCachedCopyTime: return "Cached copy · %@"
        case .usageResetsTime: return "Resets %@"
        case .usageContextWindow: return "Context window"
        case .diffTitle: return "Diff Viewer"
        case .diffCopyHunk: return "Copy hunk"
        case .diffRefresh: return "Refresh diff"
        case .diffNoChanges: return "No changes"
        case .diffBinaryBadge: return "Binary"
        case .diffUnified: return "Unified"
        case .diffSplit: return "Split"
        case .diffFilesChangedCount: return "Files changed: %lld"
        case .filesTitle: return "Files"
        case .filesRefresh: return "Refresh files"
        case .filesSearchPlaceholder: return "Search files"
        case .filesCopyPath: return "Copy path"
        case .filesTooLargePreview: return "Retained original is too large to preview."
        case .filesClosePreview: return "Close file preview"
        case .filesEmptyDirectory: return "Empty directory"
        case .terminalTitle: return "Terminal"
        case .terminalCommand: return "Command"
        case .terminalNewSession: return "New terminal session"
        case .terminalClearScrollback: return "Clear scrollback"
        case .terminalScrollbackCleared: return "Scrollback cleared. Enter a command below."
        case .terminalKillSession: return "Kill Session"
        case .terminalRunCommandPlaceholder: return "Run shell command…"
        case .terminalRun: return "Run"
        case .prTitle: return "Pull requests"
        case .prStatusOpen: return "Open"
        case .prStatusMerged: return "Merged"
        case .prStatusClosed: return "Closed"
        case .prStatusDraft: return "Draft"
        case .prChecksPassed: return "Checks passed"
        case .prChecksFailed: return "Checks failed"
        case .prMerge: return "Merge"
        case .prActions: return "Actions"
        case .prApproveAndSend: return "Approve & send"
        case .prRefreshBeforeMerge: return "Refresh the stack before merging."
        case .prRequestChanges: return "Request changes"
        case .prNoChecks: return "No check runs reported yet."
        case .prNoComments: return "No review comments yet."
        case .gitwriteTitle: return "Git Write"
        case .gitwriteBranch: return "Branch"
        case .gitwriteWorktree: return "Worktree"
        case .gitwriteCreateWorktree: return "Create worktree"
        case .gitwriteCommit: return "Commit"
        case .gitwriteCommitMessage: return "Commit message"
        case .gitwriteDiscardChanges: return "Discard changes"
        case .gitwriteBranchesWorktrees: return "Branches & Worktrees"
        case .gitwriteSwitchBranch: return "Switch branch"
        case .gitwriteCreateBranch: return "Create branch"
        case .gitwriteAmendCommit: return "Amend previous commit"
        case .gitwriteStagedChanges: return "Staged changes"
        case .gitwriteWorkingTree: return "Working tree"
        case .gitwriteApplyingChange: return "Applying Git change…"
        case .notesTitle: return "Notes"
        case .notesPreview: return "Preview"
        case .notesDelete: return "Delete note"
        case .notesEmpty: return "No notes yet"
        case .notesNew: return "New note"
        case .notesTitlePlaceholder: return "Note title"
        case .notesBodyPlaceholder: return "Markdown body"
        case .notesAddTag: return "Add tag"
        case .notesRevisionConflict: return "Revision conflict detected"
        case .notesNothingToPreview: return "Nothing to preview yet."
        case .memoryTitle: return "Memory"
        case .memoryPlural: return "Memories"
        case .memoryRefresh: return "Refresh memory"
        case .memoryReadOnly: return "Read-only"
        case .memoryEdit: return "Edit memory"
        case .memoryFieldTitle: return "Title"
        case .memorySearchPlaceholder: return "Search memory"
        case .memoryIncompleteSearch: return "Incomplete memory search"
        case .memoryRetryScan: return "Retry scan"
        case .memoryTagsLabel: return "Tags"
        case .mediaStudioTitle: return "Media Studio"
        case .mediaStudioPrompt: return "Prompt"
        case .mediaStudioGenerate: return "Generate"
        case .mediaStudioKindImage: return "Image"
        case .mediaStudioKindVideo: return "Video"
        case .mediaStudioKindAudio: return "Audio"
        case .mediaStudioAspectRatio: return "Aspect ratio"
        case .mediaStudioGenerating: return "Generating…"
        case .mediaStudioGallery: return "Gallery"
        case .mediaStudioActiveJobs: return "Active jobs"
        case .mediaStudioAssetPreview: return "Asset Preview"
        case .mediaStudioDeleteAsset: return "Delete Asset"
        case .settingsTitle: return "Settings"
        case .settingsAppearance: return "Appearance"
        case .settingsThemeLight: return "Light"
        case .settingsThemeDark: return "Dark"
        case .settingsThemeSystem: return "System"
        case .settingsLanguage: return "Language"
        case .settingsPrivacy: return "Privacy"
        case .settingsAccount: return "Account"
        case .settingsSignOut: return "Sign out"
        case .settingsSignIn: return "Sign in"
        case .settingsInterface: return "Interface"
        case .settingsOptions: return "Options"
        case .settingsDecisions: return "Decisions"
        case .settingsLockScreenPrivacy: return "Lock-screen privacy"
        case .settingsProtectedApps: return "Protected apps"
        case .settingsPrivacyAndSecurity: return "Privacy & Security"
        case .machinesTitle: return "Machines"
        case .machinesAll: return "All machines"
        case .machinesChoose: return "Choose a machine"
        case .machinesHome: return "Home"
        case .machinesReconnect: return "Reconnect"
        case .machinesForget: return "Forget"
        case .machinesConnecting: return "Connecting…"
        case .machinesConnectionsTitle: return "Machines & Connections"
        case .machinesSetHome: return "Set Home"
        case .machinesReAdd: return "Re-add"
        case .machinesRecentlyForgotten: return "Recently forgotten"
        case .fleetTitle: return "Fleet"
        case .fleetControlTitle: return "Bot & Fleet Control"
        case .fleetRunNow: return "Run now"
        case .fleetPause: return "Pause"
        case .fleetResume: return "Resume"
        case .fleetSchedule: return "Schedule"
        case .fleetScheduledTasks: return "Scheduled tasks"
        case .fleetLoadTasksFailed: return "Could not load scheduled tasks."
        case .fleetLastRun: return "Last run"
        case .fleetActiveBots: return "Active Bots"
        case .fleetScheduledRuns: return "Scheduled Runs"
        case .notificationsTitle: return "Notifications"
        case .notificationsAllow: return "Allow notifications"
        case .notificationsEnable: return "Enable notifications"
        case .notificationsSystemSettingsHint: return "Allow notifications for GOAT in system settings."
        case .notificationsQuietHours: return "Quiet hours"
        case .notificationsBypassQuietHours: return "Needs you bypasses quiet hours"
        case .notificationsDeliveryQuietHours: return "Delivery & quiet hours"
        case .notificationsEmpty: return "No notifications"
        case .diagnosticsTitle: return "Diagnostics"
        case .diagnosticsCopy: return "Copy diagnostics"
        case .diagnosticsCrashLogUnavailable: return "Crash log unavailable"
        case .diagnosticsVersion: return "Version"
        case .diagnosticsDeleteVersionsConfirm: return "Delete %1$@ and its %2$lld versions?"
        case .diagnosticsRuntimeHealth: return "Runtime & Connection Health"
        case .diagnosticsVolatileCache: return "Volatile Cache & Storage"
        case .diagnosticsClearVolatileCache: return "Clear Volatile Cache"
        case .diagnosticsExportBundle: return "Export Bundle"
        case .diagnosticsNoRecentLogs: return "No recent diagnostic log entries."
        case .adaptiveConnectHubDetail: return "Scan the QR code your hub shows to see its sessions here."
        case .adaptiveConnectHubTitle: return "Connect your hub"
        case .notificationsLockScreenHideTitle: return "Hide message content on lock screen"
        case .notificationsLockScreenHideDetail: return "Alerts on this device show only GOAT and the kind of update. Turn off to show thread names and message previews."
        case .notificationsAgentAlertsTitle: return "Alerts from agents"
        case .notificationsAgentScopeAll: return "All agents"
        case .notificationsAgentScopeAllDetail: return "Your threads, your bots and agents others share with you."
        case .notificationsAgentScopeOwned: return "Only my agents"
        case .notificationsAgentScopeOwnedDetail: return "Only your own threads and your own bots."
        case .notificationsAgentScopeUpdateHost: return "Update this computer to choose which agents alert you."
        case .settingsHostSettingNotSaved: return "The computer did not save the setting."
        case .notificationsGenericBotReply: return "New bot reply"
        case .notificationsGenericNeedsAttention: return "Needs your attention"
        case .notificationsGenericTurnFinished: return "Turn finished"
        case .notificationsGenericTurnFailed: return "Turn failed"
        case .adaptiveCopyPrFailure: return "Failed to copy PR link"
        case .adaptiveCopyPrSuccess: return "PR link copied"
        case .adaptiveCopyThreadFailure: return "Failed to copy thread"
        case .adaptiveCopyThreadSuccess: return "Thread copied"
        case .adaptiveCopyTryAgain: return "Try again."
        case .adaptiveEmptyPullRequestDetail: return "Choose a pull request from the sidebar to review it."
        case .adaptiveEmptyPullRequestTitle: return "Select a pull request"
        case .adaptiveEmptySettingDetail: return "Choose a page from the sidebar."
        case .adaptiveEmptySettingTitle: return "Select a setting"
        case .adaptiveEmptyThreadDetail: return "Choose a thread from the sidebar or start a new thread."
        case .adaptiveEmptyThreadTitle: return "Select a thread"
        case .adaptivePendingBadge: return "%lld pending"
        case .adaptiveRailClose: return "Close"
        case .adaptiveRailNavigation: return "Navigation"
        case .adaptiveScanQrCode: return "Scan QR code"
        case .paletteAddProject: return "Add project"
        case .paletteAppearance: return "Appearance"
        case .paletteArchivedThreads: return "Archived threads"
        case .paletteClose: return "Close command palette"
        case .paletteCopyReference: return "Copy PR link or thread"
        case .paletteCopyThreadId: return "Copy thread ID"
        case .paletteGoToFile: return "Go to file"
        case .paletteHintBranch: return "Branch"
        case .paletteHintEnvironment: return "Environment"
        case .paletteHintProject: return "Project"
        case .paletteInMessages: return "In messages"
        case .paletteManageEnvironments: return "Manage environments"
        case .paletteNewThreadIn: return "New thread in…"
        case .paletteNewThreadInProject: return "New thread in %@"
        case .paletteNoResults: return "No results"
        case .paletteOpenMemory: return "Open memory"
        case .paletteOpenNotes: return "Open notes"
        case .paletteOpenSettings: return "Open settings"
        case .paletteOpenTerminal: return "Open terminal"
        case .paletteReviewChanges: return "Review changes"
        case .paletteScheduledTasks: return "Scheduled tasks"
        case .paletteSearchFailed: return "Couldn't search messages"
        case .paletteSearchLabel: return "Search commands, projects, and threads"
        case .paletteSearchPlaceholder: return "Search commands, projects, and threads…"
        case .paletteSearching: return "Searching…"
        case .paletteSearchingMessages: return "Searching messages…"
        case .paletteUntitledThread: return "Untitled thread"
        case .paletteUsage: return "Usage"
        case .scheduledTasksWebhookSigningSecretTitle: return "Webhook signing secret"
        case .scheduledTasksWebhookSecretOnceWarning: return "This secret will not be shown again. Copy it now."
        case .scheduledTasksCopySecret: return "Copy secret"
        case .scheduledTasksRotateSigningSecret: return "Rotate signing secret"
        case .scheduledTasksRotateSigningSecretTitle: return "Rotate signing secret?"
        case .scheduledTasksRotateSigningSecretDetail: return "Senders using the current secret are refused immediately."
        case .scheduledTasksRotateSigningSecretFailed: return "Could not rotate signing secret"
        case .scheduledTasksRotateSigningSecretAlreadyRevealed: return "This rotation already happened. Rotate again for a new secret."
        case .scheduledTasksFixedContextNote: return "Runs with the bound thread's model and folder, or this machine's default model in the project folder."
        case .scheduledTasksWebhookScheduleReadOnly: return "This host supports rotating this webhook's URL, but not editing its schedule."
        case .goatBotRoutineDeleteTitle: return "Delete routine?"
        case .goatBotRoutineDeleteFailed: return "Couldn't delete this routine: %@"
        case .goatBotRoutineRotateFromEdit: return "Rotate its signing secret from Edit."
        }
    }
}

/// Strongly-typed localization, fallback-safe lookup, and locale-aware Korean typography helper
/// enforcing `DESIGN.md` (`FE-TYPO-FLOOR-01`, `INV-07`, Korean bold/emphasis weight `>= 600`).
public enum GoatL10n {
    /// Minimum readable typography floor across Desktop & Mobile (`12pt`, `FE-TYPO-FLOOR-01`).
    public static let minimumReadableFontSize: CGFloat = 12

    /// Canonical resource bundle containing compiled `Resources/Localizable.xcstrings` tables.
    public static var resourceBundle: Bundle { .module }

    private static let missingKeySentinel = "\u{0000}__GOAT_L10N_MISSING__\u{0000}"
    private static let activeLocaleLock = OSAllocatedUnfairLock<Locale>(initialState: Locale(identifier: GoatSupportedLocale.defaultLocale.rawValue))
    private static let lprojBundleCache = OSAllocatedUnfairLock<[String: Bundle]>(initialState: [:])

    // MARK: - Active App Locale

    /// Active app locale synchronized from `SettingsPreferences.app.document.resolvedLanguage`.
    public static var activeLocale: Locale {
        activeLocaleLock.withLock { $0 }
    }

    /// Updates the active app locale used when callers omit an explicit `locale`.
    public static func setActiveLocale(_ locale: Locale) {
        activeLocaleLock.withLock { $0 = locale }
    }

    /// Synchronizes `activeLocale` without redundant writes when already matching.
    @discardableResult
    public static func syncActiveLocaleIfNeeded(_ locale: Locale) -> Bool {
        activeLocaleLock.withLock { current in
            guard current.identifier != locale.identifier else { return false }
            current = locale
            return true
        }
    }

    /// Resolves a stored language preference (`"system"`, `"en"`, `"ko"`, `"pt-BR"`, etc.) to a `Locale`
    /// matching RN `resolveLocaleSelection` (`packages/goat2-client/src/shared/locales.ts:43-53`).
    public static func resolveAppLocale(
        preference: String,
        systemLocales: [String] = Locale.preferredLanguages
    ) -> Locale {
        let trimmed = preference.trimmingCharacters(in: .whitespacesAndNewlines)
        if let exact = GoatSupportedLocale.allCases.first(where: { $0.rawValue.caseInsensitiveCompare(trimmed) == .orderedSame }) {
            return Locale(identifier: exact.rawValue)
        }
        for tag in systemLocales {
            if let matched = matchSupportedSystemLocale(tag) {
                return Locale(identifier: matched.rawValue)
            }
        }
        return Locale(identifier: GoatSupportedLocale.defaultLocale.rawValue)
    }

    private static func matchSupportedSystemLocale(_ tag: String) -> GoatSupportedLocale? {
        let normalized = tag
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "_", with: "-")
            .lowercased()
        guard !normalized.isEmpty else { return nil }
        if let exact = GoatSupportedLocale.allCases.first(where: { $0.rawValue.lowercased() == normalized }) {
            return exact
        }
        let parts = normalized.split(separator: "-").map(String.init)
        // RN `TRADITIONAL_CHINESE`: our `zh` catalog is Simplified, so Traditional tags do not match `zh`.
        if parts.first == "zh", parts.count >= 2, ["hant", "tw", "hk", "mo"].contains(parts[1]) {
            return nil
        }
        if let language = parts.first {
            if let byLanguage = GoatSupportedLocale.allCases.first(where: { $0.rawValue.lowercased() == language }) {
                return byLanguage
            }
            if language == "pt", parts.contains("br") {
                return .ptBR
            }
        }
        return nil
    }

    // MARK: - Strongly-Typed Lookup

    /// Fallback-safe lookup for a strongly-typed `GoatL10nKey`.
    /// Never returns an empty string, internal sentinel, or raw key when a fallback is available.
    /// Rejects blank/whitespace or raw-key custom `fallback` overrides in favor of `key.defaultValue`.
    public static func string(
        _ key: GoatL10nKey,
        locale: Locale? = nil,
        bundle: Bundle = GoatL10n.resourceBundle,
        tableName: String? = nil,
        fallback: String? = nil
    ) -> String {
        let effectiveFallback: String
        if let fallback {
            let trimmedFallback = fallback.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmedFallback.isEmpty && trimmedFallback != key.rawValue {
                effectiveFallback = fallback
            } else {
                effectiveFallback = key.defaultValue
            }
        } else {
            effectiveFallback = key.defaultValue
        }
        return string(
            forKey: key.rawValue,
            defaultValue: effectiveFallback,
            locale: locale,
            bundle: bundle,
            tableName: tableName
        )
    }

    /// Fallback-safe lookup for an arbitrary string key with explicit `defaultValue`.
    public static func string(
        forKey key: String,
        defaultValue: String,
        locale: Locale? = nil,
        bundle: Bundle = GoatL10n.resourceBundle,
        tableName: String? = nil
    ) -> String {
        let effectiveLocale = locale ?? activeLocale
        let resolved = lookupInBundle(
            forKey: key,
            locale: effectiveLocale,
            bundle: bundle,
            tableName: tableName
        )
        let trimmed = resolved.trimmingCharacters(in: .whitespacesAndNewlines)
        if resolved == missingKeySentinel || trimmed.isEmpty || (resolved == key && key != defaultValue) {
            let trimmedDefault = defaultValue.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmedDefault.isEmpty ? key : defaultValue
        }
        return resolved
    }

    private static func lookupInBundle(
        forKey key: String,
        locale: Locale,
        bundle: Bundle,
        tableName: String?
    ) -> String {
        if let lprojBundle = localizedSubbundle(in: bundle, for: locale) {
            let candidate = lprojBundle.localizedString(forKey: key, value: missingKeySentinel, table: tableName)
            if candidate != missingKeySentinel {
                return candidate
            }
        }
        let table = tableName ?? "Localizable"
        if bundle.url(forResource: table, withExtension: "loctable") != nil {
            let resource = LocalizedStringResource(
                String.LocalizationValue(stringLiteral: key),
                table: tableName,
                locale: locale,
                bundle: .atURL(bundle.bundleURL)
            )
            return String(localized: resource)
        }
        return bundle.localizedString(forKey: key, value: missingKeySentinel, table: tableName)
    }

    private static func localizedSubbundle(in bundle: Bundle, for locale: Locale) -> Bundle? {
        let normalizedID = locale.identifier.replacingOccurrences(of: "_", with: "-")
        let languageCode = locale.language.languageCode?.identifier
        let supported = GoatSupportedLocale.resolve(from: locale).rawValue
        var candidates: [String] = []
        for raw in [normalizedID, languageCode, supported] {
            guard let raw, !raw.isEmpty, !candidates.contains(raw) else { continue }
            candidates.append(raw)
        }
        for candidate in candidates {
            let cacheKey = "\(bundle.bundlePath)|\(candidate)"
            if let cached = lprojBundleCache.withLock({ $0[cacheKey] }) {
                return cached
            }
            if let path = bundle.path(forResource: candidate, ofType: "lproj"),
               let subbundle = Bundle(path: path) {
                lprojBundleCache.withLock { $0[cacheKey] = subbundle }
                return subbundle
            }
        }
        return nil
    }

    /// Formats a localized string key with `CVarArg` arguments using the target `locale`.
    public static func format(
        _ key: GoatL10nKey,
        locale: Locale? = nil,
        bundle: Bundle = GoatL10n.resourceBundle,
        tableName: String? = nil,
        _ arguments: any CVarArg...
    ) -> String {
        let effectiveLocale = locale ?? activeLocale
        let template = string(key, locale: effectiveLocale, bundle: bundle, tableName: tableName)
        return String(format: template, locale: effectiveLocale, arguments: arguments)
    }

    /// SwiftUI `LocalizedStringKey` bridge for `Text(...)` surfaces.
    public static func localizedStringKey(_ key: GoatL10nKey) -> LocalizedStringKey {
        LocalizedStringKey(key.rawValue)
    }

    // MARK: - Locale-Aware Korean Typography (DESIGN.md: >= 600 bold/emphasis, tracking 0, >= 12pt floor)

    /// Returns `true` when `locale` uses Korean (`ko`, `ko-KR`, `ko_KR`, etc.).
    public static func isKoreanLocale(_ locale: Locale = .current) -> Bool {
        GoatSupportedLocale.resolve(from: locale).isKorean
    }

    /// Clamps any reading font size to the `DESIGN.md` `12pt` hard floor (`FE-TYPO-FLOOR-01`, `INV-07`).
    public static func clampedFontSize(_ size: CGFloat) -> CGFloat {
        max(size, minimumReadableFontSize)
    }

    /// Resolves font weight per `DESIGN.md`:
    /// - Restricts UI weights to `400` (`.regular`), `500` (`.medium`), and `600` (`.semibold`).
    /// - Promotes Korean emphasis/medium/bold weights to `.semibold` (`>= 600`) so Hangul strokes never wash out.
    public static func fontWeight(
        for baseWeight: Font.Weight,
        locale: Locale = .current
    ) -> Font.Weight {
        let isKorean = isKoreanLocale(locale)
        switch baseWeight {
        case .ultraLight, .thin, .light, .regular:
            return .regular
        case .medium:
            return isKorean ? .semibold : .medium
        case .semibold, .bold, .heavy, .black:
            return .semibold
        default:
            return isKorean ? .semibold : .regular
        }
    }

    /// Numeric CSS-equivalent weight (`400`, `500`, or `600`) matching `fontWeight(for:locale:)`.
    /// Guaranteed `>= 600` for Korean bold/emphasis weights per `DESIGN.md`.
    public static func numericFontWeight(
        for baseWeight: Font.Weight,
        locale: Locale = .current
    ) -> Int {
        switch fontWeight(for: baseWeight, locale: locale) {
        case .regular:
            return 400
        case .medium:
            return 500
        default:
            return 600
        }
    }

    /// Preferred emphasis weight for interactive titles, chrome breadcrumbs, and active rows:
    /// `.semibold` (`600`) in Korean, `.medium` (`500`) in non-Korean locales (`DESIGN.md` §399).
    public static func emphasisWeight(for locale: Locale = .current) -> Font.Weight {
        fontWeight(for: .medium, locale: locale)
    }

    /// Preferred bold/heading weight (`600` / `.semibold`, guaranteed `>= 600` for Korean).
    public static func boldWeight(for locale: Locale = .current) -> Font.Weight {
        fontWeight(for: .semibold, locale: locale)
    }

    /// Returns `0` tracking for Korean body copy (`DESIGN.md` §394 `letter-spacing: 0`) and `baseTracking` otherwise.
    public static func tracking(
        for baseTracking: CGFloat = 0,
        locale: Locale = .current
    ) -> CGFloat {
        isKoreanLocale(locale) ? 0 : baseTracking
    }

    /// Builds a locale-aware system font obeying both the `12pt` hard floor and Korean `>= 600` weight rule.
    public static func font(
        size: CGFloat,
        weight: Font.Weight = .regular,
        design: Font.Design = .default,
        locale: Locale = .current
    ) -> Font {
        Font.system(
            size: clampedFontSize(size),
            weight: fontWeight(for: weight, locale: locale),
            design: design
        )
    }
}

private struct GoatLocalizedFontModifier: ViewModifier {
    @Environment(\.locale) private var locale

    let size: CGFloat
    let weight: Font.Weight
    let design: Font.Design
    let baseTracking: CGFloat

    func body(content: Content) -> some View {
        content
            .font(GoatL10n.font(size: size, weight: weight, design: design, locale: locale))
            .tracking(GoatL10n.tracking(for: baseTracking, locale: locale))
    }
}

public extension View {
    /// Applies a `DESIGN.md`-compliant localized font with `>= 12pt` floor, Korean `>= 600` emphasis,
    /// and zero tracking on Korean copy.
    func goatLocalizedFont(
        size: CGFloat,
        weight: Font.Weight = .regular,
        design: Font.Design = .default,
        tracking: CGFloat = 0
    ) -> some View {
        modifier(
            GoatLocalizedFontModifier(
                size: size,
                weight: weight,
                design: design,
                baseTracking: tracking
            )
        )
    }
}
