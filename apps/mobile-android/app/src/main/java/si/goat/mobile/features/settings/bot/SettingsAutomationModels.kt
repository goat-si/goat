package si.goat.mobile.features.settings.bot

import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsBackupModel
import si.goat.mobile.features.settings.SettingsBotMember
import si.goat.mobile.features.settings.SettingsChannel
import si.goat.mobile.features.settings.SettingsChannelPlatform
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsConnectorAccess
import si.goat.mobile.features.settings.SettingsConnectorApproval
import si.goat.mobile.features.settings.SettingsConnectorStatus
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsGoatBotPrefs
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.pages.archived
import si.goat.mobile.features.settings.pages.choice

/**
 * Pure data models, RN presentation helpers, and preview mutation handlers for Wave 12F follow-up
 * Automation pages:
 * - GOAT Bot (RN SettingsGoatBotRouteScreen.tsx:112-813, MobileBackupModelsSection.tsx:1-205)
 * - Channels (RN SettingsChannelsRouteScreen.tsx:80-167, mobileBotChannels.ts:16-302, MobileBotChannelsParts.tsx:439-583)
 * - Connectors (RN SettingsConnectorsRouteScreen.tsx:86-713)
 */

data class SettingsModelChoice(
    val id: String,
    val label: String,
    val provider: String,
    val modelSlug: String = id.removePrefix("$provider:").ifBlank { id },
) {
    /** Canonical wire model slug sent to `update_bot` (never the human display [label]). */
    val canonicalModelId: String
        get() = modelSlug.ifBlank { id.removePrefix("$provider:").ifBlank { id } }
}

enum class SettingsChannelStatus(val label: String) {
    DISABLED("Off"),
    CONNECTING("Connecting"),
    CONNECTED("Connected"),
    RECONNECTING("Reconnecting"),
    ERROR("Error"),
}

enum class SettingsConnectorApprovalKind {
    DRAFT_TO_SEND,
    INSTALL,

    /** One connector tool call that waits for a person. */
    EXTERNAL_ACTION,
}

/** Shown where the computer did not report the fast reply settings, so changing them would erase the rest. */
internal const val FAST_REPLIES_UNKNOWN = "This computer has not said whether fast replies are on. Change this in GOAT on the computer."
internal const val FAST_REPLIES_DETAIL = "Quick messages may use a faster model from the same provider. The fast model is chosen in GOAT on the computer."
internal const val BOT_ALERTS_FOOTER = "Choose which bot events from this computer alert you."

/** Pure helpers for GOAT Bot settings (RN SettingsGoatBotRouteScreen.tsx:76-832). */
object SettingsGoatBotLogic {
    fun homeCandidates(snapshot: SettingsSuiteSnapshot): List<SettingsEnvironment> =
        snapshot.environments.filter { it.supportsHome }

    fun isHomeSupported(snapshot: SettingsSuiteSnapshot): Boolean =
        homeCandidates(snapshot).isNotEmpty() && !snapshot.legacyPrimarySelection

    fun currentHomeEnvironment(snapshot: SettingsSuiteSnapshot): SettingsEnvironment? {
        val prefs = snapshot.goatBot
        val candidates = homeCandidates(snapshot)
        return prefs.homeEnvironmentId?.let { id -> candidates.firstOrNull { it.id == id } }
            ?: prefs.homeComputer?.let { name -> candidates.firstOrNull { it.label == name } }
    }

    fun isHomeClaimed(snapshot: SettingsSuiteSnapshot): Boolean =
        snapshot.goatBot.homeEnvironmentId != null || !snapshot.goatBot.homeComputer.isNullOrBlank()

    fun isHomeConnected(snapshot: SettingsSuiteSnapshot): Boolean =
        currentHomeEnvironment(snapshot)?.connected == true

    fun isWritable(snapshot: SettingsSuiteSnapshot, environmentId: String): Boolean {
        val allowed = snapshot.goatBot.writableEnvironmentIds ?: return true
        return environmentId in allowed
    }

    /** The home computer's own answer to whether this phone may change its settings. */
    fun canChangeAlerts(snapshot: SettingsSuiteSnapshot): Boolean =
        currentHomeEnvironment(snapshot)?.let { it.connected && it.settingsWrite } == true

