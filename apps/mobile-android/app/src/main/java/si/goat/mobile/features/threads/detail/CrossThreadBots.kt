package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.unit.Dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.bots.BotCreationAvailability
import si.goat.mobile.features.bots.BotCreationResult
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.tab.BotRosterAvatar
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import si.goat.mobile.navigation.botWithChat

/** The bot whose own chat a thread is. A thread a bot only started is not one. */
@Immutable
data class CrossThreadBot(
    val botId: String,
    val name: String,
    /** What the avatar is drawn from. */
    val entry: BotRosterEntry,
    val environmentId: String? = null,
    /** The thread this bot was found by. */
    val chatThreadId: String? = null,
    /** False for a conversation of the bot that Bot Chat cannot show, such as a channel's. It opens as a thread. */
    val opensInBotChat: Boolean = true,
)

/** Which bot a thread belongs to, from the bots and cards this phone already holds. It never asks the computer. */
internal object CrossThreadBots {
    const val MAIN_BOT_ID = "main"

    fun of(bot: BotSummary): CrossThreadBot {
        val name = bot.name.trim().ifEmpty { bot.id }
        return CrossThreadBot(
            botId = bot.id,
            name = name,
            entry = BotRosterEntry(
                id = bot.id,
                name = name,
                isMain = bot.isMain,
                avatar = bot.avatar,
                avatarColor = bot.avatarColor,
                avatarImageUrl = bot.avatarImageUrl,
                avatarCrop = bot.avatarCrop,
            ),
            environmentId = bot.rosterEnvironmentId?.trim()?.takeIf { it.isNotEmpty() },
        )
    }

    /** A bot the computer named in a record, for a phone that does not hold its profile. */
    fun recorded(botId: String?, name: String?): CrossThreadBot? {
        val id = botId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val shown = name?.trim()?.takeIf { it.isNotEmpty() } ?: id
        return CrossThreadBot(id, shown, BotRosterEntry(id = id, name = shown, isMain = id == MAIN_BOT_ID))
    }

    /**
     * [machine] is the computer the thread is on, by name or id. One this phone does not know is never looked up among
     * the bots of another computer, because every computer has a bot called "main".
     */
    fun ofThread(
        threadId: String?,
        machine: String?,
        workspace: WorkspaceSnapshot?,
        metadata: Map<String, ThreadListItemMetadata>,
        currentEnvironmentId: String?,
    ): CrossThreadBot? {
        if (workspace == null || workspace.bots.isEmpty()) return null
        val place = placeOf(threadId, machine, workspace, currentEnvironmentId) ?: return null
        val (environmentId, rawId) = place
        val bots = workspace.bots.filter { livesOn(it, environmentId) }
        botWithChat(bots, rawId)?.let { return of(it).copy(chatThreadId = rawId) }
        bots.firstOrNull { rawId in it.closedChatThreadIds }?.let { return of(it).copy(chatThreadId = rawId, opensInBotChat = false) }
        // A channel's conversation or a new chat: only its card says that it is a bot's own.
        val key = HostScopedThreadId.format(environmentId, rawId)
        if (metadata[key]?.isBotSession != true) return null
        val card = workspace.threads.firstOrNull { it.id == key } ?: return null
        return bots.firstOrNull { it.id == card.botId }?.let(::of)?.copy(chatThreadId = rawId, opensInBotChat = card.parentThreadId == null)
    }

    private fun placeOf(
        threadId: String?,
        machine: String?,
        workspace: WorkspaceSnapshot,
        currentEnvironmentId: String?,
    ): Pair<String, String>? {
        val scoped = HostScopedThreadId.parse(threadId?.trim()?.takeIf { it.isNotEmpty() } ?: return null)
        val remote = decodeRemoteMachineThreadId(scoped.threadId)
        val rawId = (remote?.threadId ?: scoped.threadId).trim()
        val named = machine?.trim()?.takeIf { it.isNotEmpty() } ?: remote?.nodeId
        val environmentId = when {
            named != null -> (workspace.hosts.firstOrNull { it.isMachine(named) }
                ?: workspace.hosts.filter { it.name.equals(named, ignoreCase = true) }.singleOrNull())?.id
                ?: return null
            else -> scoped.environmentId.ifBlank { currentEnvironmentId.orEmpty() }
        }
        return environmentId to rawId
    }

