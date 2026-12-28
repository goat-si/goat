package si.goat.mobile.features.settings.agentapprovals

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectAgentApprovalsUniFfi
import si.goat.mobile.features.settings.agentapprovals.HumanApprovalProjection.mapObjects
import si.goat.mobile.features.settings.agentapprovals.HumanApprovalProjection.optNonBlank
import si.goat.mobile.features.settings.agentapprovals.HumanApprovalProjection.parseFields
import si.goat.mobile.features.settings.agentapprovals.HumanApprovalProjection.toStrings

/**
 * Projection & sanitization bridge for Agent approvals and `human_approval/1` cards.
 * Calls the Rust shared core via UniFFI when linked, falling back to a 1:1 parity
 * implementation verified against `crates/goat2-client-core/tests/fixtures/agent-approvals.json`.
 */
object AgentApprovalsCore {
    fun compactTimeLeft(remainingMs: Long): String {
        val seconds = if (remainingMs <= 0L) 0L else (remainingMs + 999L) / 1000L
        val hours = seconds / 3600L
        val minutes = (seconds % 3600L) / 60L
        return when {
            hours > 0L -> "${hours}h ${minutes}m"
            minutes > 0L -> "${minutes}m ${seconds % 60L}s"
            else -> "${seconds}s"
        }
    }

    fun formatLeaseTtl(seconds: Long): String = HumanApprovalProjection.formatLeaseTtl(seconds)

    fun extractSafeOrigin(raw: String?): String? = HumanApprovalProjection.extractSafeOrigin(raw)

    fun sanitizeDisplayValue(raw: String): String = HumanApprovalProjection.sanitizeDisplayValue(raw)

    fun sanitizeUnverifiedReason(raw: String?): String? = HumanApprovalProjection.sanitizeUnverifiedReason(raw)

    fun sanitizeDisplayFields(fields: List<SignedDisplayField>): List<SignedDisplayField> =
        HumanApprovalProjection.sanitizeDisplayFields(fields)

    fun botAllowGrantId(botId: String, connectorId: String, accountId: String, toolName: String): String =
        JSONArray().put("bot").put(botId).put(connectorId).put(accountId).put(toolName).toString()

    internal fun localGrantKeyFor(
        grantId: String,
        revokeKind: StandingRevokeKind,
        revokeBotAllow: BotReadOnlyAllowTarget?,
    ): String = if (revokeKind == StandingRevokeKind.BOT_READONLY_ALLOW && revokeBotAllow != null) {
        "${revokeBotAllow.botId}/${revokeBotAllow.connectorId}/${revokeBotAllow.accountId}/${revokeBotAllow.toolName}"
    } else {
        grantId
    }

    fun projectHumanApprovalCard(wireJson: String): HumanApprovalCardView? {
        val envelope = DirectAgentApprovalsUniFfi.projectHumanApprovalCard(wireJson)
        if (envelope.isNotBlank()) {
            // When the Rust core is linked, its envelope is authoritative: ok+null means no card, ok=false fails closed.
            val parsed = runCatching { JSONObject(envelope) }.getOrNull() ?: return null
            if (!parsed.optBoolean("ok")) return null
            val data = parsed.optJSONObject("data") ?: return null
            return HumanApprovalProjection.decodeCard(data)
        }
        val root = runCatching { JSONObject(wireJson) }.getOrNull() ?: return null
        return HumanApprovalProjection.projectFallback(root)
    }

    fun projectFromState(
        waitingCount: Int,
        activeLeases: List<ScopedTaskLeaseView>,
        standing: List<StandingPermissionView>,
        receipts: List<ApprovalReceiptView>,
        nowMs: Long,
        remoteMachineId: String?,
        supportsLeaseRevoke: Boolean,
        supportsReceiptUndo: Boolean,
    ): AgentApprovalsProjection {
        val inputJson = encodeStateInputJson(
            waitingCount = waitingCount,
            activeLeases = activeLeases,
            standing = standing,
            receipts = receipts,
            nowMs = nowMs,
            remoteMachineId = remoteMachineId,
            supportsLeaseRevoke = supportsLeaseRevoke,
            supportsReceiptUndo = supportsReceiptUndo,
        )
        val envByGrantId = standing.associate { it.grantId to it.environmentId }
        val rustEnvelope = DirectAgentApprovalsUniFfi.projectApprovals(inputJson)
        if (rustEnvelope.isNotBlank()) {
            decodeProjectionEnvelope(rustEnvelope)?.let { projected ->
                return projected.copy(
                    standing = projected.standing.map { row ->
                        row.copy(environmentId = envByGrantId[row.grantId])
                    },
                )
            }
            // Fail closed when linked Rust projection returns an error: never expose unredacted prose.
            return projectLocal(
                waitingCount = waitingCount,
                activeLeases = activeLeases.map { it.copy(signedDisplayFields = emptyList(), unverifiedAgentReason = null) },
                standing = standing,
                receipts = receipts.map { it.copy(signedDisplayFields = emptyList(), unverifiedAgentReason = null) },
                nowMs = nowMs,
                remoteMachineId = remoteMachineId,
                supportsLeaseRevoke = supportsLeaseRevoke,
                supportsReceiptUndo = supportsReceiptUndo,
            )
        }
        return projectLocal(
            waitingCount = waitingCount,
            activeLeases = activeLeases,
            standing = standing,
            receipts = receipts,
            nowMs = nowMs,
            remoteMachineId = remoteMachineId,
            supportsLeaseRevoke = supportsLeaseRevoke,
            supportsReceiptUndo = supportsReceiptUndo,
        )
    }