    /** Status summary above the Computers list (RN SettingsGoatBotRouteScreen.tsx:101-110). */
    fun homeStatusLabel(snapshot: SettingsSuiteSnapshot, busy: Boolean): String {
        if (busy) return "Saving\u2026"
        val prefs = snapshot.goatBot
        val homeEnv = currentHomeEnvironment(snapshot)
        if (!isHomeClaimed(snapshot)) return "Not chosen yet"
        if (homeEnv == null) {
            val id = prefs.homeEnvironmentId?.take(8) ?: prefs.homeComputer.orEmpty()
            return if (prefs.homeEnvironmentId != null) "Not connected ($id)" else prefs.homeComputer ?: "Not chosen yet"
        }
        return if (!homeEnv.connected) "Waiting for ${homeEnv.label}" else homeEnv.label
    }

    /** Trailing value for each computer row (RN SettingsGoatBotRouteScreen.tsx:152-160). */
    fun computerRowValue(snapshot: SettingsSuiteSnapshot, env: SettingsEnvironment): String? {
        val current = currentHomeEnvironment(snapshot)
        val isCurrent = (current != null && current.id == env.id) ||
            (current == null && snapshot.goatBot.homeComputer == env.label)
        return when {
            isCurrent -> "Current home"
            !env.connected -> "Offline"
            !isWritable(snapshot, env.id) -> "Permission required"
            else -> null
        }
    }

    fun activeBots(prefs: SettingsGoatBotPrefs): List<SettingsBotMember> {
        val main = SettingsBotMember(
            id = prefs.mainBotId,
            name = prefs.mainBotName.ifBlank { "GOAT Bot" },
            archived = false,
            purpose = prefs.mainBotPurpose,
            excludeSharedMemory = prefs.keepMemorySeparate,
            canManage = prefs.canEditProfile,
        )
        return listOf(main) + prefs.members.filter { !it.archived }
    }

    fun currentProviderLabel(prefs: SettingsGoatBotPrefs): String {
        if (prefs.modelProvider.isNotBlank()) return prefs.modelProvider
        return prefs.modelChoices.firstOrNull {
            it.canonicalModelId == prefs.model || it.label == prefs.model || it.id == prefs.model
        }?.provider ?: "current provider"
    }

    fun displayModelLabel(prefs: SettingsGoatBotPrefs): String {
        val raw = prefs.model.trim()
        if (raw.isEmpty()) return "Not chosen yet"
        return prefs.modelChoices.firstOrNull {
            it.canonicalModelId == raw || it.id == raw || it.label == raw
        }?.label ?: raw
    }

    fun displayBackupModelLabel(prefs: SettingsGoatBotPrefs, backup: SettingsBackupModel): String {
        val raw = backup.model.trim()
        return prefs.modelChoices.firstOrNull {
            it.id == backup.id ||
                (it.provider.equals(backup.provider, ignoreCase = true) && it.canonicalModelId == raw) ||
                it.canonicalModelId == raw ||
                it.label == raw
        }?.label ?: raw
    }

    fun selectBotModelMutation(choice: SettingsModelChoice): SettingsMutation.SelectBotModel =
        SettingsMutation.SelectBotModel(choice.canonicalModelId, choice.provider)

    fun addBackupModelMutation(choice: SettingsModelChoice): SettingsMutation.AddBackupModel =
        SettingsMutation.AddBackupModel(choice.id, choice.canonicalModelId, choice.provider)

    fun allowBackupModelConfirmation(
        botName: String,
        choice: SettingsModelChoice,
        fromProvider: String,
    ): SettingsConfirmation.AllowBackupModel = SettingsConfirmation.AllowBackupModel(
        bot = botName,
        model = choice.canonicalModelId,
        provider = choice.provider,
        fromProvider = fromProvider,
        modelLabel = choice.label,
    )

