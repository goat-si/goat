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

/**
 * Whether [meta] represents a subagent (`relationshipToParent == "subagent"` in RN
 * `apps/mobile/src/features/threads/threadListV2.ts:380-385`,
 * `packages/client-runtime/src/goat2/shellProjection.ts:384`) that must NEVER appear in the Home
 * Threads List (used only as an invisible owner-chain bridge per `launchFold.ts:95,140-165`).
 *
 * Remote `task.create` children (`isRemoteDelegatedChild == true`, `card.parent == null`) follow
 * RN `packages/shared/src/threadLaunchState.ts:69-85` and `launchFold.ts:75,232-246`.
 */
fun isSubagentExcludedFromThreadsList(meta: ThreadListItemMetadata?): Boolean {
    if (meta == null) return false
    if (meta.isSubagent || meta.lineageRelationship.equals("subagent", ignoreCase = true)) {
        return true
    }
    val launchedKind = meta.launchedByKind?.trim()?.lowercase().orEmpty()
    val launchedVia = meta.launchedByVia?.trim()?.lowercase().orEmpty()
    val isFork = launchedKind == "fork" || meta.lineageRelationship.equals("fork", ignoreCase = true)
    if (!meta.directParentThreadId.isNullOrBlank() && !isFork && launchedKind != "launch") {
        return true
    }
    if (meta.isWorkerKind && !isFork && launchedKind != "launch") {
        return true
    }
    if (launchedVia == "delegate_task" && !meta.isRemoteDelegatedChild) {
        val launcherEnv = meta.rawLaunchedByEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: meta.launchedByEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
        val isCrossMachine = launcherEnv != null &&
            meta.environmentId.isNotBlank() &&
            launcherEnv != meta.environmentId.trim()
        if (!isCrossMachine) return true
    }
    return false
}

/** Structured counts for a parent thread's folded launch summary pill. */
data class LaunchGroupKindCounts(
    val totalCount: Int,
    val subthreadCount: Int = 0,
    val subagentCount: Int = 0,
    val attentionCount: Int = 0,
    val workingCount: Int = 0,
) {
    val effectiveSubthreadCount: Int
        get() = totalCount.coerceAtLeast(0)
}

/**
 * Formats a parent thread's fold summary pill matching RN `launchGroupSummaryText`
 * (`packages/client-runtime/src/state/launchFold.ts:327-337`) in English or Korean:
 * - EN: `"{count} threads · {running} running · {attention} needs you"`
 * - KO: `"스레드 {count} · {running}개 실행 중 · {attention}건 확인 필요"`
 *
 * Never displays subagent counts or `"하위 스레드 X · 서브에이전트 Y"` in the Home Threads List.
 */
fun formatLaunchGroupSummary(
    counts: LaunchGroupKindCounts,
    locale: Locale = Locale.US,
): String {
    val total = counts.totalCount.coerceAtLeast(0)
    val running = counts.workingCount.coerceAtLeast(0)
    val attention = counts.attentionCount.coerceAtLeast(0)
    val isKorean = locale.language.equals("ko", ignoreCase = true)
    val parts = ArrayList<String>(3)
    if (isKorean) {
        if (total > 0) parts += "스레드 $total"
        if (running > 0) parts += "${running}개 실행 중"
        if (attention > 0) parts += "${attention}건 확인 필요"
    } else {
        if (total > 0) parts += "$total ${if (total == 1) "thread" else "threads"}"
        if (running > 0) parts += "$running running"
        if (attention > 0) {
            parts += "$attention ${if (attention == 1) "needs you" else "need you"}"
        }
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
