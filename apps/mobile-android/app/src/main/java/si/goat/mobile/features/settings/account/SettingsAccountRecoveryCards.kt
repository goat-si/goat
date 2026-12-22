package si.goat.mobile.features.settings.account

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.RemoveCircleOutline
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsAccountDeletion
import si.goat.mobile.features.settings.SettingsAccountPlan
import si.goat.mobile.features.settings.SettingsAccountState
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsDeletionStep
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.localizedSettingsText

internal enum class AccountDeletionStepTone { DONE, IN_PROGRESS, FAILED, SKIPPED, PENDING }

internal data class AccountPlanBillingSummary(
    val sectionTitle: String,
    val tierBadge: String,
    val tierHeadline: String,
    val relayStatusLabel: String,
    val relayStatusValue: String,
    val billingNote: String,
    val activeRunsNote: String?,
    val deletionHoldNote: String?,
)

/**
 * Pure domain logic and EN/KO copy for Account/Billing summary and step-by-step pending-deletion
 * recovery cards (Web parity: `AccountSettingsPage.tsx:743-754`, `AccountDeletionPendingCard.tsx`).
 */
internal object AccountRecoveryLogic {
    private val CANONICAL_DELETION_STAGES = listOf(
        "freeze_admissions",
        "delete_remote_account",
        "revoke_devices_and_push",
        "unbind_mesh_account",
        "clear_local_state",
        "disconnect_account_uplinks",
    )

