package si.goat.mobile.features.threads

import androidx.compose.ui.graphics.Color
import java.util.Locale
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.theme.GoatColorTokens

/**
 * Canonical GOAT 2 child-thread classification distinguishing **Subagents** (서브에이전트) from
 * **Launched Subthreads** (하위 스레드) and **Side Chats** (사이드 챗).
 *
 * Ground-truth sources:
 * - `crates/goat2-contracts/src/card.rs:798-808` (`parent`, `launched_by`, `side_chat_of`, `kind`)
 * - `packages/shared/src/threadLaunchState.ts:53-86` (`foldsUnderLauncher` vs `isRemoteDelegatedChild`)
 * - `packages/client-runtime/src/state/launchFold.ts:72-97,232-238`
 * - `apps/web/src/sidebar/cardShell.ts:432-446`
 * - `apps/web/src/agents/project.ts:11-16,113-114`
 * - `apps/mobile/src/features/threads/threadListV2LaunchFold.ts:253-257`
 */
enum class ThreadChildKind {
    /**
     * Subagent (`task.create` / `delegate_task` / `parent.threadId` / `lineageRelationship == "subagent"`
     * / `kind == "subagent"` / provider-native `invoke_subagent`).
     */
    SUBAGENT,

    /**
     * Launched child thread (`thread.launch` / `create_threads` / `ssh.thread_launch`):
     * `launchedBy.kind == "launch"` with `via != "delegate_task"` and not subagent lineage.
     */
    SUBTHREAD,

    /** Side chat (`sideChatOf != null`), never misclassified as a subagent or subthread. */
    SIDE_CHAT,
}

/**
 * Resolves the canonical [ThreadChildKind] for a thread row, or `null` for an ordinary top-level
 * user thread (PHIL-02: Default Is Silent — ordinary roots carry no extra badge).
 */
fun resolveThreadChildKind(
    thread: ThreadSummary,
    meta: ThreadListItemMetadata?,
    depth: Int = 0,
): ThreadChildKind? {
    if (meta != null) {
        val isExplicitSubagent = meta.isSubagent ||
            meta.lineageRelationship.equals("subagent", ignoreCase = true)
        if (!isExplicitSubagent && (meta.isSideChat || !meta.sideChatOfThreadId.isNullOrBlank())) {
            return ThreadChildKind.SIDE_CHAT
        }
        val launchedVia = meta.launchedByVia?.trim()?.lowercase().orEmpty()
        val launchedKind = meta.launchedByKind?.trim()?.lowercase().orEmpty()
        val isFork = launchedKind == "fork" || meta.lineageRelationship.equals("fork", ignoreCase = true)
        if (
            isExplicitSubagent ||
            meta.isRemoteDelegatedChild ||
            launchedVia == "delegate_task" ||
            (!meta.directParentThreadId.isNullOrBlank() && !isFork && launchedKind != "launch") ||
            (meta.isWorkerKind && !isFork && launchedKind != "launch")
        ) {
            return ThreadChildKind.SUBAGENT
        }
        val isLaunchedChild =
            (launchedKind == "launch" || (launchedKind.isEmpty() && !meta.rawLaunchedByThreadId.isNullOrBlank())) &&
                launchedVia != "delegate_task" &&
                !isFork
        val hasFoldedLaunchParent = !meta.launchedByThreadId.isNullOrBlank() && !isFork && !meta.launchedByDetached
        if (isLaunchedChild || (depth > 0 && hasFoldedLaunchParent)) {
            return ThreadChildKind.SUBTHREAD
        }
    }
    return if (depth > 0) ThreadChildKind.SUBTHREAD else null
}

/** Structured counts for a parent thread's folded launch/child summary pill. */
data class LaunchGroupKindCounts(
    val totalCount: Int,
    val subthreadCount: Int = 0,
    val subagentCount: Int = 0,
    val attentionCount: Int = 0,
    val workingCount: Int = 0,
) {
    val effectiveSubthreadCount: Int
        get() {
            val known = subthreadCount + subagentCount
            return if (known < totalCount) subthreadCount + (totalCount - known) else subthreadCount
        }
}

