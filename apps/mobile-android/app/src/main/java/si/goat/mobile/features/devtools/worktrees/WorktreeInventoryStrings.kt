package si.goat.mobile.features.devtools.worktrees

import java.util.Locale

/** EN/KO strings for Worktree Inventory and Thread Workspace Status surfaces. */
object WorktreeInventoryStrings {
    fun isKorean(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.lowercase(Locale.US) == "ko"

    fun title(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "워크트리" else "Worktrees"

    fun filterLabel(filter: WorktreeInventoryFilter, locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) {
            when (filter) {
                WorktreeInventoryFilter.ALL -> "전체"
                WorktreeInventoryFilter.MANAGED -> "관리됨"
                WorktreeInventoryFilter.DIRTY -> "변경됨"
                WorktreeInventoryFilter.CLEANUP_PLANNED -> "정리 예정"
            }
        } else {
            when (filter) {
                WorktreeInventoryFilter.ALL -> "All"
                WorktreeInventoryFilter.MANAGED -> "Managed"
                WorktreeInventoryFilter.DIRTY -> "Dirty"
                WorktreeInventoryFilter.CLEANUP_PLANNED -> "Cleanup"
            }
        }

    fun workspaceStateLabel(state: ThreadWorkspaceState, locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) {
            when (state) {
                ThreadWorkspaceState.PRESENT -> "활성"
                ThreadWorkspaceState.CLEANED -> "정리됨"
                ThreadWorkspaceState.MISSING -> "없음"
                ThreadWorkspaceState.NONE -> "워크트리 없음"
                ThreadWorkspaceState.UNKNOWN -> "알 수 없음"
            }
        } else {
            when (state) {
                ThreadWorkspaceState.PRESENT -> "Present"
                ThreadWorkspaceState.CLEANED -> "Cleaned"
                ThreadWorkspaceState.MISSING -> "Missing"
                ThreadWorkspaceState.NONE -> "No worktree"
                ThreadWorkspaceState.UNKNOWN -> "Unknown"
            }
        }

    fun emptyTitle(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "표시할 워크트리가 없어요" else "No worktrees found"

    fun emptySubtitle(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "필터를 바꾸거나 새로고침해 최신 상태를 확인하세요."
        else "Change the filter or refresh to rescan projects."

    fun mainCheckoutBadge(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "메인 체크아웃" else "Main checkout"

    fun managedBadge(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "GOAT 관리" else "Managed"

    fun cleanupPlannedBadge(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "정리 예정" else "Cleanup planned"

    fun dirtySummary(dirty: Int, locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "변경 ${dirty}개" else "$dirty dirty"

    fun aheadSummary(ahead: Int, locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "앞섬 ${ahead}" else "+$ahead ahead"

    fun snapshotsHeader(count: Int, locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "복원 스냅샷 ($count)" else "Recovery snapshots ($count)"

    fun workspaceStatusTitle(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "워크스페이스 상태" else "Workspace status"

    fun recreatableHint(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "스냅샷 또는 브랜치에서 다시 복원할 수 있어요."
        else "Can be restored from snapshot or branch."

    fun retry(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "다시 시도" else "Retry"

    fun refresh(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "새로고침" else "Refresh"

    fun loading(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "워크트리 불러오는 중..." else "Loading worktrees..."

    fun backContentDescription(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "뒤로" else "Back"

    fun formatBytes(bytes: Long): String {
        val safe = bytes.coerceAtLeast(0L)
        return when {
            safe >= 1_073_741_824L -> String.format(Locale.US, "%.1f GB", safe / 1_073_741_824.0)
            safe >= 1_048_576L -> String.format(Locale.US, "%.1f MB", safe / 1_048_576.0)
            safe >= 1024L -> String.format(Locale.US, "%.1f KB", safe / 1024.0)
            else -> "$safe B"
        }
    }
}
