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

    fun remove(locale: Locale = Locale.getDefault()): String = if (isKorean(locale)) "제거" else "Remove"

    fun removing(locale: Locale = Locale.getDefault()): String = if (isKorean(locale)) "제거 중…" else "Removing…"

    fun cancel(locale: Locale = Locale.getDefault()): String = if (isKorean(locale)) "취소" else "Cancel"

    fun removeAccessibility(name: String, locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "$name 제거" else "Remove $name"

    fun removalTitle(force: Boolean, locale: Locale = Locale.getDefault()): String = when {
        force -> if (isKorean(locale)) "그래도 제거할까요?" else "Remove anyway?"
        else -> if (isKorean(locale)) "워크트리를 제거할까요?" else "Remove worktree?"
    }

    fun removalAction(force: Boolean, locale: Locale = Locale.getDefault()): String = when {
        force -> if (isKorean(locale)) "그래도 제거" else "Remove anyway"
        else -> remove(locale)
    }

    /** What the host really does with the folder and its unsaved work (web WorktreeTableSection.tsx removalDescription). */
    fun removalDescription(row: WorktreeInventoryRow, force: Boolean, locale: Locale = Locale.getDefault()): String {
        val ko = isKorean(locale)
        val linked = row.threads.isNotEmpty()
        val path = row.path
        val dirty = row.dirtyCount
        return when {
            row.missing && force -> if (ko) {
                "$path 폴더는 이미 없고, 일부 커밋이 어느 원격이나 브랜치에도 없을 수 있어요. 제거하면 이 저장소에서 없어진 워크트리의 Git 기록을 정리하고, 그 커밋은 저장하지 않아요."
            } else {
                "The folder $path is already gone, and some of its commits may be on no remote and in no branch. Removing it cleans up Git's records of missing worktrees in this repository and does not save those commits."
            }
            row.missing -> if (ko) {
                "$path 폴더는 이미 없어서 옮기거나 저장할 것이 없어요. 이 저장소에서 없어진 워크트리의 Git 기록을 정리해요. 브랜치와 스레드 기록은 그대로 남아요."
            } else {
                "The folder $path is already gone, so nothing is moved or saved: Git's records of missing worktrees in this repository are cleaned up. Branches and thread history are kept."
            }
            !force && linked -> if (ko) {
                "$path 폴더는 GOAT 휴지통 폴더로 옮겨져요. 커밋하지 않은 변경 사항은 먼저 스냅샷으로 저장하니 나중에 스레드에서 워크트리를 복원할 수 있어요. 브랜치와 스레드 기록은 그대로 남아요."
            } else {
                "The folder $path moves to GOAT's trash folder. A snapshot of any uncommitted changes is saved first, and you can restore a worktree from its thread. Branches and thread history are kept."
            }
            !force -> if (ko) {
                "$path 폴더는 GOAT 휴지통 폴더로 옮겨져요. 이 워크트리를 쓰는 스레드가 없어서 스레드에서 복원할 수는 없어요. 커밋하지 않은 변경 사항은(Git이 무시하는 파일 제외) 먼저 저장소의 refs/goat/snapshots/ 아래에 스냅샷으로 저장돼요. 브랜치는 그대로 남아요."
            } else {
                "The folder $path moves to GOAT's trash folder. No thread uses this worktree, so it cannot be restored from one: any uncommitted changes, except files Git ignores, are saved first as a snapshot under refs/goat/snapshots/ in its repository. Branches are kept."
            }
            dirty == 0 && linked -> if (ko) {
                "이 워크트리의 일부 커밋이 어느 원격이나 브랜치에도 없을 수 있어요. 먼저 그 커밋을 담은 스냅샷을 저장하니 나중에 스레드에서 워크트리를 복원할 수 있어요."
            } else {
                "Some of this worktree's commits may be on no remote and in no branch. A snapshot that keeps them is saved first, and you can restore the worktree from its thread."
            }
            dirty == 0 -> if (ko) {
                "이 워크트리의 일부 커밋이 어느 원격이나 브랜치에도 없을 수 있고, 연결된 스레드도 없어요. 먼저 그 커밋을 담은 스냅샷을 저장소의 refs/goat/snapshots/ 아래에 저장하지만, 스레드에서 워크트리를 복원할 수는 없어요."
            } else {
                "Some of this worktree's commits may be on no remote and in no branch, and no thread is linked to it. A snapshot that keeps them is saved first under refs/goat/snapshots/ in its repository, but the worktree cannot be restored from a thread."
            }
            dirty == null && linked -> if (ko) {
                "이 워크트리에 커밋하지 않은 변경 사항이 있어요. 먼저 스냅샷으로 저장하니 나중에 스레드에서 워크트리를 복원할 수 있어요."
            } else {
                "This worktree has uncommitted changes. A snapshot of them is saved first, and you can restore the worktree from its thread."
            }
            dirty == null -> if (ko) {
                "이 워크트리에 커밋하지 않은 변경 사항이 있고 연결된 스레드는 없어요. 변경 사항은 먼저 저장소의 refs/goat/snapshots/ 아래에 스냅샷으로 저장되지만(Git이 무시하는 파일 제외), 스레드에서 워크트리를 복원할 수는 없어요."
            } else {
                "This worktree has uncommitted changes and no linked thread. They are saved first as a snapshot under refs/goat/snapshots/ in its repository (files Git ignores are left out), but the worktree cannot be restored from a thread."
            }
            linked -> if (ko) {
                "이 워크트리에 커밋하지 않은 변경 사항이 ${dirty}개 있어요. 먼저 스냅샷으로 저장하니 나중에 스레드에서 워크트리를 복원할 수 있어요."
            } else {
                "This worktree has ${dirty} uncommitted changes. A snapshot of them is saved first, and you can restore the worktree from its thread."
            }
            else -> if (ko) {
                "이 워크트리에 커밋하지 않은 변경 사항이 ${dirty}개 있고 연결된 스레드는 없어요. 변경 사항은 먼저 저장소의 refs/goat/snapshots/ 아래에 스냅샷으로 저장되지만(Git이 무시하는 파일 제외), 스레드에서 워크트리를 복원할 수는 없어요."
            } else {
                "This worktree has ${dirty} uncommitted changes and no linked thread. They are saved first as a snapshot under refs/goat/snapshots/ in its repository (files Git ignores are left out), but the worktree cannot be restored from a thread."
            }
        }
    }
}