    fun isKo(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.equals("ko", ignoreCase = true)

    fun shouldShowPendingDeletionRecovery(account: SettingsAccountState): Boolean =
        account.statusLoaded && (account.deletionPending || account.deletionInFlight)

    fun shouldShowPlanBillingCard(account: SettingsAccountState): Boolean =
        account.statusLoaded && account.signedIn && !account.deletionPending && !account.deletionInFlight

    fun resolveRecoverySteps(account: SettingsAccountState): List<SettingsDeletionStep> {
        if (account.deletionSteps.isNotEmpty()) return account.deletionSteps
        val fallbackStatus = if (account.deletionInFlight) "in_progress" else "pending"
        return CANONICAL_DELETION_STAGES.map { stage ->
            SettingsDeletionStep(step = stage, status = fallbackStatus, detail = null)
        }
    }

    fun stepTone(rawStatus: String): AccountDeletionStepTone = when (rawStatus.trim().lowercase(Locale.ROOT)) {
        "ok", "done", "completed", "succeeded" -> AccountDeletionStepTone.DONE
        "in_progress", "running" -> AccountDeletionStepTone.IN_PROGRESS
        "failed", "error" -> AccountDeletionStepTone.FAILED
        "skipped" -> AccountDeletionStepTone.SKIPPED
        else -> AccountDeletionStepTone.PENDING
    }

    fun stepLabel(stepId: String, locale: Locale = Locale.getDefault()): String {
        val ko = isKo(locale)
        return when (stepId) {
            "freeze_admissions" -> if (ko) "신규 연결 및 작업 동결" else "Freeze new admissions"
            "delete_remote_account" -> if (ko) "클라우드 계정 삭제" else "Delete cloud account"
            "revoke_devices_and_push" -> if (ko) "기기 및 푸시 토큰 해제" else "Revoke devices & push tokens"
            "unbind_mesh_account" -> if (ko) "메시 계정 바인딩 해제" else "Unbind mesh account"
            "clear_local_state" -> if (ko) "로컬 계정 상태 정리" else "Clear local account state"
            "disconnect_account_uplinks" -> if (ko) "클라우드 릴레이 연결 해제" else "Disconnect cloud uplinks"
            "cloud_account", "delete_cloud_account", "remote_delete" ->
                if (ko) "클라우드 계정 삭제" else SettingsAccountDeletion.stepLabel(stepId)
            "relay", "relay_revoke", "revoke_relay" ->
                if (ko) "릴레이 접근 해제" else SettingsAccountDeletion.stepLabel(stepId)
            "push_tokens", "revoke_push_tokens" ->
                if (ko) "푸시 토큰 만료" else SettingsAccountDeletion.stepLabel(stepId)
            "mesh_unbind", "unbind_mesh" ->
                if (ko) "메시 바인딩 해제" else SettingsAccountDeletion.stepLabel(stepId)
            "local_logout", "sign_out" ->
                if (ko) "로컬 세션 로그아웃" else SettingsAccountDeletion.stepLabel(stepId)
            else -> stepId.replace(Regex("[_-]+"), " ")
        }
    }

    fun stepStatusText(step: SettingsDeletionStep, locale: Locale = Locale.getDefault()): String {
        val statusLabel = if (isKo(locale)) {
            when (stepTone(step.status)) {
                AccountDeletionStepTone.DONE -> "완료"
                AccountDeletionStepTone.IN_PROGRESS -> "진행 중"
                AccountDeletionStepTone.FAILED -> "실패"
                AccountDeletionStepTone.SKIPPED -> "건너뜀"
                AccountDeletionStepTone.PENDING -> "대기 중"
            }
        } else {
            when (stepTone(step.status)) {
                AccountDeletionStepTone.DONE -> "Done"
                AccountDeletionStepTone.IN_PROGRESS -> "In progress"
                AccountDeletionStepTone.FAILED -> "Failed"
                AccountDeletionStepTone.SKIPPED -> "Skipped"
                AccountDeletionStepTone.PENDING -> "Pending"
            }
        }
        val detail = step.detail?.trim().orEmpty()
        return if (detail.isEmpty()) statusLabel else "$statusLabel \u00b7 $detail"
    }

    fun pendingTitle(inFlight: Boolean, locale: Locale = Locale.getDefault()): String = when {
        isKo(locale) && inFlight -> "계정 삭제 진행 중"
        isKo(locale) -> "계정 삭제 완료 대기 중"
        inFlight -> "Deleting account"
        else -> "Account deletion pending"
    }

    fun pendingBadge(inFlight: Boolean, locale: Locale = Locale.getDefault()): String = when {
        isKo(locale) && inFlight -> "진행 중"
        isKo(locale) -> "복구 필요"
        inFlight -> "In progress"
        else -> "Pending"
    }

    fun pendingDetail(inFlight: Boolean, locale: Locale = Locale.getDefault()): String = when {
        isKo(locale) && inFlight ->
            "원격 계정 삭제 요청을 처리하고 있습니다. 완료될 때까지 로컬 상태는 안전하게 유지됩니다."
        isKo(locale) ->
            "이전 계정 삭제가 원격에서 완료되지 않았습니다. 안전하게 다시 시도할 수 있도록 로컬 상태가 보존되었습니다."
        inFlight ->
            "Your account deletion request is currently in progress. Local state is preserved until the server confirms completion."
        else ->
            "A previous account deletion did not finish remotely. Your local state was preserved so you can safely retry step by step."
    }

    fun recoveryStepsTitle(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "복구 단계" else "Recovery steps"

    fun retryActionLabel(inFlight: Boolean, locale: Locale = Locale.getDefault()): String = when {
        isKo(locale) && inFlight -> "삭제 상태 확인 중\u2026"
        isKo(locale) -> "삭제 완료 다시 시도"
        inFlight -> "Checking deletion status\u2026"
        else -> "Retry completing deletion"
    }

    fun refreshActionLabel(locale: Locale = Locale.getDefault()): String =
        if (isKo(locale)) "상태 새로고침" else "Refresh status"

    fun planBillingSummary(
        account: SettingsAccountState,
        locale: Locale = Locale.getDefault(),
    ): AccountPlanBillingSummary {
        val ko = isKo(locale)
        val tierHeadline = when (account.plan) {
            SettingsAccountPlan.ULTRA -> if (ko) "GOAT Ultra 플랜" else "GOAT Ultra plan"
            SettingsAccountPlan.PRO -> if (ko) "GOAT Pro 플랜" else "GOAT Pro plan"
            SettingsAccountPlan.FREE -> if (ko) "GOAT Free 플랜" else "GOAT Free plan"
            SettingsAccountPlan.WAITLIST -> if (ko) "얼리 액세스 대기자 명단" else "Early Access waitlist"
        }
        val relayActive = account.hasEarlyAccess && account.plan != SettingsAccountPlan.WAITLIST
        val relayValue = when {
            relayActive && ko -> "관리형 E2EE 릴레이 활성"
            relayActive -> "Managed E2EE relay active"
            ko -> "로컬 및 Tailscale 직접 연결"
            else -> "Local & Tailscale direct"
        }
        val billingNote = when (account.plan) {
            SettingsAccountPlan.ULTRA, SettingsAccountPlan.PRO -> if (ko) {
                "구독, 결제 수단, 영수증 관리는 데스크톱 또는 웹의 GOAT Cloud 계정 설정에서 진행할 수 있습니다."
            } else {
                "Subscription, payment methods, and invoices are managed in GOAT Cloud settings on desktop or web."
            }
            SettingsAccountPlan.FREE -> if (ko) {
                "로컬 및 페어링된 머신 사용은 무료입니다. 플랜 업그레이드와 결제는 GOAT Desktop 또는 웹에서 관리됩니다."
            } else {
                "Local and paired machine usage is free. Plan upgrades and billing are managed on GOAT Desktop or web."
            }
            SettingsAccountPlan.WAITLIST -> if (ko) {
                "클라우드 릴레이 접근 권한을 대기 중입니다. 로컬 및 Tailscale 페어링은 즉시 사용할 수 있습니다."
            } else {
                "Cloud relay access is queued on the waitlist. Local and Tailscale pairing remain available immediately."
            }
        }
        val activeRunsNote = if (account.activeRunsCount > 0) {
            if (ko) "연결된 머신에서 실행 중인 에이전트 작업 ${account.activeRunsCount}건"
            else "${account.activeRunsCount} active agent run(s) on paired machine"
        } else null
        val deletionHoldNote = if (account.deletionHold) {
            if (ko) "계정 삭제 보류로 인해 다시 로그인할 때까지 클라우드 릴레이가 중단되어 있습니다."
            else "Cloud relay is paused under a deletion hold until you sign in again."
        } else null
        return AccountPlanBillingSummary(
            sectionTitle = if (ko) "플랜 및 결제" else "Plan & billing",
            tierBadge = account.plan.label,
            tierHeadline = tierHeadline,
            relayStatusLabel = if (ko) "릴레이 권한" else "Relay entitlement",
            relayStatusValue = relayValue,
            billingNote = billingNote,
            activeRunsNote = activeRunsNote,
            deletionHoldNote = deletionHoldNote,
        )
    }
}

/**
 * Step-by-step pending-deletion recovery card matching Web `AccountDeletionPendingCard.tsx`
 * (`AccountSettingsPage.tsx:743-754`) in EN and KO.
 */
@Composable
internal fun AccountPendingDeletionRecoveryCard(
    account: SettingsAccountState,
    actionError: String?,
    actions: SettingsActions,
    onRefreshStatus: () -> Unit,
) {
    val colors = GoatTheme.colors
    val locale = LocalConfiguration.current.locales[0] ?: Locale.getDefault()
    val inFlight = account.deletionInFlight
    val deleteTarget = SettingsTarget.Page(SettingsRoute.ACCOUNT_DELETE)
    val steps = AccountRecoveryLogic.resolveRecoverySteps(account)
    val pendingEmail = account.pendingDeletionEmail?.takeIf { it.isNotBlank() }
        ?: account.email.takeIf { it.isNotBlank() }
    val pendingId = account.pendingDeletionAccountId?.takeIf { it.isNotBlank() }
        ?: account.accountId.takeIf { it.isNotBlank() }
    val errorText = actionError?.takeIf { it.isNotBlank() } ?: account.statusError?.takeIf { it.isNotBlank() }

    val cardShape = RoundedCornerShape(GoatRadius.Card)
    val boxShape = RoundedCornerShape(12.dp)

    Surface(
        color = colors.card,
        shape = cardShape,
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.dangerBorder, cardShape),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.WarningAmber,
                    contentDescription = null,
                    tint = colors.danger,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = localizedSettingsText(AccountRecoveryLogic.pendingTitle(inFlight, locale)),
                    style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                    color = colors.danger,
                    modifier = Modifier.weight(1f),
                )
                Surface(
                    color = colors.dangerSurface,
                    shape = RoundedCornerShape(999.dp),
                    border = BorderStroke(GoatLayout.HairlineWidth, colors.dangerBorder),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(6.dp)
                                .clip(CircleShape)
                                .background(colors.danger),
                        )
                        Text(
                            text = localizedSettingsText(AccountRecoveryLogic.pendingBadge(inFlight, locale)),
                            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = colors.danger,
                        )
                    }
                }
            }

            Text(
                text = localizedSettingsText(AccountRecoveryLogic.pendingDetail(inFlight, locale)),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )

            if (pendingEmail != null || pendingId != null) {
                Surface(
                    color = colors.groupedCard,
                    shape = boxShape,
                    border = BorderStroke(GoatLayout.HairlineWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        pendingEmail?.let {
                            Text(it, style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium), color = colors.foreground)
                        }
                        pendingId?.let {
                            Text(
                                text = SettingsAccountState.maskAccountId(it),
                                style = GoatTokens.MonoStyle.copy(fontSize = 12.sp),
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            }

            Surface(
                color = colors.groupedCard,
                shape = boxShape,
                border = BorderStroke(GoatLayout.HairlineWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = localizedSettingsText(AccountRecoveryLogic.recoveryStepsTitle(locale)),
                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    steps.forEachIndexed { index, step ->
                        if (index > 0) {
                            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        }
                        RecoveryStepRow(step = step, locale = locale)
                    }
                }
            }

            if (errorText != null) {
                Surface(
                    color = colors.dangerSurface,
                    shape = boxShape,
                    border = BorderStroke(GoatLayout.HairlineWidth, colors.dangerBorder),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = localizedSettingsText(errorText),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.danger,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (actions.canOpen(deleteTarget)) {
                    val retryEnabled = !inFlight
                    val retryLabel = localizedSettingsText(AccountRecoveryLogic.retryActionLabel(inFlight, locale))
                    Surface(
                        color = colors.dangerSurface,
                        shape = boxShape,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .border(GoatLayout.BorderWidth, colors.dangerBorder, boxShape)
                            .alpha(if (retryEnabled) 1f else 0.6f)
                            .clickable(enabled = retryEnabled, role = Role.Button) { actions.open(deleteTarget) }
                            .semantics { contentDescription = retryLabel },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.Center,
                        ) {
                            if (inFlight) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(15.dp),
                                    strokeWidth = 2.dp,
                                    color = colors.danger,
                                )
                                Spacer(Modifier.width(8.dp))
                            }
                            Text(
                                text = retryLabel,
                                style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.danger,
                            )
                        }
                    }
                }
                OutlinedButton(
                    onClick = onRefreshStatus,
                    enabled = !account.statusLoading,
                    shape = boxShape,
                    border = BorderStroke(GoatLayout.BorderWidth, colors.border),
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Refresh,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(Modifier.width(6.dp))
                    Text(
                        text = localizedSettingsText(AccountRecoveryLogic.refreshActionLabel(locale)),
                        color = colors.foreground,
                    )
                }
            }
        }
    }
}

