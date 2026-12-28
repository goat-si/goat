package si.goat.mobile.features.settings.agentapprovals

/** Risk class assigned by the control plane, matching `AgentApprovalsSection.tsx`. */
enum class ApprovalRiskClass(val code: String, val tone: String) {
    R1("R1", "muted"),
    R2("R2", "muted"),
    R3("R3", "warn"),
    R4("R4", "danger"),
    ;

    companion object {
        fun parse(raw: String?): ApprovalRiskClass? = when (raw?.trim()?.uppercase()) {
            "R1" -> R1
            "R2" -> R2
            "R3" -> R3
            "R4" -> R4
            else -> null
        }
    }
}

data class SignedDisplayField(
    val label: String,
    val value: String,
)

data class ScopedTaskLeaseView(
    val leaseId: String,
    val planHash: String,
    val targetNodes: List<String>,
    val riskClass: ApprovalRiskClass,
    val expiresAtMs: Long,
    val signedDisplayFields: List<SignedDisplayField> = emptyList(),
    val unverifiedAgentReason: String? = null,
)

data class ProjectedLease(
    val leaseId: String,
    val planHash: String,
    val targetNodes: List<String>,
    val riskClass: ApprovalRiskClass,
    val riskTone: String,
    val expiresAtMs: Long,
    val remainingMs: Long,
    val compactTimeLeft: String,
    val signedDisplayFields: List<SignedDisplayField>,
    val unverifiedAgentReason: String?,
    val canRevoke: Boolean,
)

enum class ApprovalReceiptStatus(val wire: String, val tone: String) {
    ACCEPTED("accepted", "muted"),
    REJECTED("rejected", "danger"),
    UNKNOWN_OUTCOME("unknown_outcome", "warn"),
    ;

    companion object {
        fun parse(raw: String?): ApprovalReceiptStatus? = entries.firstOrNull { it.wire == raw }
    }
}

enum class ApprovalReceiptUndoState(val wire: String) {
    AVAILABLE("available"),
    UNDONE("undone"),
    ;

    companion object {
        fun parse(raw: String?): ApprovalReceiptUndoState? = entries.firstOrNull { it.wire == raw }
    }
}

data class ApprovalReceiptView(
    val receiptId: String,
    val targetNode: String,
    val decidedAtMs: Long,
    val status: ApprovalReceiptStatus,
    val signedDisplayFields: List<SignedDisplayField> = emptyList(),
    val unverifiedAgentReason: String? = null,
    val undo: ApprovalReceiptUndoState? = null,
)

data class ProjectedReceipt(
    val receiptId: String,
    val targetNode: String,
    val decidedAtMs: Long,
    val status: ApprovalReceiptStatus,
    val statusTone: String,
    val signedDisplayFields: List<SignedDisplayField>,
    val unverifiedAgentReason: String?,
    val undo: ApprovalReceiptUndoState?,
    val canUndo: Boolean,
)

enum class StandingRevokeKind(val wire: String) {
    STANDING_GRANT("standing_grant"),
    BOT_READONLY_ALLOW("bot_readonly_allow"),
    ;

    companion object {
        fun parse(raw: String?): StandingRevokeKind =
            entries.firstOrNull { it.wire == raw } ?: STANDING_GRANT
    }
}

data class BotReadOnlyAllowTarget(
    val botId: String,
    val connectorId: String,
    val accountId: String,
    val toolName: String,
)

data class StandingPermissionView(
    val grantId: String,
    val app: String,
    val account: String,
    val action: String,
    val target: String? = null,
    val bot: String? = null,
    val createdAtMs: Long? = null,
    val revokeKind: StandingRevokeKind = StandingRevokeKind.STANDING_GRANT,
    val revokeBotAllow: BotReadOnlyAllowTarget? = null,
    val canRevoke: Boolean = true,
    /** Key matching `SettingsConnectorGrant.key` for live host revocation. */
    val localGrantKey: String = grantId,
    /** Host environment id that owns this displayed permission (prevents revoking another machine on failover). */
    val environmentId: String? = null,
)

data class AgentApprovalsProjection(
    val waitingCount: Int = 0,
    val activeLeases: List<ProjectedLease> = emptyList(),
    val standing: List<StandingPermissionView> = emptyList(),
    val receipts: List<ProjectedReceipt> = emptyList(),
    val defaultReceiptsShown: Int = DEFAULT_RECEIPTS_SHOWN,
    val isEmptyActive: Boolean = true,
    val isRemoteReadOnly: Boolean = false,
) {
    companion object {
        const val DEFAULT_RECEIPTS_SHOWN = 5
    }
}

data class HumanApprovalCardView(
    val schema: String = HUMAN_APPROVAL_SCHEMA,
    val actionSummary: String,
    val targetHost: String? = null,
    val scope: String? = null,
    val riskClass: ApprovalRiskClass? = null,
    val riskTone: String? = null,
    val leaseTtlSeconds: Long? = null,
    val leaseTtlLabel: String? = null,
    val safeOrigin: String? = null,
    val signedDisplayFields: List<SignedDisplayField> = emptyList(),
    val unverifiedAgentReason: String? = null,
) {
    companion object {
        const val HUMAN_APPROVAL_SCHEMA = "human_approval/1"
    }
}