    /** Choices eligible to be added as backup models (RN MobileBackupModelsSection.tsx:115-121). */
    fun availableBackupChoices(prefs: SettingsGoatBotPrefs): List<SettingsModelChoice> {
        val existingIds = prefs.backupModels.filter { it.allowed }.map { it.id }.toSet()
        val existingModels = prefs.backupModels.filter { it.allowed }.map { it.model }.toSet()
        return prefs.modelChoices.filter { choice ->
            choice.canonicalModelId != prefs.model && choice.label != prefs.model && choice.id != prefs.model &&
                choice.id !in existingIds &&
                choice.canonicalModelId !in existingModels &&
                choice.label !in existingModels
        }
    }

    fun resetSessionLabel(botName: String, singleBot: Boolean): String =
        if (singleBot) "Reset session" else "Reset $botName's session"

    fun resetMemoryLabel(botName: String, singleBot: Boolean): String =
        if (singleBot) "Reset bot memory" else "Reset $botName's memory"
}

/** Pure helpers for Channels settings (RN SettingsChannelsRouteScreen.tsx:80-167, mobileBotChannels.ts:16-302). */
object SettingsChannelsLogic {
    fun computerName(snapshot: SettingsSuiteSnapshot): String? =
        snapshot.goatBot.channelsHome?.label
            ?: SettingsGoatBotLogic.currentHomeEnvironment(snapshot)?.label
            ?: snapshot.goatBot.homeComputer?.takeIf { it.isNotBlank() }
            ?: snapshot.environments.firstOrNull { it.connected }?.label
            ?: snapshot.environments.firstOrNull()?.label

    fun isComputerOnline(snapshot: SettingsSuiteSnapshot): Boolean {
        snapshot.goatBot.channelsHome?.let { return it.direct }
        val home = SettingsGoatBotLogic.currentHomeEnvironment(snapshot)
        if (home != null) return home.connected
        if (snapshot.environments.isEmpty()) return !snapshot.goatBot.homeComputer.isNullOrBlank()
        return snapshot.environments.any { it.connected }
    }

    fun connectedCount(channels: List<SettingsChannel>): Int =
        channels.count { it.connected && it.status != SettingsChannelStatus.DISABLED }

    fun summaryStatusLabel(channels: List<SettingsChannel>): String {
        val count = connectedCount(channels)
        return if (count == 1) "1 connected channel" else "$count connected channels"
    }

    fun platformLabel(platform: SettingsChannelPlatform): String = when (platform) {
        SettingsChannelPlatform.SLACK -> "Slack"
        SettingsChannelPlatform.DISCORD -> "Discord"
        SettingsChannelPlatform.TELEGRAM -> "Telegram"
    }

    fun platformSubtitle(platform: SettingsChannelPlatform): String = when (platform) {
        SettingsChannelPlatform.SLACK -> "Connect one or more Slack workspaces with 1-Click OAuth."
        SettingsChannelPlatform.DISCORD -> "Add GOAT to a Discord server with 1-Click OAuth2."
        SettingsChannelPlatform.TELEGRAM -> "Open @trygoat_ai_bot in Telegram to pair a DM or group chat."
    }

    fun connectCtaLabel(platform: SettingsChannelPlatform, existingConnectedCount: Int): String = when (platform) {
        SettingsChannelPlatform.SLACK ->
            if (existingConnectedCount > 0) "Add Slack Workspace" else "Connect Slack Workspace"
        SettingsChannelPlatform.DISCORD ->
            if (existingConnectedCount > 0) "Add Discord Server" else "Connect Discord"
        SettingsChannelPlatform.TELEGRAM ->
            if (existingConnectedCount > 0) "Link Another Telegram Chat" else "Connect Telegram"
    }

    fun visiblePlatforms(filter: SettingsChannelPlatform?): List<SettingsChannelPlatform> =
        if (filter == null) SettingsChannelPlatform.entries else listOf(filter)

    fun connectionsFor(channels: List<SettingsChannel>, platform: SettingsChannelPlatform): List<SettingsChannel> =
        channels.filter { it.platform == platform && it.connected }
}

/** Pure helpers for Connectors settings (RN SettingsConnectorsRouteScreen.tsx:86-713). */
object SettingsConnectorsLogic {
    fun originLabel(approval: SettingsConnectorApproval): String? = when {
        !approval.originBotName.isNullOrBlank() ->
            "Requested by ${approval.originBotName} (${approval.originRole ?: "subagent"})"
        !approval.originThreadId.isNullOrBlank() ->
            "Requested from thread ${approval.originThreadId}"
        else -> null
    }

