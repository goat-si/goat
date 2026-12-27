import Foundation

/// Localization for the worktree inventory and thread workspace status.
public enum WorktreeInventoryL10n {
    private static func pick(_ en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func title(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Worktrees", ko: "워크트리", locale: locale)
    }

    public static func close(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(.actionClose, locale: locale)
    }

    public static func refresh(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Refresh", ko: "새로고침", locale: locale)
    }

    public static func loading(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Loading worktrees…", ko: "워크트리 불러오는 중…", locale: locale)
    }

    public static func loadFailedTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Couldn't load worktrees", ko: "워크트리를 불러올 수 없어요", locale: locale)
    }

    public static func emptyTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("No worktrees", ko: "워크트리가 없어요", locale: locale)
    }

    public static func emptyMessage(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Managed and manual worktrees on this host appear here.", ko: "이 호스트의 자동 관리 및 수동 워크트리가 여기에 표시돼요.", locale: locale)
    }

    public static func searchPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Filter by branch or path", ko: "브랜치 또는 경로로 검색", locale: locale)
    }

    public static func threadWorkspaceSection(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Thread workspace", ko: "스레드 워크스페이스", locale: locale)
    }

    public static func snapshotsSection(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Recoverable snapshots", ko: "복구 가능한 스냅샷", locale: locale)
    }

    public static func mainBadge(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Main", ko: "메인", locale: locale)
    }

    public static func manualBadge(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Manual", ko: "수동", locale: locale)
    }

    public static func missingBadge(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Missing", ko: "없음", locale: locale)
    }

    public static func cleanupPlannedBadge(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Scheduled for cleanup", ko: "정리 예정", locale: locale)
    }

    public static func truncatedNotice(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Showing the first portion of a large worktree list.", ko: "목록이 커서 일부 워크트리만 표시해요.", locale: locale)
    }

    public static func restoreWorkspace(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Restore workspace", ko: "워크스페이스 복구", locale: locale)
    }

    public static func workspaceStateLabel(
        _ state: ThreadWorkspaceStateKind,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        switch state {
        case .present: return pick("Present", ko: "사용 가능", locale: locale)
        case .cleaned: return pick("Cleaned", ko: "정리됨", locale: locale)
        case .missing: return pick("Missing", ko: "경로 없음", locale: locale)
        case .none: return pick("No worktree", ko: "워크트리 없음", locale: locale)
        case .unknown(let raw): return raw
        }
    }

    public static func setupIncompleteWarning(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Workspace setup script did not finish.", ko: "워크스페이스 설정 스크립트가 완료되지 않았어요.", locale: locale)
    }

    public static func summaryLine(
        dirtyCount: UInt64?,
        aheadCount: UInt64?,
        threadCount: Int,
        sizeBytes: UInt64?,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        var parts: [String] = []
        if let dirtyCount, dirtyCount > 0 {
            parts.append(pick("\(dirtyCount) modified", ko: "변경 \(dirtyCount)개", locale: locale))
        }
        if let aheadCount, aheadCount > 0 {
            parts.append(pick("\(aheadCount) ahead", ko: "앞섬 \(aheadCount)개", locale: locale))
        }
        if threadCount > 0 {
            parts.append(threadCount == 1
                ? pick("\(threadCount) thread", ko: "스레드 \(threadCount)개", locale: locale)
                : pick("\(threadCount) threads", ko: "스레드 \(threadCount)개", locale: locale))
        }
        if let sizeBytes {
            parts.append(ByteCountFormatter.string(fromByteCount: Int64(min(sizeBytes, UInt64(Int64.max))), countStyle: .file))
        }
        return parts.isEmpty ? pick("Clean", ko: "깨끗함", locale: locale) : parts.joined(separator: " · ")
    }
}