    private fun livesOn(bot: BotSummary, environmentId: String): Boolean {
        val home = bot.rosterEnvironmentId?.trim().orEmpty()
        return home.isEmpty() || environmentId.isEmpty() || home == environmentId
    }
}

/** What the thread screen knows about bots, for the parts of it that are not in the feed. */
@Immutable
internal class CrossThreadBotSource(
    val workspaceFlow: StateFlow<WorkspaceSnapshot>?,
    val metadataFlow: StateFlow<Map<String, ThreadListItemMetadata>>?,
    val currentEnvironmentId: String?,
    /** The computer the shown thread runs on, when the paired one only relays it. */
    val currentMachine: String? = null,
)

internal val LocalCrossThreadBotSource = staticCompositionLocalOf<CrossThreadBotSource?> { null }

private val NoWorkspace: StateFlow<WorkspaceSnapshot?> = MutableStateFlow(null)
private val NoMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = MutableStateFlow(emptyMap())

/** The bot of a thread, updated only when that bot's name or face changes. */
@Composable
internal fun rememberCrossThreadBot(
    threadId: String?,
    machine: String?,
    source: CrossThreadBotSource?,
): CrossThreadBot? {
    val workspaceFlow: StateFlow<WorkspaceSnapshot?> = source?.workspaceFlow ?: NoWorkspace
    val metadataFlow = source?.metadataFlow ?: NoMetadata
    val environmentId = source?.currentEnvironmentId
    val place = machine ?: source?.currentMachine
    val initial = remember(threadId, place, workspaceFlow, metadataFlow, environmentId) {
        CrossThreadBots.ofThread(threadId, place, workspaceFlow.value, metadataFlow.value, environmentId)
    }
    val flow = remember(threadId, place, workspaceFlow, metadataFlow, environmentId) {
        combine(workspaceFlow, metadataFlow) { workspace, metadata ->
            CrossThreadBots.ofThread(threadId, place, workspace, metadata, environmentId)
        }.distinctUntilChanged()
    }
    val bot by flow.collectAsStateWithLifecycle(initialValue = initial)
    return bot
}

/**
 * What the arrow of a bot's row does: its chat for a bot this phone holds, else the thread itself. A bot only the computer's
 * record names has no computer here, so its chat could be another bot's of the same id.
 */
internal fun crossThreadOpen(
    bot: CrossThreadBot,
    threadId: String?,
    onOpenBot: ((CrossThreadBot) -> Unit)?,
    onOpenThread: ((String) -> Unit)?,
): (() -> Unit)? = when {
    onOpenBot != null && bot.environmentId != null -> ({ onOpenBot(bot) })
    onOpenThread != null && threadId != null -> ({ onOpenThread(threadId) })
    else -> null
}

/** The bot's still face. A photo shows when this phone already keeps it, and is never loaded for a card. */
@Composable
internal fun CrossThreadBotFace(bot: CrossThreadBot, size: Dp) {
    BotRosterAvatar(
        bot = bot.entry,
        size = size,
        needsYou = false,
        working = false,
        client = KeptBotAvatars,
        environmentId = bot.environmentId,
        place = BotFacePlace.STILL,
    )
}

/** Lets [BotRosterAvatar] read the photos this phone keeps without asking a computer for one. */
private object KeptBotAvatars : GoatBotRosterClient {
    override val botRoster: StateFlow<BotRosterSnapshot> = MutableStateFlow(BotRosterSnapshot())
    override suspend fun botAvatarImage(environmentId: String, url: String): ByteArray =
        throw UnsupportedOperationException("Only kept avatar images are shown here.")

    override fun selectBotRosterMachine(id: String?): CoreActionResult = CoreActionResult.Unavailable("Not available here.")
    override fun botCreationAvailability(id: String): BotCreationAvailability = throw UnsupportedOperationException()
    override suspend fun retryBotRoster(): CoreActionResult = CoreActionResult.Unavailable("Not available here.")
    override suspend fun createBot(
        environmentId: String,
        name: String,
        purpose: String,
        avatar: String,
        requestId: String,
    ): CoreValueResult<BotCreationResult> = throw UnsupportedOperationException()
}