    fun approvalTitle(approval: SettingsConnectorApproval): String = when (approval.kind) {
        SettingsConnectorApprovalKind.DRAFT_TO_SEND -> "Email Draft-to-Send approval"
        SettingsConnectorApprovalKind.INSTALL -> "Approve install: ${approval.name}"
        SettingsConnectorApprovalKind.EXTERNAL_ACTION -> "Approve action: ${approval.name}"
    }

    fun approvalBadge(approval: SettingsConnectorApproval): String = when (approval.kind) {
        SettingsConnectorApprovalKind.DRAFT_TO_SEND -> "Enforced even at Full Access"
        SettingsConnectorApprovalKind.INSTALL -> "Human approval required"
        SettingsConnectorApprovalKind.EXTERNAL_ACTION -> approval.actionClass?.label ?: "Human approval required"
    }

    fun approveButtonLabel(approval: SettingsConnectorApproval): String = when (approval.kind) {
        SettingsConnectorApprovalKind.DRAFT_TO_SEND -> "Approve & send"
        SettingsConnectorApprovalKind.INSTALL -> "Approve & install"
        SettingsConnectorApprovalKind.EXTERNAL_ACTION -> "Allow once"
    }

    /** The "always" choices the computer accepts for this request. A standing grant needs an exact target. */
    fun standingChoices(approval: SettingsConnectorApproval): List<Pair<SettingsApprovalScope, String>> = buildList {
        if (SettingsApprovalScope.ALWAYS_FOR_TARGET in approval.allowedScopes && !approval.target.isNullOrBlank()) {
            add(SettingsApprovalScope.ALWAYS_FOR_TARGET to "Always allow for ${approval.target}")
        }
        if (SettingsApprovalScope.ALWAYS_FOR_BOT in approval.allowedScopes) {
            add(SettingsApprovalScope.ALWAYS_FOR_BOT to "Always allow for this bot")
        }
    }

    /** Web ConnectorApprovalCard.tsx externalActionReason. */
    fun heldReasonText(reason: String): String = when (reason) {
        "needs_approval" -> "This tool is set to ask for your approval every time."
        "auto_review_escalated" -> "Automatic review needs you to approve this action."
        "external_send" -> "This action sends something outside GOAT."
        "high_risk_one_shot" -> "This high-risk action can run only once with your approval."
        "protected_action" ->
            "This tool can delete data, expose secrets, run commands, change access, or send or pay outside GOAT, so it always asks first."
        else -> "This action was held for approval ($reason)."
    }

    fun toolsSummary(approval: SettingsConnectorApproval): String =
        "Tools: ${approval.readToolCount} read, ${approval.writeToolCount} write, ${approval.externalSendToolCount} external send"

    fun approvalSubtitle(approval: SettingsConnectorApproval): String = when (approval.kind) {
        SettingsConnectorApprovalKind.DRAFT_TO_SEND -> buildList {
            if (approval.to.isNotEmpty()) add("To: ${approval.to.joinToString(", ")}")
            if (approval.subject.isNotBlank()) add(approval.subject)
        }.joinToString(" \u00b7 ").ifBlank { approval.name }
        SettingsConnectorApprovalKind.INSTALL -> buildList {
            if (approval.allowedDomains.isNotEmpty()) add("Domains: ${approval.allowedDomains.joinToString(", ")}")
            add(toolsSummary(approval))
        }.joinToString(" \u00b7 ")
        SettingsConnectorApprovalKind.EXTERNAL_ACTION ->
            listOfNotNull(approval.connectorId.ifBlank { null }, approval.target).joinToString(" \u00b7 ").ifBlank { approval.name }
    }
}

/**
 * Preview mutation handler for Automation and Project settings areas, registered via
 * [PREVIEW_AREA_MUTATIONS] in SettingsSuiteServices.kt.
 */