/**
 * Formats a parent thread's fold summary pill in English or Korean so users immediately see
 * whether folded rows are Subthreads (하위 스레드), Subagents (서브에이전트), or both.
 *
 * Examples:
 * - EN: `"5 subthreads · 2 working"`, `"2 subagents · 1 needs you"`, `"3 subthreads · 2 subagents · 1 needs you"`
 * - KO: `"하위 스레드 5 · 2개 작업 중"`, `"서브에이전트 2 · 1개 확인 필요"`, `"하위 스레드 3 · 서브에이전트 2 · 1개 확인 필요"`
 */
fun formatLaunchGroupSummary(
    counts: LaunchGroupKindCounts,
    locale: Locale = Locale.US,
): String {
    val isKorean = locale.language.equals("ko", ignoreCase = true)
    val subthreads = counts.effectiveSubthreadCount.coerceAtLeast(0)
    val subagents = counts.subagentCount.coerceAtLeast(0)
    val parts = ArrayList<String>(4)
    if (isKorean) {
        if (subthreads > 0) parts += "하위 스레드 $subthreads"
        if (subagents > 0) parts += "서브에이전트 $subagents"
        if (parts.isEmpty() && counts.totalCount > 0) parts += "하위 스레드 ${counts.totalCount}"
        if (counts.attentionCount > 0) parts += "${counts.attentionCount}개 확인 필요"
        if (counts.workingCount > 0) parts += "${counts.workingCount}개 작업 중"
    } else {
        if (subthreads > 0) parts += "$subthreads ${if (subthreads == 1) "subthread" else "subthreads"}"
        if (subagents > 0) parts += "$subagents ${if (subagents == 1) "subagent" else "subagents"}"
        if (parts.isEmpty() && counts.totalCount > 0) {
            parts += "${counts.totalCount} ${if (counts.totalCount == 1) "subthread" else "subthreads"}"
        }
        if (counts.attentionCount > 0) {
            parts += "${counts.attentionCount} ${if (counts.attentionCount == 1) "needs you" else "need you"}"
        }
        if (counts.workingCount > 0) parts += "${counts.workingCount} working"
    }
    return parts.joinToString(" · ")
}

/** WCAG 2.2 AA (>= 4.5:1) verified color triplet for [ThreadChildKindBadge]. */
data class ThreadChildKindBadgeColors(
    val foreground: Color,
    val container: Color,
    val border: Color,
)

/**
 * Resolves semantic badge colors for [kind] from [GoatColorTokens], preserving clear hue
 * separation between Subagent (violet/indigo `prMerged`) and Subthread (sky/blue `diffHunk`)
 * while keeping WCAG 2.2 AA (>= 4.5:1) contrast in Light and Dark across all 6 palettes.
 */
fun resolveThreadChildKindBadgeColors(
    kind: ThreadChildKind,
    colors: GoatColorTokens,
): ThreadChildKindBadgeColors = when (kind) {
    ThreadChildKind.SUBAGENT -> ThreadChildKindBadgeColors(
        foreground = colors.prMerged,
        container = colors.prMergedSurface,
        border = colors.prMerged.copy(alpha = if (colors.isDark) 0.28f else 0.22f),
    )
    ThreadChildKind.SUBTHREAD -> ThreadChildKindBadgeColors(
        foreground = colors.diffHunkForeground,
        container = colors.diffHunkSurface,
        border = colors.diffHunkForeground.copy(alpha = if (colors.isDark) 0.28f else 0.22f),
    )
    ThreadChildKind.SIDE_CHAT -> ThreadChildKindBadgeColors(
        foreground = colors.foregroundMuted,
        container = colors.groupedCard,
        border = colors.border,
    )
}
