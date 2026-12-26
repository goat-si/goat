package si.goat.mobile.features.bots

import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotRouting.withRoute
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotUserAttachment
import si.goat.mobile.features.bots.pool.BotPoolMachine
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.SettingsFollowUpBehavior
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ComposerDispatchMode
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderDetector

/** Snapshot and transcript helpers of [LiveGoatBotFullService], kept out of it so that file stays under its line limit. */
internal object LiveGoatBotParityCalls {

    /** Adds how to reach the bot's host, its Pool computers and the member settings to a built snapshot. */
    fun withHostLink(
        snapshot: GoatBotFullSnapshot,
        route: BotTargetRoute,
        profile: LiveBotProfile?,
        runtime: LiveGoatCoreClientRuntime,
    ): GoatBotFullSnapshot {
        val transport = route.transportEnvId?.takeIf(runtime::isDirectlyConnected) ?: return snapshot
        val relay = if (route.isRemoteHub) JSONObject().withRoute(route, runtime, includeExpectedPoolOwner = true).toString() else null
        return snapshot.copy(
            // A relayed profile is trimmed and the Hub takes only a model change through the relay (phone_roster.rs).
            canEditBot = snapshot.isMember && profile != null && !route.isRemoteHub && mayOperate(route, transport, runtime),
            hostLink = GoatBotHostLink(
                transportEnvironmentId = transport,
                relayRouteJson = relay,
                machines = machines(transport, runtime),
                settings = BotProfileSettings(
                    instructions = profile?.instructions.orEmpty(),
                    runtimeMode = profile?.runtimeMode,
                    finalConfirm = profile?.finalConfirm == true,
                    defaultWorkMachineId = profile?.defaultWorkMachineId,
                    toolsJson = profile?.tools?.toJson()?.toString(),
                ),
                unreadyProviderIds = if (route.isRemoteHub) emptySet() else unreadyProviders(transport, runtime),
                proactiveStatus = runtime.frames.proactiveStatusByEnv.value[transport]?.toString(),
            ),
        )
    }

    /** Settings, Follow-up behavior: what a message does while a turn runs, unless the person picks otherwise in the chat. */
    fun followUpDefault(settings: LiveSettingsSuiteService): ComposerDispatchMode {
        val (_, choices, _) = settings.snapshotLocalPrefs()
        val chosen = choices[SettingsControlIds.FOLLOW_UP_BEHAVIOR]?.let(SettingsFollowUpBehavior.entries::getOrNull)
        return if (chosen == SettingsFollowUpBehavior.QUEUE) ComposerDispatchMode.QUEUE else ComposerDispatchMode.STEER
    }

    /** The phone keeps this only for the computers it is paired with. */
    private fun unreadyProviders(transport: String, runtime: LiveGoatCoreClientRuntime): Set<String> =
        runtime.frames.usageAndCatalog.providerAccountsStore.entries(transport).orEmpty()
            .filter { it.status != "ready" }.mapTo(HashSet()) { it.instanceId }

    private fun mayOperate(route: BotTargetRoute, transport: String, runtime: LiveGoatCoreClientRuntime): Boolean {
        val machines = runtime.frames.botRoster.machines.value
        return machines[if (route.isRemoteHub) transport else route.effectiveEnvId]?.operate == true
    }

    /** The fleet the paired computer reports. Its own row can be missing, so the workspace names it. */
    fun machines(transport: String, runtime: LiveGoatCoreClientRuntime): List<BotPoolMachine> {
        val hosts = runtime.workspaceFlow.value.hosts
        val fleet = runtime.frames.fleetState.allMachines().filter { it.hubEnvironmentId == transport }
            .map { BotPoolMachine(it.nodeId, it.name, it.isOnline) }
        if (fleet.any { it.nodeId == transport }) return fleet
        val own = hosts.firstOrNull { it.id == transport }?.name?.takeIf { it.isNotBlank() } ?: return fleet
        return listOf(BotPoolMachine(transport, own, online = true)) + fleet
    }

    /** Keeps the messages waiting in the bot thread's queue from its newest page. Older pages say nothing about them. */
    fun keepQueue(scopedThreadKey: String, newestPage: String) {
        ServerQueueAndHoldStore.recordPage(scopedThreadKey, newestPage)
    }

    fun userAttachment(attachment: ComposerAttachment): GoatBotUserAttachment = GoatBotUserAttachment(
        id = attachment.id,
        name = attachment.name,
        mimeType = attachment.mimeType ?: if (attachment.kind == AttachmentKind.IMAGE) "image/png" else "application/octet-stream",
        sizeLabel = attachment.sizeLabel,
        isImage = attachment.kind == AttachmentKind.IMAGE || attachment.mimeType?.startsWith("image/", ignoreCase = true) == true,
        sizeBytes = attachment.sizeBytes ?: 0L,
        localUri = attachment.uriString?.takeIf(String::isNotBlank),
    )

    /** A page the bot made with html.render, found with the thread view's own rule (GoatBotHtmlRender.tsx). */
    fun htmlRenderEntry(item: ThreadFeedItem, createdAtMillis: Long): GoatBotEntry.HtmlRender? {
        val tool = item.toolCall ?: return null
        val named = listOf(tool.toolName, tool.commandOrPath).firstOrNull {
            ThreadHtmlRenderDetector.isDirectHtmlRenderToolName(it) || ThreadHtmlRenderDetector.isWrapperToolName(it)
        }
        val candidate = ThreadHtmlRenderDetector.detect(
            ThreadFeedActivity(
                id = item.id,
                createdAt = createdAtMillis,
                runId = item.runId,
                kind = ThreadFeedItemKind.DYNAMIC_TOOL,
                lifecycle = when (tool.status) {
                    ToolCallStatus.RUNNING -> ThreadFeedLifecycle.IN_PROGRESS
                    ToolCallStatus.FAILED -> ThreadFeedLifecycle.FAILED
                    else -> ThreadFeedLifecycle.COMPLETED
                },
                label = tool.summary.ifBlank { tool.toolName },
                callText = named ?: tool.toolName,
                detail = tool.outputPreview.takeIf { it.isNotBlank() },
                indicatesFailure = tool.status == ToolCallStatus.FAILED,
            ),
        ) ?: return null
        return GoatBotEntry.HtmlRender(
            id = "html-${item.id}",
            createdAtMillis = createdAtMillis,
            itemId = candidate.itemId,
            runId = candidate.runId,
            reference = candidate.reference,
            fallbackTitle = candidate.fallbackTitle,
            allowProbedNoRender = candidate.allowProbedNoRender,
        )
    }
}