internal fun applyAutomationAndProjectPreviewMutation(
    snapshot: SettingsSuiteSnapshot,
    mutation: SettingsMutation,
): M4CResult<SettingsSuiteSnapshot>? = when (mutation) {
    is SettingsMutation.Toggle -> handleAutomationToggle(snapshot, mutation.id, mutation.value)
    is SettingsMutation.Choose -> handleAutomationChoose(snapshot, mutation.id, mutation.index)
    is SettingsMutation.Act -> handleAutomationAct(snapshot, mutation.id)
    is SettingsMutation.UpdateBotProfile -> M4CResult.Success(
        snapshot.copy(
            goatBot = snapshot.goatBot.copy(
                mainBotName = mutation.name.trim().ifEmpty { snapshot.goatBot.mainBotName },
                mainBotPurpose = mutation.purpose.trim(),
                mainBotInstructions = mutation.instructions?.trim() ?: snapshot.goatBot.mainBotInstructions,
            ),
        ),
    )
    is SettingsMutation.SelectBotModel -> M4CResult.Success(
        snapshot.copy(
            goatBot = snapshot.goatBot.copy(
                model = mutation.model,
                modelProvider = mutation.provider,
            ),
        ),
    )
    is SettingsMutation.AddBackupModel -> addBackupModel(snapshot, mutation.id, mutation.model, mutation.provider)
    is SettingsMutation.RemoveBackupModel -> M4CResult.Success(
        snapshot.copy(
            goatBot = snapshot.goatBot.copy(
                backupModels = snapshot.goatBot.backupModels.filter { it.id != mutation.id && it.model != mutation.id },
            ),
        ),
    )
    is SettingsMutation.SetConnectorAccess -> updateConnectorAccess(snapshot, mutation.connectorId, mutation.access)
    is SettingsMutation.CompleteConnectorOAuth -> M4CResult.Success(snapshot)
    is SettingsMutation.SaveConnectorSecret -> M4CResult.Success(snapshot)
    is SettingsMutation.RunConfirmed -> handleAutomationConfirmed(snapshot, mutation.confirmation)
    else -> null
}

private fun handleAutomationToggle(
    snapshot: SettingsSuiteSnapshot,
    id: String,
    value: Boolean,
): M4CResult<SettingsSuiteSnapshot>? {
    if (id == SettingsControlIds.GOAT_BOT_FAST_REPLIES) {
        return M4CResult.Success(snapshot.copy(goatBot = snapshot.goatBot.copy(fastReplies = value)))
    }
    if (id.startsWith(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX)) {
        val botId = id.removePrefix(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX)
        if (botId == snapshot.goatBot.mainBotId) {
            return M4CResult.Success(snapshot.copy(goatBot = snapshot.goatBot.copy(keepMemorySeparate = value)))
        }
        if (snapshot.goatBot.members.none { it.id == botId }) {
            return M4CResult.Failure(M4CServiceError.NotFound("Bot"))
        }
        val members = snapshot.goatBot.members.map {
            if (it.id == botId) it.copy(excludeSharedMemory = value) else it
        }
        return M4CResult.Success(snapshot.copy(goatBot = snapshot.goatBot.copy(members = members)))
    }
    return null
}

private fun handleAutomationChoose(
    snapshot: SettingsSuiteSnapshot,
    id: String,
    index: Int,
): M4CResult<SettingsSuiteSnapshot>? {
    if (id == SettingsControlIds.GOAT_BOT_ALERTS) {
        val alerts = SettingsBotAlerts.entries.getOrNull(index)
            ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Unknown alert choice."))
        return M4CResult.Success(snapshot.copy(goatBot = snapshot.goatBot.copy(alerts = alerts)))
    }
    if (id == SettingsControlIds.GOAT_BOT_MODEL_PICKER) {
        val choice = snapshot.goatBot.modelChoices.getOrNull(index)
            ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Unknown model choice."))
        return M4CResult.Success(
            snapshot.copy(goatBot = snapshot.goatBot.copy(model = choice.canonicalModelId, modelProvider = choice.provider)),
        )
    }
    if (id.startsWith(SettingsControlIds.CONNECTOR_ACCESS_PREFIX)) {
        val connectorId = id.removePrefix(SettingsControlIds.CONNECTOR_ACCESS_PREFIX)
        val access = SettingsConnectorAccess.entries.getOrNull(index)
            ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Unknown connector access level."))
        return updateConnectorAccess(snapshot, connectorId, access)
    }
    return null
}

