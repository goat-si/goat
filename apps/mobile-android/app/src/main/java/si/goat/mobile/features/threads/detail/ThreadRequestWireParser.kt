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
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

/** Target kind for a pending in-thread human handoff (`crates/goat2-contracts/src/handoff_request.rs`). */
enum class ThreadHandoffTargetKind {
    BROWSER,
    DESKTOP,
    PHONE,
    OTHER,
}

/** Human-only takeover details returned by `handoff_take_over` (never logged or persisted). */
data class ThreadHandoffHumanDetails(
    val location: String,
    val fingerprint: String? = null,
    val url: String? = null,
    val userCode: String? = null,
    val command: String? = null,
)

/** In-thread pending secret request (`B18-DTL-01` / `S2-13`, RN `SecretRequestCard.tsx`). */
data class ThreadPendingSecretRequest(
    val requestId: String,
    val threadId: String,
    val environmentId: String,
    val label: String,
    val reason: String = "",
    val kind: InboxSecretKind = InboxSecretKind.SECRET,
    val placeholder: String? = null,
    val pendingHandoff: Boolean = false,
    val providers: List<InboxSecretProvider> = emptyList(),
    val privacyNote: String = DEFAULT_SECRET_PRIVACY_NOTE,
    val responseCapability: RequestResponseCapability = RequestResponseCapability.LIVE,
    val inboxItem: InboxQueueItem? = null,
)

/** In-thread pending human handoff request (`B18-DTL-01` / `S2-13`, RN `HumanHandoffCard.tsx`). */
data class ThreadPendingHandoffRequest(
    val requestId: String,
    val threadId: String,
    val environmentId: String,
    val title: String,
    val reason: String = "",
    val targetKind: ThreadHandoffTargetKind = ThreadHandoffTargetKind.OTHER,
    val location: String? = null,
    val expiresAt: String? = null,
    val opened: Boolean = false,
    val humanDetails: ThreadHandoffHumanDetails? = null,
    val isSignIn: Boolean = false,
    val isAppRequest: Boolean = false,
    val apps: List<String> = emptyList(),
    val canCancel: Boolean = true,
    val allowsDecline: Boolean = false,
    val responseCapability: RequestResponseCapability = RequestResponseCapability.LIVE,
    val inboxItem: InboxQueueItem? = null,
)

/** In-thread usage limit recovery model (`B18-DTL-01` / `S2-13`, RN `UsageLimitRecoveryCard.tsx`). */
data class ThreadUsageLimitRecoveryModel(
    val requestId: String?,
    val runId: String?,
    val threadId: String,
    val environmentId: String,
    val summary: String,
    val resetAt: String? = null,
    val resetUnknown: Boolean = false,
    val errorCode: String? = null,
    val isChatGptLimit: Boolean = false,
    val isWorkspaceLimit: Boolean = false,
    val canSchedule: Boolean = false,
    val autoResume: Boolean = false,
    val snoozed: Boolean = false,
)

/** Parsed attribution & automation metadata for a wire `user_message` or `input.accepted`. */
internal data class ThreadUserAttribution(
    val isAutomation: Boolean,
    val isAgent: Boolean,
    val scheduledTaskId: String?,
    val taskTitle: String?,
    val displayText: String,
    val agentSenderLabel: String?,
)

internal const val DEFAULT_SECRET_PRIVACY_NOTE =
    "Stored encrypted on your computer. Never sent to the model or logs."
