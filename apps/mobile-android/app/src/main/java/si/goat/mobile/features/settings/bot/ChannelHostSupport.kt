package si.goat.mobile.features.settings.bot

import android.content.Context
import java.util.concurrent.ConcurrentHashMap
import org.json.JSONObject
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.optNullableString
import si.goat.mobile.features.bots.LiveGoatBotRouting
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.SettingsChannelPlatform

/** The computer GOAT Bot works from. Channels run there, whichever computer this phone shows now. */
data class ChannelsHomeComputer(
    val environmentId: String,
    val label: String,
    /** This phone holds a session with it. A phone may not change channels through another computer (phone_policy.rs:216-221). */
    val direct: Boolean,
    val paired: Boolean,
)

internal fun LiveSettingsSuiteService.channelsHomeComputer(): ChannelsHomeComputer? {
    val route = LiveGoatBotRouting.resolveRoute(botId = null, rosterEnvironmentId = chosenHomeEnvId, runtime = runtime)
    val target = route.targetNodeId?.takeIf { it.isNotBlank() } ?: return null
    val environmentId = runtime.frames.localNodeIdToEnvironmentIdSnapshot()[target] ?: target
    val hosts = runtime.workspaceFlow.value.hosts
    val label = pairedHostLookup(environmentId)?.label?.takeIf { it.isNotBlank() }
        ?: hosts.firstOrNull { it.id == environmentId || it.id == target }?.name?.takeIf { it.isNotBlank() }
        ?: environmentId
    return ChannelsHomeComputer(
        environmentId = environmentId,
        label = label,
        direct = runtime.isDirectlyConnected(environmentId),
        paired = pairedHostLookup(environmentId) != null || runtime.isDirectlyConnected(environmentId),
    )
}

/** Which channel commands a computer serves (host_frame_status.rs `botChannels`, `slackChannel`). */
internal enum class ChannelSupport { UNIFIED, SLACK_ONLY, NONE }

/**
 * A computer omits a capability it does not have, so an older one shows no `botChannels`. It sends host_status when the
 * phone connects, long before the page opens, so the settings service attaches this store when the client is created.
 */
internal object ChannelSupportStore {
    private val latest = ConcurrentHashMap<String, ChannelSupport>()
    private val listener: (String, JSONObject) -> Unit = { environmentId, frame ->
        if (frame.optString("type") == "host_status" && frame.isNull("machine")) latest[environmentId] = parse(frame)
    }

    fun attach() {
        HostLiveFeatureFrameBus.register(listener)
    }

    /** Null while the computer has not said. */
    fun current(environmentId: String): ChannelSupport? = latest[environmentId]

    fun parse(status: JSONObject): ChannelSupport = when {
        status.optBoolean("botChannels", false) -> ChannelSupport.UNIFIED
        status.optBoolean("slackChannel", false) -> ChannelSupport.SLACK_ONLY
        else -> ChannelSupport.NONE
    }
}

/** Keeps a started browser sign-in, so its return still finishes after Android closed the app meanwhile. */
internal interface PendingChannelOAuthStore {
    fun load(): PendingChannelOAuth?
    fun save(pending: PendingChannelOAuth?)
}

/**
 * The state is a one-time value that only the computer which started the sign-in accepts, and it ends at [PendingChannelOAuth.expiresAtMs].
 * The file is private to the app and holds no token.
 */
internal class PreferencesPendingChannelOAuthStore(private val context: () -> Context?) : PendingChannelOAuthStore {
    private fun preferences() = context()?.applicationContext?.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    override fun load(): PendingChannelOAuth? {
        val raw = runCatching { preferences()?.getString(KEY, null) }.getOrNull() ?: return null
        val saved = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        return PendingChannelOAuth(
            environmentId = saved.optNullableString("environmentId") ?: return null,
            platform = SettingsChannelPlatform.entries.firstOrNull { it.wire == saved.optString("platform") } ?: return null,
            state = saved.optNullableString("state") ?: return null,
            expiresAtMs = saved.optLong("expiresAtMs", 0L),
        )
    }

    override fun save(pending: PendingChannelOAuth?) {
        val editor = preferences()?.edit() ?: return
        if (pending == null) {
            editor.remove(KEY)
        } else {
            editor.putString(
                KEY,
                JSONObject().put("environmentId", pending.environmentId).put("platform", pending.platform.wire)
                    .put("state", pending.state).put("expiresAtMs", pending.expiresAtMs).toString(),
            )
        }
        // Android finishes this write before it stops the screen for the browser, so nothing is lost if the process ends.
        editor.apply()
    }

    private companion object {
        const val FILE = "goat2_channel_sign_in"
        const val KEY = "pending"
    }
}