    private fun projectLocal(
        waitingCount: Int,
        activeLeases: List<ScopedTaskLeaseView>,
        standing: List<StandingPermissionView>,
        receipts: List<ApprovalReceiptView>,
        nowMs: Long,
        remoteMachineId: String?,
        supportsLeaseRevoke: Boolean,
        supportsReceiptUndo: Boolean,
    ): AgentApprovalsProjection {
        val isRemote = !remoteMachineId.isNullOrBlank()
        val effectiveWaiting = if (isRemote) 0 else waitingCount.coerceAtLeast(0)
        val projectedLeases = activeLeases
            .filter { it.expiresAtMs > nowMs }
            .map { lease ->
                val remaining = (lease.expiresAtMs - nowMs).coerceAtLeast(0L)
                ProjectedLease(
                    leaseId = lease.leaseId,
                    planHash = lease.planHash,
                    targetNodes = lease.targetNodes,
                    riskClass = lease.riskClass,
                    riskTone = lease.riskClass.tone,
                    expiresAtMs = lease.expiresAtMs,
                    remainingMs = remaining,
                    compactTimeLeft = compactTimeLeft(remaining),
                    signedDisplayFields = sanitizeDisplayFields(lease.signedDisplayFields),
                    unverifiedAgentReason = sanitizeUnverifiedReason(lease.unverifiedAgentReason),
                    canRevoke = !isRemote && supportsLeaseRevoke,
                )
            }
        val projectedStanding = standing.map { it.copy(canRevoke = !isRemote && it.canRevoke) }
        val projectedReceipts = receipts
            .map { r ->
                ProjectedReceipt(
                    receiptId = r.receiptId,
                    targetNode = r.targetNode,
                    decidedAtMs = r.decidedAtMs,
                    status = r.status,
                    statusTone = r.status.tone,
                    signedDisplayFields = sanitizeDisplayFields(r.signedDisplayFields),
                    unverifiedAgentReason = sanitizeUnverifiedReason(r.unverifiedAgentReason),
                    undo = r.undo,
                    canUndo = !isRemote && supportsReceiptUndo &&
                        r.status == ApprovalReceiptStatus.ACCEPTED &&
                        r.undo == ApprovalReceiptUndoState.AVAILABLE,
                )
            }
            .sortedWith(compareByDescending<ProjectedReceipt> { it.decidedAtMs }.thenBy { it.receiptId })

        return AgentApprovalsProjection(
            waitingCount = effectiveWaiting,
            activeLeases = projectedLeases,
            standing = projectedStanding,
            receipts = projectedReceipts,
            defaultReceiptsShown = AgentApprovalsProjection.DEFAULT_RECEIPTS_SHOWN,
            isEmptyActive = projectedLeases.isEmpty() && projectedStanding.isEmpty(),
            isRemoteReadOnly = isRemote,
        )
    }

    internal fun decodeProjectionEnvelope(envelope: String): AgentApprovalsProjection? {
        val root = runCatching { JSONObject(envelope) }.getOrNull() ?: return null
        if (!root.optBoolean("ok")) return null
        val data = root.optJSONObject("data") ?: return null
        val leases = data.optJSONArray("activeLeases").mapObjects { o ->
            val risk = ApprovalRiskClass.parse(o.optString("riskClass")) ?: return@mapObjects null
            ProjectedLease(
                leaseId = o.optString("leaseId"),
                planHash = o.optString("planHash"),
                targetNodes = o.optJSONArray("targetNodes").toStrings(),
                riskClass = risk,
                riskTone = o.optString("riskTone", risk.tone),
                expiresAtMs = o.optLong("expiresAtMs"),
                remainingMs = o.optLong("remainingMs"),
                compactTimeLeft = o.optString("compactTimeLeft"),
                signedDisplayFields = parseFields(o.optJSONArray("signedDisplayFields")),
                unverifiedAgentReason = o.optNonBlank("unverifiedAgentReason"),
                canRevoke = o.optBoolean("canRevoke"),
            )
        }
        val standing = data.optJSONArray("standing").mapObjects { o ->
            val botTarget = o.optJSONObject("revokeBotAllow")?.let { b ->
                BotReadOnlyAllowTarget(b.optString("botId"), b.optString("connectorId"), b.optString("accountId"), b.optString("toolName"))
            }
            val grantId = o.optString("grantId")
            val revokeKind = StandingRevokeKind.parse(o.optString("revokeKind"))
            StandingPermissionView(
                grantId = grantId,
                app = o.optString("app"),
                account = o.optString("account"),
                action = o.optString("action"),
                target = o.optNonBlank("target"),
                bot = o.optNonBlank("bot"),
                createdAtMs = if (o.has("createdAtMs") && !o.isNull("createdAtMs")) o.optLong("createdAtMs") else null,
                revokeKind = revokeKind,
                revokeBotAllow = botTarget,
                canRevoke = o.optBoolean("canRevoke"),
                localGrantKey = localGrantKeyFor(grantId, revokeKind, botTarget),
            )
        }
        val receipts = data.optJSONArray("receipts").mapObjects { o ->
            val status = ApprovalReceiptStatus.parse(o.optString("status")) ?: return@mapObjects null
            ProjectedReceipt(
                receiptId = o.optString("receiptId"),
                targetNode = o.optString("targetNode"),
                decidedAtMs = o.optLong("decidedAtMs"),
                status = status,
                statusTone = o.optString("statusTone", status.tone),
                signedDisplayFields = parseFields(o.optJSONArray("signedDisplayFields")),
                unverifiedAgentReason = o.optNonBlank("unverifiedAgentReason"),
                undo = ApprovalReceiptUndoState.parse(o.optNonBlank("undo")),
                canUndo = o.optBoolean("canUndo"),
            )
        }
        return AgentApprovalsProjection(
            waitingCount = data.optInt("waitingCount", 0),
            activeLeases = leases,
            standing = standing,
            receipts = receipts,
            defaultReceiptsShown = data.optInt("defaultReceiptsShown", AgentApprovalsProjection.DEFAULT_RECEIPTS_SHOWN),
            isEmptyActive = data.optBoolean("isEmptyActive"),
            isRemoteReadOnly = data.optBoolean("isRemoteReadOnly"),
        )
    }

