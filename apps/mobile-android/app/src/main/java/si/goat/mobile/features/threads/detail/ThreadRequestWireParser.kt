package si.goat.mobile.features.threads.detail

import org.json.JSONObject
import java.util.UUID
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.secrets.SecretRequestFactsStore
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.markdown.isWebLinkNeverFromAMessage
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

/**
 * Pure canonical wire parsers for `RequestOpened` (`secret`, `handoff`, `usage_limit`),
 * automation/agent user message attribution (`scheduledTaskId` / `createdBy` / `inputAttribution`),
 * fleet-aware `LiveViewHostRpc` routing, and PR `#6872` `delete_attachment_upload` cleanup.
 */
object ThreadRequestWireParser {
    private val LEGACY_AUTOMATION_PREFIX =
        Regex("""^\[Triggered by schedule task:\s*([^\r\n\]]+)\]\r?\n\r?\n""")
    private val LEGACY_AUTOMATION_MESSAGE_ID =
        Regex("""^scheduled-task-message:(.+):\d+:(?:scheduled|manual)$""")
    private val SAFE_HTTPS_URL = Regex("""^https://[^\s"'<>]+$""", RegexOption.IGNORE_CASE)
    private val SAFE_HTTP_OR_HTTPS_URL = Regex("""^https?://[^\s"'<>]+$""", RegexOption.IGNORE_CASE)

    /**
     * Port of `packages/client-runtime/src/userMessage.ts` (`resolveUserMessagePresentation`):
     * preserves `createdBy == "automation"`, `scheduledTaskId`, `inputAttribution`, legacy
     * `[Triggered by schedule task: ...]` prefixes, and `createdBy == "agent"` without dropping
     * or leaking bare unwrapped automation prompts.
     */
    internal fun resolveUserAttribution(
        item: JSONObject,
        msgId: String,
        rawText: String,
    ): ThreadUserAttribution {
        val createdBy = item.optNonNullString("createdBy").trim().lowercase()
        val creationSource = item.optNonNullString("creationSource").trim().lowercase()
        val inputAttribution = item.optNonNullString("inputAttribution").trim().lowercase()
        val contextObj = item.optJSONObject("context")
        val explicitScheduledTaskId = item.optNonNullString("scheduledTaskId").trim()
            .ifEmpty { contextObj?.optNonNullString("scheduledTaskId")?.trim().orEmpty() }
            .ifEmpty { null }
        val explicitTaskTitle = item.optNonNullString("scheduledTaskTitle").trim()
            .ifEmpty { item.optNonNullString("taskTitle").trim() }
            .ifEmpty { contextObj?.optNonNullString("scheduledTaskTitle")?.trim().orEmpty() }
            .ifEmpty { null }

        val legacyMatch = LEGACY_AUTOMATION_PREFIX.find(rawText)
        val legacyTaskTitle = legacyMatch?.groupValues?.get(1)?.trim()?.ifEmpty { null }
        val legacyTaskId = if (legacyMatch != null) {
            LEGACY_AUTOMATION_MESSAGE_ID.matchEntire(msgId)?.groupValues?.get(1)?.trim()?.ifEmpty { null }
        } else {
            null
        }
        val isLegacyAutomation = legacyMatch != null && (
            legacyTaskId != null ||
                createdBy == "agent" ||
                createdBy == "automation" ||
                createdBy == "system" ||
                creationSource == "routine" ||
                creationSource == "cron"
            )
        val isAutomation = explicitScheduledTaskId != null ||
            createdBy == "automation" ||
            inputAttribution == "automation" ||
            creationSource == "routine" ||
            creationSource == "cron" ||
            isLegacyAutomation

        if (isAutomation) {
            val cleanText = if (legacyMatch != null) {
                rawText.substring(legacyMatch.range.last + 1)
            } else {
                rawText
            }
            return ThreadUserAttribution(
                isAutomation = true,
                isAgent = false,
                scheduledTaskId = explicitScheduledTaskId ?: legacyTaskId,
                taskTitle = explicitTaskTitle ?: legacyTaskTitle,
                displayText = cleanText,
                agentSenderLabel = null,
            )
        }

        val isAgent = createdBy == "agent" || inputAttribution == "agent"
        val remoteTitle = contextObj?.optJSONObject("remoteSender")?.optNonNullString("title")?.trim()?.ifEmpty { null }
        val agentSender = when {
            !isAgent -> null
            remoteTitle != null -> remoteTitle
            creationSource == "server" -> "Sent by GOAT"
            else -> "Agent"
        }
        return ThreadUserAttribution(
            isAutomation = false,
            isAgent = isAgent,
            scheduledTaskId = null,
            taskTitle = null,
            displayText = rawText,
            agentSenderLabel = agentSender,
        )
    }