private fun handleAutomationAct(snapshot: SettingsSuiteSnapshot, id: String): M4CResult<SettingsSuiteSnapshot>? = when {
    id.startsWith(SettingsControlIds.GOAT_BOT_HOME_PREFIX) -> {
        val envId = id.removePrefix(SettingsControlIds.GOAT_BOT_HOME_PREFIX)
        val env = snapshot.environments.firstOrNull { it.id == envId }
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Computer"))
        if (!env.connected) {
            M4CResult.Failure(M4CServiceError.Offline("${env.label} is offline."))
        } else if (!SettingsGoatBotLogic.isWritable(snapshot, env.id)) {
            M4CResult.Failure(M4CServiceError.ValidationFailed("Permission required on ${env.label}."))
        } else {
            M4CResult.Success(
                snapshot.copy(goatBot = snapshot.goatBot.copy(homeComputer = env.label, homeEnvironmentId = env.id)),
            )
        }
    }
    id.startsWith(SettingsControlIds.GOAT_BOT_BACKUP_ADD_PREFIX) -> {
        val modelId = id.removePrefix(SettingsControlIds.GOAT_BOT_BACKUP_ADD_PREFIX)
        val existing = snapshot.goatBot.backupModels.firstOrNull { it.id == modelId }
        val choice = snapshot.goatBot.modelChoices.firstOrNull { it.id == modelId }
        when {
            existing != null -> addBackupModel(snapshot, existing.id, existing.model, existing.provider)
            choice != null -> addBackupModel(snapshot, choice.id, choice.canonicalModelId, choice.provider)
            else -> M4CResult.Failure(M4CServiceError.NotFound("Backup model"))
        }
    }
    id.startsWith(SettingsControlIds.GOAT_BOT_BACKUP_REMOVE_PREFIX) -> {
        val modelId = id.removePrefix(SettingsControlIds.GOAT_BOT_BACKUP_REMOVE_PREFIX)
        M4CResult.Success(
            snapshot.copy(
                goatBot = snapshot.goatBot.copy(
                    backupModels = snapshot.goatBot.backupModels.filter { it.id != modelId && it.model != modelId },
                ),
            ),
        )
    }
    id.startsWith(SettingsControlIds.GOAT_BOT_RESET_SESSION_PREFIX) -> M4CResult.Success(snapshot)
    id.startsWith(SettingsControlIds.GOAT_BOT_RESTORE_BOT_PREFIX) -> {
        val botId = id.removePrefix(SettingsControlIds.GOAT_BOT_RESTORE_BOT_PREFIX)
        if (snapshot.goatBot.members.none { it.id == botId }) {
            M4CResult.Failure(M4CServiceError.NotFound("Bot"))
        } else {
            val members = snapshot.goatBot.members.map { if (it.id == botId) it.copy(archived = false) else it }
            M4CResult.Success(snapshot.copy(goatBot = snapshot.goatBot.copy(members = members)))
        }
    }
    id == SettingsControlIds.CHANNEL_REFRESH || id == SettingsControlIds.CONNECTOR_REFRESH ->
        M4CResult.Success(snapshot)
    id.startsWith(SettingsControlIds.CHANNEL_CONNECT_PREFIX) -> {
        val name = id.removePrefix(SettingsControlIds.CHANNEL_CONNECT_PREFIX)
        val platform = SettingsChannelPlatform.entries.firstOrNull { it.name.equals(name, ignoreCase = true) }
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Channel platform"))
        connectChannel(snapshot, platform)
    }
    id.startsWith(SettingsControlIds.CHANNEL_DISCONNECT_PREFIX) -> {
        val key = id.removePrefix(SettingsControlIds.CHANNEL_DISCONNECT_PREFIX)
        disconnectChannel(snapshot, key)
    }
    id.startsWith(SettingsControlIds.CONNECTOR_TOGGLE_PREFIX) -> {
        val connectorId = id.removePrefix(SettingsControlIds.CONNECTOR_TOGGLE_PREFIX)
        toggleConnector(snapshot, connectorId)
    }
    id.startsWith(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX) -> {
        val connectorId = id.removePrefix(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX)
        reconsentConnector(snapshot, connectorId)
    }
    id.startsWith(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX) -> {
        val connectorId = id.removePrefix(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX)
        reconsentConnector(snapshot, connectorId)
    }
    id.startsWith(SettingsControlIds.CONNECTOR_BOT_SELECT_PREFIX) ->
        M4CResult.Success(snapshot.copy(connectorBotId = id.removePrefix(SettingsControlIds.CONNECTOR_BOT_SELECT_PREFIX)))
    id.startsWith(SettingsControlIds.CONNECTOR_ALWAYS_TARGET_PREFIX) ->
        dropApproval(snapshot, id.removePrefix(SettingsControlIds.CONNECTOR_ALWAYS_TARGET_PREFIX))
    id.startsWith(SettingsControlIds.CONNECTOR_ALWAYS_BOT_PREFIX) ->
        dropApproval(snapshot, id.removePrefix(SettingsControlIds.CONNECTOR_ALWAYS_BOT_PREFIX))
    id.startsWith(SettingsControlIds.CONNECTOR_SIGN_OUT_PREFIX) -> {
        val connectorId = id.removePrefix(SettingsControlIds.CONNECTOR_SIGN_OUT_PREFIX)
        M4CResult.Success(
            snapshot.copy(
                connectors = snapshot.connectors.map {
                    if (it.id == connectorId) it.copy(status = SettingsConnectorStatus.NEEDS_SIGN_IN, signedIn = false) else it
                },
            ),
        )
    }
    id.startsWith(SettingsControlIds.CONNECTOR_GRANT_REVOKE_PREFIX) -> {
        val key = id.removePrefix(SettingsControlIds.CONNECTOR_GRANT_REVOKE_PREFIX)
        M4CResult.Success(snapshot.copy(connectorGrants = snapshot.connectorGrants.filterNot { it.key == key }))
    }
    else -> null
}