    private fun encodeStateInputJson(
        waitingCount: Int,
        activeLeases: List<ScopedTaskLeaseView>,
        standing: List<StandingPermissionView>,
        receipts: List<ApprovalReceiptView>,
        nowMs: Long,
        remoteMachineId: String?,
        supportsLeaseRevoke: Boolean,
        supportsReceiptUndo: Boolean,
    ): String {
        val connectors = JSONArray()
        val bots = JSONArray()
        val standingGrants = JSONArray()
        val botAllows = JSONArray()
        standing.forEach { row ->
            if (row.revokeKind == StandingRevokeKind.BOT_READONLY_ALLOW && row.revokeBotAllow != null) {
                val allow = row.revokeBotAllow
                connectors.put(JSONObject().put("id", allow.connectorId).put("displayName", row.app))
                row.bot?.let { bots.put(JSONObject().put("id", allow.botId).put("name", it)) }
                botAllows.put(
                    JSONObject()
                        .put("botId", allow.botId)
                        .put("connectorId", allow.connectorId)
                        .put("accountId", allow.accountId)
                        .put("toolName", allow.toolName),
                )
            } else {
                standingGrants.put(
                    JSONObject()
                        .put("grantId", row.grantId)
                        .put("connectorId", row.app)
                        .put("accountId", row.account)
                        .put("action", row.action)
                        .apply {
                            row.target?.let { put("recipientOrTarget", it) }
                            row.createdAtMs?.let { put("createdAtMs", it) }
                        },
                )
            }
        }
        val leaseArray = JSONArray()
        activeLeases.forEach { l ->
            leaseArray.put(
                JSONObject()
                    .put("leaseId", l.leaseId)
                    .put("planHash", l.planHash)
                    .put("targetNodes", JSONArray(l.targetNodes))
                    .put("riskClass", l.riskClass.code)
                    .put("expiresAtMs", l.expiresAtMs)
                    .put("signedDisplayFields", encodeFields(l.signedDisplayFields))
                    .apply { l.unverifiedAgentReason?.let { put("unverifiedAgentReason", it) } },
            )
        }
        val receiptArray = JSONArray()
        receipts.forEach { r ->
            receiptArray.put(
                JSONObject()
                    .put("receiptId", r.receiptId)
                    .put("targetNode", r.targetNode)
                    .put("decidedAtMs", r.decidedAtMs)
                    .put("status", r.status.wire)
                    .put("signedDisplayFields", encodeFields(r.signedDisplayFields))
                    .apply {
                        r.unverifiedAgentReason?.let { put("unverifiedAgentReason", it) }
                        r.undo?.let { put("undo", it.wire) }
                    },
            )
        }
        return JSONObject()
            .put("nowMs", nowMs)
            .put("waitingCount", waitingCount)
            .put("supportsLeaseRevoke", supportsLeaseRevoke)
            .put("supportsReceiptUndo", supportsReceiptUndo)
            .put("activeLeases", leaseArray)
            .put("receipts", receiptArray)
            .put("bots", bots)
            .put(
                "connectorsSnapshot",
                JSONObject()
                    .put("connectors", connectors)
                    .put("standingGrants", standingGrants)
                    .put("botReadOnlyAllows", botAllows),
            )
            .apply { remoteMachineId?.let { put("remoteMachineId", it) } }
            .toString()
    }

    private fun encodeFields(fields: List<SignedDisplayField>): JSONArray = JSONArray().apply {
        fields.forEach { put(JSONObject().put("label", it.label).put("value", it.value)) }
    }
}
