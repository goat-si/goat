import Foundation

/// Locale-aware feature copy helper for Build 14 real-iPhone Korean parity strings that do not yet
/// have dedicated `GoatL10nKey` enum cases in `Sources/Core/I18n/GoatL10nKey.swift`.
/// Checks `GoatL10n.string(forKey:defaultValue:locale:)` first (so future catalog keys take effect
/// automatically) while keeping `Resources/Localizable.xcstrings` in strict 1:1 parity with
/// `GoatL10nKey.allCases` across all 9 locales.
public enum MobileFeatureL10n {
    public enum Key: String, CaseIterable, Sendable {
        case threadsAllProjects = "threads_all_projects"
        case threadsTerminals = "threads_terminals"
        case threadsPriority = "threads_priority"
        case threadsShelfWorking = "threads_shelf_working"
        case threadsShelfSnoozed = "threads_shelf_snoozed"
        case threadsShelfSettled = "threads_shelf_settled"
        case threadsBotsFoldRunning = "threads_bots_fold_running"
        case threadsUntitled = "threads_untitled"
        case botsSyncingActivity = "bots_syncing_activity"
        case actionTryAgain = "action_try_again"
        case botsManageMachines = "bots_manage_machines"
        case inboxNeedYouCount = "inbox_need_you_count"
        case inboxLoadedCount = "inbox_loaded_count"
        case inboxWithAgentsCount = "inbox_with_agents_count"
        case inboxModeGrouped = "inbox_mode_grouped"
        case inboxModeFocus = "inbox_mode_focus"
        case inboxFilterApprovals = "inbox_filter_approvals"
        case inboxFilterQuestions = "inbox_filter_questions"
        case inboxFilterHandoffs = "inbox_filter_handoffs"
        case inboxFilterSecrets = "inbox_filter_secrets"
        case inboxDecisionHistory = "inbox_decision_history"
        case libraryArtifacts = "library_artifacts"
        case settingsSetupChecklist = "settings_setup_checklist"
        case settingsChecklistHide = "settings_checklist_hide"
        case settingsChecklistShow = "settings_checklist_show"
        case settingsChecklistProgress = "settings_checklist_progress"
        case settingsChecklistAllDone = "settings_checklist_all_done"
        case settingsChecklistPairComputer = "settings_checklist_pair_computer"
        case settingsChecklistVerifyConnection = "settings_checklist_verify_connection"
        case settingsChecklistNotSetUp = "settings_checklist_not_set_up"
        case settingsChecklistNeedsAttention = "settings_checklist_needs_attention"
        case settingsChecklistSkipped = "settings_checklist_skipped"
        case settingsChecklistCollapsed = "settings_checklist_collapsed"
        case settingsChecklistExpanded = "settings_checklist_expanded"
        case machinesChangeMachine = "machines_change_machine"

        public var englishValue: String {
            switch self {
            case .threadsAllProjects: return "All projects"
            case .threadsTerminals: return "Terminals"
            case .threadsPriority: return "Priority"
            case .threadsShelfWorking: return "Working"
            case .threadsShelfSnoozed: return "Snoozed"
            case .threadsShelfSettled: return "Settled"
            case .threadsBotsFoldRunning: return "Bots · %lld running"
            case .threadsUntitled: return "Untitled thread"
            case .botsSyncingActivity: return "Syncing your bots and recent activity."
            case .actionTryAgain: return "Try again"
            case .botsManageMachines: return "Manage machines"
            case .inboxNeedYouCount: return "%lld need you"
            case .inboxLoadedCount: return "%lld loaded"
            case .inboxWithAgentsCount: return "%lld with agents"
            case .inboxModeGrouped: return "Grouped"
            case .inboxModeFocus: return "Focus"
            case .inboxFilterApprovals: return "Approvals"
            case .inboxFilterQuestions: return "Questions"
            case .inboxFilterHandoffs: return "Handoffs"
            case .inboxFilterSecrets: return "Secrets"
            case .inboxDecisionHistory: return "Decision history"
            case .libraryArtifacts: return "Artifacts"
            case .settingsSetupChecklist: return "Setup checklist"
            case .settingsChecklistHide: return "Hide checklist"
            case .settingsChecklistShow: return "Show checklist"
            case .settingsChecklistProgress: return "%1$lld of %2$lld complete"
            case .settingsChecklistAllDone: return "All setup steps complete"
            case .settingsChecklistPairComputer: return "Pair a computer"
            case .settingsChecklistVerifyConnection: return "Verify live connection"
            case .settingsChecklistNotSetUp: return "Not set up"
            case .settingsChecklistNeedsAttention: return "Needs attention"
            case .settingsChecklistSkipped: return "Skipped"
            case .settingsChecklistCollapsed: return "Collapsed"
            case .settingsChecklistExpanded: return "Expanded"
            case .machinesChangeMachine: return "Change machine"
            }
        }