private fun dropApproval(snapshot: SettingsSuiteSnapshot, approvalId: String): M4CResult<SettingsSuiteSnapshot> =
    M4CResult.Success(snapshot.copy(connectorApprovals = snapshot.connectorApprovals.filterNot { it.id == approvalId }))

private fun handleAutomationConfirmed(
    snapshot: SettingsSuiteSnapshot,
    confirmation: SettingsConfirmation,
): M4CResult<SettingsSuiteSnapshot>? = when (confirmation) {
    is SettingsConfirmation.AllowBackupModel -> {
        val existing = snapshot.goatBot.backupModels.firstOrNull {
            it.id == confirmation.model || it.model == confirmation.model
        }
        if (existing != null) {
            val updated = snapshot.goatBot.backupModels.map {
                if (it.id == existing.id) it.copy(allowed = true) else it
            }
            M4CResult.Success(snapshot.copy(goatBot = snapshot.goatBot.copy(backupModels = updated)))
        } else {
            val choice = snapshot.goatBot.modelChoices.firstOrNull {
                it.canonicalModelId == confirmation.model || it.label == confirmation.model || it.id == confirmation.model
            }
            if (choice != null) {
                addBackupModel(snapshot, choice.id, choice.canonicalModelId, confirmation.provider)
            } else {
                M4CResult.Failure(M4CServiceError.NotFound("Backup model"))
            }
        }
    }
    is SettingsConfirmation.ResetBotMemory -> M4CResult.Success(snapshot)
    else -> null
}