internal const val AUTOMATION_AUTHOR_LABEL = "Automation"
internal const val SCHEDULED_TASK_REVISION_PREFIX = "scheduledTask:"
internal const val SECRET_REQUEST_AUTHOR_LABEL = "Secret request"
internal const val HANDOFF_REQUEST_AUTHOR_LABEL = "Handoff"
internal const val CHATGPT_USAGE_LIMIT_CODE = "chatgpt_usage_limit"
internal const val CHATGPT_WORKSPACE_USAGE_LIMIT_CODE = "chatgpt_workspace_usage_limit"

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
    private val LOCAL_PICKER_ID_REGEX = Regex("""^(?:att|local|picker|draft)-\d+$""")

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
            expiresAt = expiresAt,
            opened = false,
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
            .ifEmpty { obj.optNonNullString("context").trim() }
            .ifEmpty { obj.optJSONObject("failure")?.optNonNullString("message")?.trim().orEmpty() }
            .ifEmpty { "Usage limit reached." }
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

    /** Converts a thread-matched [InboxQueueItem] (`SECRET`) into [ThreadPendingSecretRequest]. */
    fun fromInboxSecret(item: InboxQueueItem): ThreadPendingSecretRequest? {
        if (item.kind != InboxQueueKind.SECRET) return null
        val reqId = item.requestId?.takeIf { it.isNotBlank() } ?: item.id
        return ThreadPendingSecretRequest(
            requestId = reqId,
            threadId = item.threadId,
            environmentId = item.environmentId.orEmpty(),
            label = item.title.ifBlank { "Secret requested" },
            reason = item.detail.orEmpty(),
            kind = item.secretKind,
            placeholder = item.secretPlaceholder,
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
        if (item.kind != InboxQueueKind.HANDOFF) return null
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
            opened = item.handoffOpened,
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

    /** Derives pending secret requests from [snapshot] items not already covered by [existingIds]. */
    fun fallbackSecretsFromSnapshot(
        snapshot: ThreadDetailSnapshot,
        environmentId: String,
        rawThreadId: String,
        existingIds: Set<String>,
        dismissedIds: Set<String>,
    ): List<ThreadPendingSecretRequest> = snapshot.items.mapNotNull { item ->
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

    /** Derives pending handoff requests from [snapshot] items not already covered by [existingIds]. */
    fun fallbackHandoffsFromSnapshot(
        snapshot: ThreadDetailSnapshot,
        environmentId: String,
        rawThreadId: String,
        existingIds: Set<String>,
        dismissedIds: Set<String>,
    ): List<ThreadPendingHandoffRequest> = snapshot.items.mapNotNull { item ->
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

    /** Derives an active [ThreadUsageLimitRecoveryModel] from the latest run's usage-limit error item. */
    fun extractUsageLimitRecovery(
        snapshot: ThreadDetailSnapshot,
        environmentId: String,
        rawThreadId: String,
        dismissedKeys: Set<String>,
    ): ThreadUsageLimitRecoveryModel? {
        if (snapshot.isStreaming) return null
        val latestRunId = snapshot.runBoundaries.lastOrNull()?.runId
            ?: snapshot.items.firstNotNullOfOrNull { it.runId }
        val limitItem = snapshot.items.firstOrNull { item ->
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
        val resetAt = limitItem.revision?.removePrefix("usageResetAt:")?.takeIf { it.isNotBlank() }
        return ThreadUsageLimitRecoveryModel(
            requestId = requestId,
            runId = runId,
            threadId = rawThreadId,
            environmentId = environmentId,
            summary = summary,
            resetAt = resetAt,
            resetUnknown = resetAt == null,
            canSchedule = resetAt != null,
        )
    }

    /** True when [attachment] represents a server-uploaded attachment id eligible for `delete_attachment_upload`. */
    fun isServerUploadedAttachment(attachment: ComposerAttachment): Boolean {
        val id = attachment.id.trim()
        if (id.isEmpty()) return false
        if (attachment.uriString != null && LOCAL_PICKER_ID_REGEX.matches(id)) return false
        if (LOCAL_PICKER_ID_REGEX.matches(id)) return false
        return true
    }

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
                revision = parsed.resetAt?.let { "usageResetAt:$it" },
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

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}

/** True when [item] is an automation-triggered prompt (`createdBy == "automation"` or `scheduledTaskId`). */
fun isAutomationFeedItem(item: ThreadFeedItem): Boolean =
    item.kind == ThreadMessageKind.USER &&
        (item.authorLabel == AUTOMATION_AUTHOR_LABEL ||
            item.revision?.startsWith(SCHEDULED_TASK_REVISION_PREFIX) == true)

/** Extracts the `scheduledTaskId` carried by an automation [ThreadFeedItem], or null. */
fun resolveAutomationScheduledTaskId(item: ThreadFeedItem): String? =
    item.revision
        ?.takeIf { it.startsWith(SCHEDULED_TASK_REVISION_PREFIX) }
        ?.removePrefix(SCHEDULED_TASK_REVISION_PREFIX)
        ?.trim()
        ?.takeIf { it.isNotEmpty() }