    /** Parses a canonical `request.opened` (`kind == "secret"`) or `secret_request` item. */
    fun parseSecretRequest(
        obj: JSONObject,
        environmentId: String,
        threadId: String,
        machineLabel: String? = null,
    ): ThreadPendingSecretRequest? {
        val kindTag = obj.optNonNullString("kind").trim().lowercase()
        val typeTag = obj.optNonNullString("type").trim().lowercase()
        val nestedItem = obj.optJSONObject("item")
        val nestedType = nestedItem?.optNonNullString("type")?.trim()?.lowercase().orEmpty()
        val secretObj = obj.optJSONObject("secret")
            ?: nestedItem?.optJSONObject("secret")
            ?: if (typeTag == "secret_request" || nestedType == "secret_request") (nestedItem ?: obj) else null
        val isSecret = kindTag == "secret" || typeTag == "secret_request" || nestedType == "secret_request" || secretObj != null
        if (!isSecret) return null

        val requestId = obj.optNonNullString("requestId").trim()
            .ifEmpty { obj.optNonNullString("id").trim() }
            .ifEmpty { nestedItem?.optNonNullString("requestId")?.trim().orEmpty() }
        if (requestId.isEmpty()) return null

        val rawSecretKind = secretObj?.optNonNullString("requestKind")?.trim()?.lowercase()
            ?.ifEmpty { secretObj.optNonNullString("kind").trim().lowercase() }
            .orEmpty()
        val secretKind = when (rawSecretKind) {
            "login" -> InboxSecretKind.LOGIN
            "card" -> InboxSecretKind.CARD
            else -> InboxSecretKind.SECRET
        }
        val label = secretObj?.optNonNullString("label")?.trim()
            ?.ifEmpty { obj.optNonNullString("summary").trim() }
            ?.ifEmpty { "Secret requested" }
            ?: obj.optNonNullString("summary").trim().ifEmpty { "Secret requested" }
        val reason = secretObj?.optNonNullString("reason")?.trim()
            ?.ifEmpty { obj.optNonNullString("context").trim() }
            .orEmpty()
        val placeholder = secretObj?.optNonNullString("placeholder")?.trim()?.ifEmpty { null }
        val handoffState = secretObj?.optJSONObject("handoff")?.optNonNullString("state")?.trim()?.lowercase()
        val hostName = machineLabel?.trim()?.takeIf { it.isNotEmpty() } ?: "your computer"
        val capability = parseResponseCapability(obj, nestedItem)
        return ThreadPendingSecretRequest(
            requestId = requestId,
            threadId = threadId,
            environmentId = environmentId,
            label = label,
            reason = reason,
            kind = secretKind,
            placeholder = placeholder,
            pendingHandoff = handoffState == "pending",
            privacyNote = "Stored encrypted on $hostName. Never sent to the model or logs.",
            responseCapability = capability,
        )
    }

    /** Parses a canonical `request.opened` (`kind == "handoff" | "signin"`) or `human_handoff` item. */
    fun parseHandoffRequest(
        obj: JSONObject,
        environmentId: String,
        threadId: String,
    ): ThreadPendingHandoffRequest? {
        val kindTag = obj.optNonNullString("kind").trim().lowercase()
        val typeTag = obj.optNonNullString("type").trim().lowercase()
        val nestedItem = obj.optJSONObject("item")
        val nestedType = nestedItem?.optNonNullString("type")?.trim()?.lowercase().orEmpty()
        val handoffObj = obj.optJSONObject("handoff")
            ?: nestedItem?.optJSONObject("handoff")
            ?: if (typeTag == "human_handoff" || nestedType == "human_handoff") (nestedItem ?: obj) else null
        val isSignIn = kindTag == "signin"
        val isHandoff = kindTag == "handoff" || isSignIn || typeTag == "human_handoff" || nestedType == "human_handoff" || handoffObj != null
        if (!isHandoff) return null

        val requestId = obj.optNonNullString("requestId").trim()
            .ifEmpty { obj.optNonNullString("id").trim() }
            .ifEmpty { nestedItem?.optNonNullString("requestId")?.trim().orEmpty() }
        if (requestId.isEmpty()) return null

        val targetKindRaw = handoffObj?.optJSONObject("target")?.optNonNullString("kind")?.trim()?.lowercase().orEmpty()
        val targetKind = when (targetKindRaw) {
            "browser" -> ThreadHandoffTargetKind.BROWSER
            "desktop" -> ThreadHandoffTargetKind.DESKTOP
            "phone" -> ThreadHandoffTargetKind.PHONE
            else -> ThreadHandoffTargetKind.OTHER
        }
        val title = sanitizeValueFreeHandoffText(
            handoffObj?.optNonNullString("title")?.trim()
                ?.ifEmpty { obj.optNonNullString("summary").trim() }
                ?.ifEmpty { if (isSignIn) "Sign in required" else "Finish a step" }
                ?: "Finish a step",
        )
        val reason = obj.optNonNullString("context").trim()
            .ifEmpty { obj.optNonNullString("reason").trim() }
            .ifEmpty { obj.optNonNullString("summary").trim().takeIf { it != title }.orEmpty() }
        val location = handoffObj?.optNonNullString("location")?.trim()
            ?.takeIf { it.isNotEmpty() && !it.contains("://") }
        val expiresAt = obj.optNonNullString("expiresAt").trim().ifEmpty { null }
        val capability = parseResponseCapability(obj, nestedItem)
        return ThreadPendingHandoffRequest(
            requestId = requestId,
            threadId = threadId,
            environmentId = environmentId,
            title = title,
            reason = reason,
            targetKind = targetKind,
            location = location,
            expiresAt = expiresAt, need = handoffObj?.optNonNullString("need")?.trim()?.ifEmpty { null },
            opened = false, tabId = handoffObj?.optJSONObject("target")?.optNonNullString("tabId")?.trim()?.ifEmpty { null },
            isSignIn = isSignIn,
            canCancel = true,
            allowsDecline = isSignIn,
            responseCapability = capability,
        )
    }