        public var koreanValue: String {
            switch self {
            case .threadsAllProjects: return "전체 프로젝트"
            case .threadsTerminals: return "터미널"
            case .threadsPriority: return "우선순위"
            case .threadsShelfWorking: return "작업 중"
            case .threadsShelfSnoozed: return "스누즈됨"
            case .threadsShelfSettled: return "정리됨"
            case .threadsBotsFoldRunning: return "봇 · %lld개 실행 중"
            case .threadsUntitled: return "제목 없는 스레드"
            case .botsSyncingActivity: return "봇과 최근 활동을 동기화하는 중입니다."
            case .actionTryAgain: return "다시 시도"
            case .botsManageMachines: return "기기 관리"
            case .inboxNeedYouCount: return "%lld건 대기 중"
            case .inboxLoadedCount: return "%lld건 불러옴"
            case .inboxWithAgentsCount: return "에이전트 처리 중 %lld건"
            case .inboxModeGrouped: return "묶어 보기"
            case .inboxModeFocus: return "집중"
            case .inboxFilterApprovals: return "승인"
            case .inboxFilterQuestions: return "질문"
            case .inboxFilterHandoffs: return "인수인계"
            case .inboxFilterSecrets: return "시크릿"
            case .inboxDecisionHistory: return "결정 기록"
            case .libraryArtifacts: return "아티팩트"
            case .settingsSetupChecklist: return "설정 체크리스트"
            case .settingsChecklistHide: return "체크리스트 숨기기"
            case .settingsChecklistShow: return "체크리스트 보기"
            case .settingsChecklistProgress: return "%2$lld개 중 %1$lld개 완료"
            case .settingsChecklistAllDone: return "모든 설정 단계를 마쳤어요"
            case .settingsChecklistPairComputer: return "컴퓨터 페어링"
            case .settingsChecklistVerifyConnection: return "실시간 연결 확인"
            case .settingsChecklistNotSetUp: return "미설정"
            case .settingsChecklistNeedsAttention: return "확인 필요"
            case .settingsChecklistSkipped: return "건너뜀"
            case .settingsChecklistCollapsed: return "접힘"
            case .settingsChecklistExpanded: return "펼쳐짐"
            case .machinesChangeMachine: return "기기 변경"
            }
        }
    }

    public static func string(_ key: Key, locale: Locale = GoatL10n.activeLocale) -> String {
        let fallback = GoatL10n.isKoreanLocale(locale) ? key.koreanValue : key.englishValue
        return GoatL10n.string(forKey: key.rawValue, defaultValue: fallback, locale: locale)
    }

    public static func format(_ key: Key, locale: Locale = GoatL10n.activeLocale, _ count: Int) -> String {
        let template = string(key, locale: locale)
        return String(format: template, locale: locale, Int64(count))
    }

    public static func format(_ key: Key, locale: Locale = GoatL10n.activeLocale, _ first: Int, _ second: Int) -> String {
        let template = string(key, locale: locale)
        return String(format: template, locale: locale, Int64(first), Int64(second))
    }
}
