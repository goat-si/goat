package si.goat.mobile.features.settings.agentapprovals

import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalConfiguration
import java.text.DateFormat
import java.util.Date
import java.util.Locale

/** Localized EN/KO copy mirroring `apps/web/src/i18n/translations/{en,ko}/settings.json` (`settings.agentApprovals.*`). */
internal class AgentApprovalsStrings(val isKorean: Boolean, val locale: Locale) {
    val title: String get() = if (isKorean) "에이전트 승인" else "Agent approvals"
    val description: String get() = if (isKorean) {
        "내 답을 기다리는 요청과, 연결된 앱에서 항상 허용한 작업입니다."
    } else {
        "Requests that wait for you, and actions of connected apps that you always allow."
    }
    val openInbox: String get() = if (isKorean) "대기함 열기" else "Open Inbox"
    val leasesTitle: String get() = if (isKorean) "일정 시간 동안 승인됨" else "Approved for a limited time"
    val standingTitle: String get() = if (isKorean) "항상 허용됨" else "Always allowed"
    val standingDescription: String get() = if (isKorean) {
        "연결된 앱의 이 작업은 묻지 않고 실행됩니다. 철회할 때까지 계속 허용됩니다."
    } else {
        "These actions of connected apps run without asking you. They stay allowed until you revoke them."
    }
    val remoteNote: String get() = if (isKorean) {
        "이 작업은 해당 컴퓨터에서 묻지 않고 실행됩니다. 철회하려면 그 컴퓨터에서 설정을 여세요."
    } else {
        "These actions run on that machine without asking. Open Settings on that machine to revoke them."
    }
    val receiptsTitle: String get() = if (isKorean) "최근 결정" else "Recent decisions"
    val loading: String get() = if (isKorean) "승인을 불러오는 중…" else "Reading approvals…"
    val loadFailed: String get() = if (isKorean) "승인을 불러오지 못했습니다." else "The approvals could not be read."
    val retry: String get() = if (isKorean) "다시 시도" else "Retry"
    val emptyTitle: String get() = if (isKorean) "활성 승인 없음" else "No active approvals"
    val emptyDetail: String get() = if (isKorean) {
        "연결된 앱의 요청을 항상 허용하면 여기에 표시됩니다. 도구별 규칙은 커넥터에 있습니다."
    } else {
        "When you always allow a request of a connected app, it appears here. Rules for single tools are in Connectors."
    }
    val revoke: String get() = if (isKorean) "철회" else "Revoke"
    val revoking: String get() = if (isKorean) "철회 중…" else "Revoking…"
    val revokeFailed: String get() = if (isKorean) {
        "철회하지 못했습니다. 아직 허용된 상태일 수 있으니 다시 시도하세요."
    } else {
        "This could not be revoked and may still be active. Try again."
    }
    val undo: String get() = if (isKorean) "실행 취소" else "Undo"
    val undoing: String get() = if (isKorean) "실행 취소 중…" else "Undoing…"
    val details: String get() = if (isKorean) "자세히" else "Details"
    val leaseId: String get() = if (isKorean) "승인 ID" else "Approval ID"
    val planHash: String get() = if (isKorean) "계획 해시" else "Plan hash"
    val unverified: String get() = if (isKorean) {
        "에이전트가 쓴 내용이며 확인되지 않았습니다"
    } else {
        "Written by the agent, not verified"
    }
    val targetLabel: String get() = if (isKorean) "대상" else "Target"
    val scopeLabel: String get() = if (isKorean) "범위" else "Scope"
    val originLabel: String get() = if (isKorean) "출처" else "Origin"
    val leaseDurationLabel: String get() = if (isKorean) "허용 기간" else "Lease duration"

    fun waiting(count: Int): String = if (isKorean) {
        "답을 기다리는 요청: ${count}개"
    } else {
        "Requests waiting for you: $count"
    }

    fun riskLabel(risk: ApprovalRiskClass): String = when (risk) {
        ApprovalRiskClass.R1 -> if (isKorean) "R1 · 낮은 위험" else "R1 · Low risk"
        ApprovalRiskClass.R2 -> if (isKorean) "R2 · 중간 위험" else "R2 · Medium risk"
        ApprovalRiskClass.R3 -> if (isKorean) "R3 · 높은 위험" else "R3 · High risk"
        ApprovalRiskClass.R4 -> if (isKorean) "R4 · 매우 높은 위험" else "R4 · Critical risk"
    }

    fun timeLeft(compact: String): String = if (isKorean) {
        "${localizeCompactDuration(compact)} 남음"
    } else {
        "$compact left"
    }

    fun leaseDurationValue(compact: String): String =
        if (isKorean) localizeCompactDuration(compact) else compact

    fun onlyBot(bot: String): String = if (isKorean) "${bot}만 해당" else "Only for $bot"

    fun since(ms: Long): String {
        val date = DateFormat.getDateInstance(DateFormat.MEDIUM, locale).format(Date(ms))
        return if (isKorean) "${date}부터 허용" else "Allowed since $date"
    }

    fun decidedAt(ms: Long): String =
        DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT, locale).format(Date(ms))

    fun statusLabel(status: ApprovalReceiptStatus, undo: ApprovalReceiptUndoState?): String {
        if (undo == ApprovalReceiptUndoState.UNDONE) {
            return if (isKorean) "실행 취소됨" else "Undone"
        }
        return when (status) {
            ApprovalReceiptStatus.ACCEPTED -> if (isKorean) "수락됨" else "Accepted"
            ApprovalReceiptStatus.REJECTED -> if (isKorean) "거부됨" else "Rejected"
            ApprovalReceiptStatus.UNKNOWN_OUTCOME -> if (isKorean) "결과 알 수 없음" else "Outcome unknown"
        }
    }

    fun revokeForA11y(target: String): String =
        if (isKorean) "승인 철회: $target" else "Revoke approval: $target"

    fun undoForA11y(target: String): String =
        if (isKorean) "실행 취소: $target" else "Undo on $target"

    fun undoFailed(machine: String): String = if (isKorean) {
        "실행을 취소하지 못했습니다. 다시 시도하기 전에 ${machine}의 상태를 확인하세요."
    } else {
        "This could not be undone. Check $machine before you try again."
    }

    fun unknownHint(machine: String): String = if (isKorean) {
        "${machine}에서 결과를 확인해 주지 않았습니다. 다시 시도하기 전에 그 컴퓨터에서 확인하세요."
    } else {
        "$machine did not confirm the result. Check it there before you try again."
    }

    fun showAll(count: Int): String = if (isKorean) "${count}개 모두 보기" else "Show all $count"

    private fun localizeCompactDuration(compact: String): String = compact
        .replace("h ", "시간 ")
        .replace("m ", "분 ")
        .replace(Regex("h$"), "시간")
        .replace(Regex("m$"), "분")
        .replace(Regex("s$"), "초")
}

@Composable
internal fun rememberAgentApprovalsStrings(): AgentApprovalsStrings {
    val locales = LocalConfiguration.current.locales
    val locale = if (!locales.isEmpty) locales[0] else Locale.getDefault()
    return AgentApprovalsStrings(
        isKorean = locale.language.equals("ko", ignoreCase = true),
        locale = locale,
    )
}