    /** Parses `handoff_take_over` RPC JSON result into [ThreadHandoffHumanDetails]. */
    fun parseHandoffTakeOverHuman(rawJson: String, fallbackLocation: String?): ThreadHandoffHumanDetails? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return fallbackLocation?.let {
            ThreadHandoffHumanDetails(location = it)
        }
        val takeOver = root.optJSONObject("handoffTakeOver")
            ?: root.optJSONObject("value")?.optJSONObject("handoffTakeOver")
            ?: root.optJSONObject("human")
            ?: root
        val humanObj = takeOver.optJSONObject("human") ?: takeOver
        val location = humanObj.optNonNullString("location").trim()
            .ifEmpty { fallbackLocation.orEmpty() }
        val fingerprint = humanObj.optNonNullString("fingerprint").trim().ifEmpty { null }
        val rawUrl = humanObj.optNonNullString("url").trim().ifEmpty { null }
        val safeUrl = rawUrl?.takeIf { SAFE_HTTPS_URL.matches(it) }
        val userCode = humanObj.optNonNullString("userCode").trim().ifEmpty { null }
        val command = humanObj.optNonNullString("command").trim().ifEmpty { null }
        if (location.isEmpty() && fingerprint == null && safeUrl == null && userCode == null && command == null) {
            return null
        }
        return ThreadHandoffHumanDetails(
            location = location,
            fingerprint = fingerprint,
            url = safeUrl,
            userCode = userCode,
            command = command,
        )
    }

    /** Parses a canonical `request.opened` (`kind == "usage_limit"`) or usage-limit error object. */
    fun parseUsageLimitRecovery(
        obj: JSONObject,
        environmentId: String,
        threadId: String,
    ): ThreadUsageLimitRecoveryModel? {
        val kindTag = obj.optNonNullString("kind").trim().lowercase()
        val failureClass = obj.optJSONObject("failure")?.optNonNullString("class")?.trim()?.lowercase().orEmpty()
        val errorCode = obj.optNonNullString("errorCode").trim()
            .ifEmpty { obj.optNonNullString("lastErrorCode").trim() }
            .ifEmpty { obj.optJSONObject("failure")?.optNonNullString("code")?.trim().orEmpty() }
            .ifEmpty { null }
        val isWorkspaceLimit = errorCode == CHATGPT_WORKSPACE_USAGE_LIMIT_CODE
        val isChatGptLimit = isWorkspaceLimit || errorCode == CHATGPT_USAGE_LIMIT_CODE
        if (kindTag != "usage_limit" && failureClass != "usage_limit" && !isChatGptLimit) return null

        val requestId = obj.optNonNullString("requestId").trim().ifEmpty { null }
        val runId = obj.optNonNullString("runId").trim().ifEmpty { null }
        val summary = obj.optNonNullString("summary").trim()
            .ifEmpty { usageLimitContext(obj.optNonNullString("context").trim()) }
            .ifEmpty { obj.optJSONObject("failure")?.optNonNullString("message")?.trim().orEmpty() }
            .ifEmpty { USAGE_LIMIT_SUMMARY }
        val resetAt = obj.optNonNullString("resetAt").trim()
            .ifEmpty { obj.optNonNullString("usageLimitResetAt").trim() }
            .ifEmpty { null }
        val resetUnknown = obj.optBoolean("resetUnknown", resetAt == null)
        return ThreadUsageLimitRecoveryModel(
            requestId = requestId,
            runId = runId,
            threadId = threadId,
            environmentId = environmentId,
            summary = summary,
            resetAt = resetAt,
            resetUnknown = resetUnknown,
            errorCode = errorCode,
            isChatGptLimit = isChatGptLimit,
            isWorkspaceLimit = isWorkspaceLimit,
            canSchedule = resetAt != null,
        )
    }

    /** Converts a thread-matched [InboxQueueItem] (`SECRET`), which is not [ThreadPendingSecretRequest.isNamed] while only its summary is here. */
    fun fromInboxSecret(item: InboxQueueItem): ThreadPendingSecretRequest? {
        if (item.kind != InboxQueueKind.SECRET || item.isClosedSummary()) return null
        val reqId = item.requestId?.takeIf { it.isNotBlank() } ?: item.id
        val facts = SecretRequestFactsStore.of(reqId) // An inbox item does not say what kind of secret it asks for.
        return ThreadPendingSecretRequest(
            requestId = reqId,
            threadId = item.threadId,
            environmentId = item.environmentId.orEmpty(),
            label = item.title.ifBlank { "Secret requested" },
            reason = item.detail.orEmpty(),
            kind = facts?.kind ?: item.secretKind,
            placeholder = facts?.placeholder ?: item.secretPlaceholder,
            pendingHandoff = item.secretPendingHandoff,
            providers = item.secretProviders,
            privacyNote = item.secretPrivacyNote ?: DEFAULT_SECRET_PRIVACY_NOTE,
            responseCapability = if (item.responseCapability == InboxResponseCapability.NOT_RESUMABLE) {
                RequestResponseCapability.NOT_RESUMABLE
            } else {
                RequestResponseCapability.LIVE
            },
            inboxItem = item,
        )
    }

    /** Converts a thread-matched [InboxQueueItem] (`HANDOFF`) into [ThreadPendingHandoffRequest]. */
    fun fromInboxHandoff(item: InboxQueueItem): ThreadPendingHandoffRequest? {
        if (item.kind != InboxQueueKind.HANDOFF || item.isClosedSummary()) return null
        val reqId = item.requestId?.takeIf { it.isNotBlank() } ?: item.id
        val targetKind = when {
            item.desktopHandoff -> ThreadHandoffTargetKind.DESKTOP
            item.handoffKind == InboxHandoffKind.BROWSER -> ThreadHandoffTargetKind.BROWSER
            else -> ThreadHandoffTargetKind.OTHER
        }
        return ThreadPendingHandoffRequest(
            requestId = reqId,
            threadId = item.threadId,
            environmentId = item.environmentId.orEmpty(),
            title = item.title.ifBlank { "Finish a step" },
            reason = item.detail.orEmpty(),
            targetKind = targetKind,
            location = item.handoffLocation,
            opened = item.handoffOpened, need = item.handoffNeed, tabId = item.handoffTabId,
            isSignIn = InboxHandoffAction.DECLINED in item.handoffActions,
            isAppRequest = item.handoffApps.isNotEmpty(),
            apps = item.handoffApps,
            canCancel = InboxHandoffAction.CANCELLED in item.handoffActions,
            allowsDecline = InboxHandoffAction.DECLINED in item.handoffActions,
            responseCapability = if (item.responseCapability == InboxResponseCapability.NOT_RESUMABLE) {
                RequestResponseCapability.NOT_RESUMABLE
            } else {
                RequestResponseCapability.LIVE
            },
            inboxItem = item,
        )
    }

    /**
     * Derives fallback pending secret requests from [snapshot] items ONLY when no live
     * [InboxQueueClient] is attached and ONLY from the latest unsettled segment (never resurrecting
     * historical resolved/expired requests that preceded a subsequent user/assistant message).
     */
    fun fallbackSecretsFromSnapshot(
        snapshot: ThreadDetailSnapshot,
        environmentId: String,
        rawThreadId: String,
        existingIds: Set<String>,
        dismissedIds: Set<String>,
    ): List<ThreadPendingSecretRequest> = latestOpenSegmentItems(snapshot.items).mapNotNull { item ->
        if (item.kind != ThreadMessageKind.SYSTEM || item.authorLabel != SECRET_REQUEST_AUTHOR_LABEL) return@mapNotNull null
        if (item.id in existingIds || item.id in dismissedIds) return@mapNotNull null
        val metaKind = when (item.revision?.removePrefix("secretKind:")) {
            "login" -> InboxSecretKind.LOGIN
            "card" -> InboxSecretKind.CARD
            else -> InboxSecretKind.SECRET
        }
        val hostLabel = snapshot.environmentName.ifBlank { "your computer" }
        ThreadPendingSecretRequest(
            requestId = item.id,
            threadId = rawThreadId,
            environmentId = environmentId,
            label = item.deliverySenderLabel?.takeIf { it.isNotBlank() } ?: item.body.ifBlank { "Secret requested" },
            reason = item.body.takeIf { it != item.deliverySenderLabel }.orEmpty(),
            kind = metaKind,
            privacyNote = "Stored encrypted on $hostLabel. Never sent to the model or logs.",
        )
    }

    /**
     * Derives fallback pending handoff requests from [snapshot] items ONLY when no live
     * [InboxQueueClient] is attached and ONLY from the latest unsettled segment.
     */
    fun fallbackHandoffsFromSnapshot(
        snapshot: ThreadDetailSnapshot,
        environmentId: String,
        rawThreadId: String,
        existingIds: Set<String>,
        dismissedIds: Set<String>,
    ): List<ThreadPendingHandoffRequest> = latestOpenSegmentItems(snapshot.items).mapNotNull { item ->
        if (item.kind != ThreadMessageKind.SYSTEM || item.authorLabel != HANDOFF_REQUEST_AUTHOR_LABEL) return@mapNotNull null
        if (item.id in existingIds || item.id in dismissedIds) return@mapNotNull null
        val targetKind = when (item.revision?.removePrefix("handoffTarget:")) {
            "browser" -> ThreadHandoffTargetKind.BROWSER
            "desktop" -> ThreadHandoffTargetKind.DESKTOP
            "phone" -> ThreadHandoffTargetKind.PHONE
            else -> ThreadHandoffTargetKind.OTHER
        }
        ThreadPendingHandoffRequest(
            requestId = item.id,
            threadId = rawThreadId,
            environmentId = environmentId,
            title = item.deliverySenderLabel?.takeIf { it.isNotBlank() } ?: item.body.ifBlank { "Finish a step" },
            reason = item.body.takeIf { it != item.deliverySenderLabel }.orEmpty(),
            targetKind = targetKind,
            location = item.deliverySenderThreadId?.takeIf { !it.contains("://") },
        )
    }

    /**
     * Derives an active [ThreadUsageLimitRecoveryModel] ONLY from the tail of the latest run when
     * no newer user message or settled assistant reply followed it (never resurrecting old limits).
     */
    fun extractUsageLimitRecovery(
        snapshot: ThreadDetailSnapshot,
        environmentId: String,
        rawThreadId: String,
        dismissedKeys: Set<String>,
        autoResume: Boolean = false,
        snoozed: Boolean = false,
    ): ThreadUsageLimitRecoveryModel? {
        if (snapshot.isStreaming) return null
        val latestRunId = snapshot.runBoundaries.lastOrNull()?.runId
            ?: snapshot.items.firstNotNullOfOrNull { it.runId }
        val limitItem = latestOpenSegmentItems(snapshot.items).firstOrNull { item ->
            val call = item.toolCall ?: return@firstOrNull false
            call.isUsageLimit && (latestRunId == null || item.runId == null || item.runId == latestRunId)
        } ?: return null
        val requestId = limitItem.id.takeIf { it.isNotBlank() && !it.startsWith("item-") }
        val runId = limitItem.runId ?: latestRunId
        val dismissKey = requestId ?: runId ?: limitItem.id
        if (dismissKey in dismissedKeys) return null
        val summary = limitItem.toolCall?.outputPreview?.takeIf { it.isNotBlank() }
            ?: limitItem.toolCall?.summary?.takeIf { it.isNotBlank() }
            ?: "Usage limit reached."
        val (resetAt, errorCode) = decodeUsageLimitRevision(limitItem.revision)
        val lowerSummary = summary.lowercase()
        val isWorkspaceLimit = errorCode == CHATGPT_WORKSPACE_USAGE_LIMIT_CODE ||
            (lowerSummary.contains("chatgpt") && lowerSummary.contains("workspace"))
        val isChatGptLimit = isWorkspaceLimit ||
            errorCode == CHATGPT_USAGE_LIMIT_CODE ||
            lowerSummary.contains("chatgpt")
        return ThreadUsageLimitRecoveryModel(
            requestId = requestId,
            runId = runId,
            threadId = rawThreadId,
            environmentId = environmentId,
            summary = summary,
            resetAt = resetAt,
            resetUnknown = resetAt == null,
            errorCode = errorCode,
            isChatGptLimit = isChatGptLimit,
            isWorkspaceLimit = isWorkspaceLimit,
            canSchedule = resetAt != null,
            autoResume = autoResume,
            snoozed = snoozed,
        )
    }

    /** Encodes usage-limit `resetAt` and `errorCode` compactly into `ThreadFeedItem.revision`. */
    internal fun encodeUsageLimitRevision(resetAt: String?, errorCode: String?): String? {
        val cleanReset = resetAt?.trim()?.takeIf { it.isNotEmpty() }
        val cleanCode = errorCode?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanReset == null && cleanCode == null) return null
        return buildString {
            append("usageMeta:")
            if (cleanReset != null) append("resetAt=").append(cleanReset)
            if (cleanCode != null) {
                if (cleanReset != null) append('|')
                append("code=").append(cleanCode)
            }
        }
    }

    private fun decodeUsageLimitRevision(revision: String?): Pair<String?, String?> {
        if (revision.isNullOrBlank()) return null to null
        if (revision.startsWith("usageResetAt:")) {
            return revision.removePrefix("usageResetAt:").trim().ifEmpty { null } to null
        }
        if (!revision.startsWith("usageMeta:")) return null to null
        var resetAt: String? = null
        var errorCode: String? = null
        revision.removePrefix("usageMeta:").split('|').forEach { part ->
            when {
                part.startsWith("resetAt=") -> resetAt = part.removePrefix("resetAt=").trim().ifEmpty { null }
                part.startsWith("code=") -> errorCode = part.removePrefix("code=").trim().ifEmpty { null }
            }
        }
        return resetAt to errorCode
    }

    /**
     * Returns only the newest-first prefix of [itemsNewestFirst] before the first subsequent user
     * turn or settled assistant response so historical resolved items are never resurrected.
     */
    private fun latestOpenSegmentItems(itemsNewestFirst: List<ThreadFeedItem>): List<ThreadFeedItem> {
        val out = ArrayList<ThreadFeedItem>()
        for (item in itemsNewestFirst) {
            if (item.kind == ThreadMessageKind.USER ||
                (item.kind == ThreadMessageKind.ASSISTANT && !item.isStreaming)
            ) {
                break
            }
            out.add(item)
        }
        return out
    }

    /**
     * True when [attachment] represents a server-uploaded attachment id eligible for
     * `delete_attachment_upload` (`uriString == null` with non-blank server id; local un-uploaded
     * picker picks always carry `uriString != null`, matching `LiveGoatCoreClientActions.kt:213`).
     */
    fun isServerUploadedAttachment(attachment: ComposerAttachment): Boolean =
        attachment.id.isNotBlank() && attachment.uriString == null

    /**
     * PR `#6872` (`#6592`): deletes a server-uploaded attachment via `delete_attachment_upload`,
     * routing fleet machines through their relaying transport host and treating `not_found` cleanly.
     */
    suspend fun deleteAttachmentUploadBestEffort(
        coreClient: GoatCoreClient,
        environmentId: String?,
        attachment: ComposerAttachment,
    ): CoreActionResult {
        if (!isServerUploadedAttachment(attachment)) return CoreActionResult.Accepted
        val rpc = coreClient as? LiveViewHostRpc ?: return CoreActionResult.Accepted
        val (transportEnv, _) = resolveFleetTransportAndMachine(coreClient, environmentId)
        val params = JSONObject().put("attachmentId", attachment.id.trim())
        return when (
            val res = rpc.performLiveViewRpc(
                environmentId = transportEnv,
                method = "delete_attachment_upload",
                params = params,
                clientRequestId = "crq-${UUID.randomUUID()}",
            )
        ) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> {
                if (res.message.contains("not_found", ignoreCase = true) ||
                    res.message.contains("not found", ignoreCase = true)
                ) {
                    CoreActionResult.Accepted
                } else if (res.isUnavailable) {
                    CoreActionResult.Unavailable(res.message)
                } else {
                    CoreActionResult.Rejected(res.message)
                }
            }
        }
    }

    /** Resolves fleet `(transportEnvironmentId, machineRef?)` without reflection for [LiveViewHostRpc] calls. */
    fun resolveFleetTransportAndMachine(
        coreClient: GoatCoreClient,
        targetEnvironmentId: String?,
    ): Pair<String?, JSONObject?> {
        val clean = targetEnvironmentId?.trim()?.takeIf { it.isNotEmpty() } ?: return null to null
        val catalogEnv = coreClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == clean }
        val fleet = catalogEnv?.fleet
        if (fleet != null && fleet.transportEnvironmentId.isNotBlank()) {
            val label = catalogEnv.label.takeIf { it.isNotBlank() }
                ?: coreClient.workspace.value.hosts.firstOrNull { it.id == clean }?.name
                ?: clean
            val safeName = label
                .filterNot { it.isISOControl() || it == '\u2028' || it == '\u2029' }
                .trim()
                .ifEmpty { clean }
                .take(256)
            val machineRef = JSONObject().put("nodeId", clean).put("name", safeName)
            return fleet.transportEnvironmentId to machineRef
        }
        return clean to null
    }

    internal fun isSafeExternalUrl(url: String): Boolean = SAFE_HTTP_OR_HTTPS_URL.matches(url.trim())

    /** Strictly requires `https://` for sensitive sign-in handoff URLs (Finding #13). */
    internal fun isSafeHttpsUrl(url: String): Boolean = SAFE_HTTPS_URL.matches(url.trim()) && !isWebLinkNeverFromAMessage(url)

    internal fun matchesThread(item: InboxQueueItem, rawThreadId: String, environmentId: String): Boolean {
        val parsed = HostScopedThreadId.parse(item.threadId, item.environmentId.orEmpty())
        if (parsed.threadId != rawThreadId) return false
        val itemEnv = parsed.environmentId.ifBlank { item.environmentId.orEmpty() }
        return environmentId.isBlank() || itemEnv.isBlank() || itemEnv == environmentId
    }

    /**
     * Parses a wire `secret_request`, `human_handoff`, or `request.opened` (`secret`/`handoff`/`usage_limit`)
     * object into a [ThreadFeedItem] carrying structured metadata without overflowing `LiveGoatCoreClientItemParser`.
     */
    internal fun parseSpecialRequestFeedItem(
        obj: JSONObject,
        id: String,
        timestampLabel: String,
        runId: String?,
        tsMs: Long?,
        seq: Long?,
    ): ThreadFeedItem? {
        val kindTag = obj.optNonNullString("kind").trim().lowercase()
        val typeTag = obj.optNonNullString("type").trim().lowercase()
        if (typeTag == "secret_request" || (typeTag == "request.opened" && kindTag == "secret")) {
            val parsed = parseSecretRequest(obj, environmentId = "", threadId = "") ?: return null
            val kindWire = when (parsed.kind) {
                InboxSecretKind.LOGIN -> "login"
                InboxSecretKind.CARD -> "card"
                InboxSecretKind.SECRET -> "secret"
            }
            return ThreadFeedItem(
                id = parsed.requestId,
                kind = ThreadMessageKind.SYSTEM,
                authorLabel = SECRET_REQUEST_AUTHOR_LABEL,
                body = parsed.reason.ifBlank { parsed.label },
                timestampLabel = timestampLabel,
                runId = runId,
                createdAtEpochMs = tsMs,
                seq = seq,
                revision = "secretKind:$kindWire",
                deliverySenderLabel = parsed.label,
            )
        }
        if (typeTag == "human_handoff" || (typeTag == "request.opened" && (kindTag == "handoff" || kindTag == "signin"))) {
            val parsed = parseHandoffRequest(obj, environmentId = "", threadId = "") ?: return null
            val targetWire = when (parsed.targetKind) {
                ThreadHandoffTargetKind.BROWSER -> "browser"
                ThreadHandoffTargetKind.DESKTOP -> "desktop"
                ThreadHandoffTargetKind.PHONE -> "phone"
                ThreadHandoffTargetKind.OTHER -> "other"
            }
            return ThreadFeedItem(
                id = parsed.requestId,
                kind = ThreadMessageKind.SYSTEM,
                authorLabel = HANDOFF_REQUEST_AUTHOR_LABEL,
                body = parsed.reason.ifBlank { parsed.title },
                timestampLabel = timestampLabel,
                runId = runId,
                createdAtEpochMs = tsMs,
                seq = seq,
                revision = "handoffTarget:$targetWire",
                deliverySenderLabel = parsed.title,
                deliverySenderThreadId = parsed.location,
            )
        }
        if (typeTag == "request.opened" && kindTag == "usage_limit") {
            val parsed = parseUsageLimitRecovery(obj, environmentId = "", threadId = "") ?: return null
            return ThreadFeedItem(
                id = parsed.requestId ?: id,
                kind = ThreadMessageKind.TOOL,
                authorLabel = "Error",
                body = "",
                timestampLabel = timestampLabel,
                toolCall = si.goat.mobile.features.threads.ToolCallPayload(
                    toolName = "error",
                    commandOrPath = "",
                    summary = parsed.summary,
                    outputPreview = parsed.summary,
                    status = si.goat.mobile.features.threads.ToolCallStatus.FAILED,
                    durationLabel = "",
                    itemType = "error",
                    isSevereError = true,
                    isUsageLimit = true,
                ),
                runId = parsed.runId ?: runId,
                createdAtEpochMs = tsMs,
                seq = seq,
                revision = encodeUsageLimitRevision(parsed.resetAt, parsed.errorCode),
            )
        }
        return null
    }

    internal fun parseMessageAttachments(obj: JSONObject): List<ComposerAttachment> {
        val files = obj.optJSONArray("attachments") ?: return emptyList()
        return buildList {
            for (i in 0 until files.length()) {
                val file = files.optJSONObject(i) ?: continue
                val id = file.optString("id").takeIf { it.isNotBlank() && !file.isNull("id") } ?: continue
                val name = file.optString("name", id).ifBlank { id }
                val rawMime = file.optString("mimeType").takeUnless { file.isNull("mimeType") }?.trim()
                val ext = name.substringAfterLast('.', "").lowercase()
                val isImageExt = ext in setOf("png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "bmp", "avif")
                val image = file.optString("type").equals("image", ignoreCase = true) ||
                    rawMime?.startsWith("image/", ignoreCase = true) == true ||
                    (rawMime.isNullOrBlank() && isImageExt)
                val resolvedMime = rawMime?.takeIf { it.isNotEmpty() } ?: if (image) {
                    when (ext) {
                        "jpg", "jpeg" -> "image/jpeg"
                        "gif" -> "image/gif"
                        "webp" -> "image/webp"
                        "heic" -> "image/heic"
                        "heif" -> "image/heif"
                        else -> "image/png"
                    }
                } else {
                    null
                }
                add(
                    ComposerAttachment(
                        id = id,
                        name = name,
                        kind = if (image) si.goat.mobile.features.threads.AttachmentKind.IMAGE else si.goat.mobile.features.threads.AttachmentKind.FILE,
                        sizeLabel = "",
                        mimeType = resolvedMime,
                        sizeBytes = file.optLong("sizeBytes", -1).takeIf { it >= 0 },
                    ),
                )
            }
        }
    }

    private fun parseResponseCapability(obj: JSONObject, nestedItem: JSONObject?): RequestResponseCapability {
        val raw = obj.optNonNullString("responseCapability").trim()
            .ifEmpty { nestedItem?.optNonNullString("responseCapability")?.trim().orEmpty() }
        return if (raw.isEmpty() || raw.equals("live", ignoreCase = true)) {
            RequestResponseCapability.LIVE
        } else {
            RequestResponseCapability.NOT_RESUMABLE
        }
    }

    private fun sanitizeValueFreeHandoffText(raw: String): String =
        raw.replace('\r', ' ').replace('\n', ' ').trim().take(200)

    /**
     * Extracts an active held-turn `nativeTurnId` from `ThreadCard.startHold` (`ServerQueueAndHoldStore`)
     * or the latest unsettled segment (`heldTurn:<nativeTurnId>` revision or `start_hold`/`held_turn` item).
     */
    internal fun extractHeldTurnId(
        itemsNewestFirst: List<ThreadFeedItem>,
        scopedThreadId: String? = null,
    ): String? {
        scopedThreadId?.takeIf { it.isNotBlank() }?.let { key ->
            si.goat.mobile.features.threads.ServerQueueAndHoldStore.startHoldFor(key)?.nativeTurnId?.let { return it }
        }
        val fromItems = latestOpenSegmentItems(itemsNewestFirst).firstNotNullOfOrNull { item ->
            val fromRev = item.revision
                ?.takeIf { it.startsWith(HELD_TURN_REVISION_PREFIX) }
                ?.removePrefix(HELD_TURN_REVISION_PREFIX)
                ?.trim()
                ?.takeIf { it.isNotEmpty() }
            if (fromRev != null) return@firstNotNullOfOrNull fromRev
            val call = item.toolCall
            if (call != null && (call.itemType == "start_hold" || call.itemType == "held_turn")) {
                call.commandOrPath.trim().takeIf { it.isNotEmpty() }
            } else {
                null
            }
        }
        if (fromItems != null) return fromItems
        return itemsNewestFirst.firstNotNullOfOrNull { item ->
            item.runId?.let(si.goat.mobile.features.threads.ServerQueueAndHoldStore::startHoldByRunId)?.nativeTurnId
        }
    }

    /**
     * Resolves verified checkpoint turn numbers by `runId`: explicit `checkpointTurn:<N>` wire
     * tags always win; only when full untruncated history is loaded (`!hasMoreHistory && !atHistoryCap`)
     * do we assign 1-based ordinals from `runBoundaries`. Never fabricates turn indices on truncated history.
     */
    internal fun resolveCheckpointTurnsByRunId(
        snapshot: ThreadDetailSnapshot,
        atHistoryCap: Boolean,
    ): Map<String, Int> {
        val result = LinkedHashMap<String, Int>()
        snapshot.items.forEach { item ->
            if (item.toolCall?.itemType != "checkpoint") return@forEach
            val runId = item.runId?.takeIf { it.isNotBlank() } ?: return@forEach
            val explicit = item.revision
                ?.takeIf { it.startsWith(CHECKPOINT_TURN_REVISION_PREFIX) }
                ?.removePrefix(CHECKPOINT_TURN_REVISION_PREFIX)
                ?.trim()
                ?.toIntOrNull()
                ?.takeIf { it > 0 }
            if (explicit != null) result[runId] = explicit
        }
        if (!snapshot.hasMoreHistory && snapshot.gaps.isEmpty() && !atHistoryCap) {
            val checkpointRunIds = snapshot.items
                .filter { it.toolCall?.itemType == "checkpoint" && !it.runId.isNullOrBlank() }
                .mapNotNullTo(HashSet()) { it.runId }
            snapshot.runBoundaries.forEachIndexed { idx, boundary ->
                if (boundary.runId in checkpointRunIds && boundary.runId !in result) {
                    result[boundary.runId] = idx + 1
                }
            }
        }
        return result
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}