private fun addBackupModel(
    snapshot: SettingsSuiteSnapshot,
    id: String,
    model: String,
    provider: String,
): M4CResult<SettingsSuiteSnapshot> {
    val allowedCount = snapshot.goatBot.backupModels.count { it.allowed }
    val exists = snapshot.goatBot.backupModels.any { it.id == id || it.model == model }
    if (!exists && allowedCount >= snapshot.goatBot.backupLimit) {
        return M4CResult.Failure(
            M4CServiceError.ValidationFailed("Up to ${snapshot.goatBot.backupLimit} backup models."),
        )
    }
    val next = if (exists) {
        snapshot.goatBot.backupModels.map { if (it.id == id || it.model == model) it.copy(allowed = true) else it }
    } else {
        snapshot.goatBot.backupModels + SettingsBackupModel(id = id, model = model, provider = provider, allowed = true)
    }
    return M4CResult.Success(snapshot.copy(goatBot = snapshot.goatBot.copy(backupModels = next)))
}

private fun connectChannel(
    snapshot: SettingsSuiteSnapshot,
    platform: SettingsChannelPlatform,
): M4CResult<SettingsSuiteSnapshot> {
    val existing = snapshot.channels.firstOrNull { it.platform == platform && !it.connected }
    val label = SettingsChannelsLogic.platformLabel(platform)
    val next = if (existing != null) {
        snapshot.channels.map {
            if (it === existing) {
                it.copy(
                    connected = true,
                    status = SettingsChannelStatus.CONNECTED,
                    workspaceLabel = it.workspaceLabel.ifBlank { "$label workspace" },
                )
            } else {
                it
            }
        }
    } else {
        val count = snapshot.channels.count { it.platform == platform } + 1
        snapshot.channels + SettingsChannel(
            platform = platform,
            connected = true,
            workspaceLabel = if (count == 1) "$label workspace" else "$label workspace $count",
            connectionId = "${platform.name.lowercase()}-$count",
            status = SettingsChannelStatus.CONNECTED,
        )
    }
    return M4CResult.Success(snapshot.copy(channels = next))
}

private fun disconnectChannel(
    snapshot: SettingsSuiteSnapshot,
    key: String,
): M4CResult<SettingsSuiteSnapshot> {
    val matches = snapshot.channels.any {
        it.connectionId == key || it.platform.name.equals(key, ignoreCase = true)
    }
    if (!matches) return M4CResult.Failure(M4CServiceError.NotFound("Channel"))
    val next = snapshot.channels.map { channel ->
        if (channel.connectionId == key || channel.platform.name.equals(key, ignoreCase = true)) {
            channel.copy(connected = false, status = SettingsChannelStatus.DISABLED)
        } else {
            channel
        }
    }
    return M4CResult.Success(snapshot.copy(channels = next))
}

private fun updateConnectorAccess(
    snapshot: SettingsSuiteSnapshot,
    connectorId: String,
    access: SettingsConnectorAccess,
): M4CResult<SettingsSuiteSnapshot> {
    if (snapshot.connectors.none { it.id == connectorId }) {
        return M4CResult.Failure(M4CServiceError.NotFound("Connector"))
    }
    val next = snapshot.connectors.map { if (it.id == connectorId) it.copy(access = access) else it }
    return M4CResult.Success(snapshot.copy(connectors = next))
}

private fun toggleConnector(snapshot: SettingsSuiteSnapshot, connectorId: String): M4CResult<SettingsSuiteSnapshot> {
    if (snapshot.connectors.none { it.id == connectorId }) {
        return M4CResult.Failure(M4CServiceError.NotFound("Connector"))
    }
    val next = snapshot.connectors.map { connector ->
        if (connector.id == connectorId) {
            val nowEnabled = !connector.enabled
            connector.copy(
                enabled = nowEnabled,
                status = if (nowEnabled) SettingsConnectorStatus.ACTIVE else SettingsConnectorStatus.DISABLED,
            )
        } else {
            connector
        }
    }
    return M4CResult.Success(snapshot.copy(connectors = next))
}

private fun reconsentConnector(snapshot: SettingsSuiteSnapshot, connectorId: String): M4CResult<SettingsSuiteSnapshot> {
    if (snapshot.connectors.none { it.id == connectorId }) {
        return M4CResult.Failure(M4CServiceError.NotFound("Connector"))
    }
    val next = snapshot.connectors.map { connector ->
        if (connector.id == connectorId) {
            connector.copy(status = SettingsConnectorStatus.CONNECTED, enabled = true)
        } else {
            connector
        }
    }
    return M4CResult.Success(snapshot.copy(connectors = next))
}
