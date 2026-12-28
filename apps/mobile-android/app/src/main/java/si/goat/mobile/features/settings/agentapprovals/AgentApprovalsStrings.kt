package si.goat.mobile.features.settings.agentapprovals

import android.content.res.Resources
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import java.text.DateFormat
import java.util.Date
import java.util.Locale
import si.goat.mobile.R

/**
 * 9-locale copy mirroring web `settings.agentApprovals` translations,
 * backed by `strings_agent_approvals.xml` across all 9 Android locale resource folders.
 */
internal class AgentApprovalsStrings(
    private val res: Resources,
    val locale: Locale,
) {
    private val isKorean: Boolean = locale.language.equals("ko", ignoreCase = true)

    val title: String get() = res.getString(R.string.agent_approvals_title)
    val description: String get() = res.getString(R.string.agent_approvals_description)
    val openInbox: String get() = res.getString(R.string.agent_approvals_open_inbox)
    val leasesTitle: String get() = res.getString(R.string.agent_approvals_leases_title)
    val standingTitle: String get() = res.getString(R.string.agent_approvals_standing_title)
    val standingDescription: String get() = res.getString(R.string.agent_approvals_standing_description)
    val remoteNote: String get() = res.getString(R.string.agent_approvals_remote_note)
    val receiptsTitle: String get() = res.getString(R.string.agent_approvals_receipts_title)
    val loading: String get() = res.getString(R.string.agent_approvals_loading)
    val loadFailed: String get() = res.getString(R.string.agent_approvals_load_failed)
    val retry: String get() = res.getString(R.string.agent_approvals_retry)
    val emptyTitle: String get() = res.getString(R.string.agent_approvals_empty_title)
    val emptyDetail: String get() = res.getString(R.string.agent_approvals_empty_detail)
    val revoke: String get() = res.getString(R.string.agent_approvals_revoke)
    val revoking: String get() = res.getString(R.string.agent_approvals_revoking)
    val revokeFailed: String get() = res.getString(R.string.agent_approvals_revoke_failed)
    val undo: String get() = res.getString(R.string.agent_approvals_undo)
    val undoing: String get() = res.getString(R.string.agent_approvals_undoing)
    val details: String get() = res.getString(R.string.agent_approvals_details)
    val leaseId: String get() = res.getString(R.string.agent_approvals_lease_id)
    val planHash: String get() = res.getString(R.string.agent_approvals_plan_hash)
    val unverified: String get() = res.getString(R.string.agent_approvals_unverified)
    val targetLabel: String get() = res.getString(R.string.agent_approvals_target_label)
    val scopeLabel: String get() = res.getString(R.string.agent_approvals_scope_label)
    val originLabel: String get() = res.getString(R.string.agent_approvals_origin_label)
    val leaseDurationLabel: String get() = res.getString(R.string.agent_approvals_lease_duration_label)

    fun waiting(count: Int): String = res.getString(R.string.agent_approvals_waiting, count)

    fun riskLabel(risk: ApprovalRiskClass): String = when (risk) {
        ApprovalRiskClass.R1 -> "R1 · ${res.getString(R.string.agent_approvals_risk_r1)}"
        ApprovalRiskClass.R2 -> "R2 · ${res.getString(R.string.agent_approvals_risk_r2)}"
        ApprovalRiskClass.R3 -> "R3 · ${res.getString(R.string.agent_approvals_risk_r3)}"
        ApprovalRiskClass.R4 -> "R4 · ${res.getString(R.string.agent_approvals_risk_r4)}"
    }

    fun timeLeft(compact: String): String {
        val shown = if (isKorean) localizeCompactDuration(compact) else compact
        return res.getString(R.string.agent_approvals_time_left, shown)
    }

    fun leaseDurationValue(compact: String): String =
        if (isKorean) localizeCompactDuration(compact) else compact

    fun onlyBot(bot: String): String = res.getString(R.string.agent_approvals_only_bot, bot)

    fun since(ms: Long): String {
        val date = DateFormat.getDateInstance(DateFormat.MEDIUM, locale).format(Date(ms))
        return res.getString(R.string.agent_approvals_since, date)
    }

    fun decidedAt(ms: Long): String =
        DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT, locale).format(Date(ms))

    fun statusLabel(status: ApprovalReceiptStatus, undo: ApprovalReceiptUndoState?): String {
        if (undo == ApprovalReceiptUndoState.UNDONE) {
            return res.getString(R.string.agent_approvals_status_undone)
        }
        return when (status) {
            ApprovalReceiptStatus.ACCEPTED -> res.getString(R.string.agent_approvals_status_accepted)
            ApprovalReceiptStatus.REJECTED -> res.getString(R.string.agent_approvals_status_rejected)
            ApprovalReceiptStatus.UNKNOWN_OUTCOME -> res.getString(R.string.agent_approvals_status_unknown)
        }
    }

    fun revokeForA11y(target: String): String = res.getString(R.string.agent_approvals_revoke_for, target)

    fun undoForA11y(target: String): String = res.getString(R.string.agent_approvals_undo_for, target)

    fun undoFailed(machine: String): String = res.getString(R.string.agent_approvals_undo_failed, machine)

    fun unknownHint(machine: String): String = res.getString(R.string.agent_approvals_unknown_hint, machine)

    fun showAll(count: Int): String = res.getString(R.string.agent_approvals_show_all, count)

    private fun localizeCompactDuration(compact: String): String = compact
        .replace("h ", "시간 ")
        .replace("m ", "분 ")
        .replace(Regex("h$"), "시간")
        .replace(Regex("m$"), "분")
        .replace(Regex("s$"), "초")
}

@Composable
internal fun rememberAgentApprovalsStrings(): AgentApprovalsStrings {
    val context = LocalContext.current
    val config = LocalConfiguration.current
    val locales = config.locales
    val locale = if (!locales.isEmpty) locales[0] else Locale.getDefault()
    return AgentApprovalsStrings(res = context.resources, locale = locale)
}