@Composable
private fun RecoveryStepRow(step: SettingsDeletionStep, locale: Locale) {
    val colors = GoatTheme.colors
    val tone = AccountRecoveryLogic.stepTone(step.status)
    val iconTint = when (tone) {
        AccountDeletionStepTone.FAILED -> colors.danger
        AccountDeletionStepTone.DONE -> colors.foreground
        else -> colors.foregroundMuted
    }
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        when (tone) {
            AccountDeletionStepTone.DONE -> Icon(
                imageVector = Icons.Outlined.CheckCircle,
                contentDescription = null,
                tint = iconTint,
                modifier = Modifier.size(15.dp),
            )
            AccountDeletionStepTone.IN_PROGRESS -> CircularProgressIndicator(
                modifier = Modifier.size(14.dp),
                strokeWidth = 1.8.dp,
                color = colors.foregroundMuted,
            )
            AccountDeletionStepTone.FAILED -> Icon(
                imageVector = Icons.Outlined.ErrorOutline,
                contentDescription = null,
                tint = colors.danger,
                modifier = Modifier.size(15.dp),
            )
            AccountDeletionStepTone.SKIPPED -> Icon(
                imageVector = Icons.Outlined.RemoveCircleOutline,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(15.dp),
            )
            AccountDeletionStepTone.PENDING -> Icon(
                imageVector = Icons.Outlined.Schedule,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(15.dp),
            )
        }
        Text(
            text = localizedSettingsText(AccountRecoveryLogic.stepLabel(step.step, locale)),
            style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, fontWeight = FontWeight.Medium),
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        // "Status · detail": only the status word is ours, the detail comes from the computer.
        val statusText = AccountRecoveryLogic.stepStatusText(step, locale)
        val detail = step.detail?.trim().orEmpty()
        val status = if (detail.isEmpty()) statusText else statusText.removeSuffix(" \u00b7 $detail")
        val suffix = statusText.removePrefix(status)
        Text(
            text = localizedSettingsText(status) + suffix,
            style = MaterialTheme.typography.bodySmall.copy(
                fontSize = 12.sp,
                fontWeight = if (tone == AccountDeletionStepTone.FAILED) FontWeight.SemiBold else FontWeight.Normal,
            ),
            color = if (tone == AccountDeletionStepTone.FAILED) colors.danger else colors.foregroundMuted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * Plan, relay entitlement & billing summary card for signed-in accounts (EN/KO).
 */
@Composable
internal fun AccountPlanBillingCard(account: SettingsAccountState) {
    val colors = GoatTheme.colors
    val locale = LocalConfiguration.current.locales[0] ?: Locale.getDefault()
    val summary = AccountRecoveryLogic.planBillingSummary(account, locale)
    val shape = RoundedCornerShape(GoatRadius.Card)

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = localizedSettingsText(summary.sectionTitle),
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        Surface(
            color = colors.card,
            shape = shape,
            modifier = Modifier
                .fillMaxWidth()
                .border(GoatLayout.BorderWidth, colors.border, shape),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = localizedSettingsText(summary.tierHeadline),
                        style = MaterialTheme.typography.titleMedium.copy(fontSize = 15.sp, fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                        modifier = Modifier.weight(1f),
                    )
                    Surface(
                        color = colors.groupedCard,
                        shape = RoundedCornerShape(999.dp),
                        border = BorderStroke(GoatLayout.HairlineWidth, colors.border),
                    ) {
                        Text(
                            text = localizedSettingsText(summary.tierBadge),
                            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = colors.foreground,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                        )
                    }
                }
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = localizedSettingsText(summary.relayStatusLabel),
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp),
                        color = colors.foregroundMuted,
                    )
                    Text(
                        text = localizedSettingsText(summary.relayStatusValue),
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, fontWeight = FontWeight.Medium),
                        color = colors.foreground,
                    )
                }
                summary.activeRunsNote?.let { note ->
                    Text(
                        text = localizedSettingsText(note),
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp),
                        color = colors.foregroundMuted,
                    )
                }
                summary.deletionHoldNote?.let { hold ->
                    Text(
                        text = localizedSettingsText(hold),
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, fontWeight = FontWeight.Medium),
                        color = colors.danger,
                    )
                }
                Text(
                    text = localizedSettingsText(summary.billingNote),
                    style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp),
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}
