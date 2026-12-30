package si.goat.mobile.preview

import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.features.bots.BotRosterSnapshot
import kotlin.io.encoding.Base64
import kotlin.io.encoding.ExperimentalEncodingApi
import java.util.UUID
import si.goat.mobile.features.bots.BotCreationCapabilities
import si.goat.mobile.features.bots.BotCreationModel
import si.goat.mobile.features.bots.BotCreationProfile

/** Deterministic demo-only responses for the RN New bot profile controls. */
internal class PreviewBotCreation {
    val capabilities = BotCreationCapabilities(models = true, accent = true, generateAvatar = true, uploadAvatar = true)
    val models = listOf(BotCreationModel("preview-sonnet", "Claude Sonnet 4"), BotCreationModel("preview-gpt", "GPT"))
    private val images = mutableMapOf<String, ByteArray>()
    private val profiles = mutableMapOf<String, BotCreationProfile>()
    fun profileFor(requestId: String): BotCreationProfile? = synchronized(profiles) { profiles[requestId] }
    fun rememberProfile(requestId: String, profile: BotCreationProfile) = synchronized(profiles) { profiles[requestId] = profile }
    @OptIn(ExperimentalEncodingApi::class)
    fun generate(prompt: String): String {
        require(prompt.isNotBlank()) { "Describe the bot face" }
        return upload(Base64.decode(PREVIEW_PNG), "image/png")
    }
    fun upload(bytes: ByteArray, mimeType: String): String {
        val valid = when (mimeType.lowercase()) {
            "image/png" -> bytes.size >= 8 && bytes.take(8) == listOf(-119, 80, 78, 71, 13, 10, 26, 10).map(Int::toByte)
            "image/jpeg", "image/jpg" -> bytes.size >= 3 && bytes[0] == 0xff.toByte() && bytes[1] == 0xd8.toByte() && bytes[2] == 0xff.toByte()
            "image/gif" -> bytes.size >= 6 && String(bytes, 0, 3, Charsets.US_ASCII) == "GIF"
            "image/webp" -> bytes.size >= 12 && String(bytes, 0, 4, Charsets.US_ASCII) == "RIFF" && String(bytes, 8, 4, Charsets.US_ASCII) == "WEBP"
            else -> false
        }
        require(valid) { "Could not read the selected photo." }
        val id = "preview-avatar:${UUID.randomUUID()}"
        synchronized(images) { images[id] = bytes.copyOf() }
        return id
    }
    fun hasImage(url: String): Boolean = synchronized(images) { url in images }
    fun image(url: String): ByteArray = synchronized(images) { requireNotNull(images[url]) { "Avatar image unavailable" }.copyOf() }

    private companion object {
        const val PREVIEW_PNG = "iVBORw0KGgoAAAANSUhEUgAAAGAAAABgCAYAAADimHc4AAABOklEQVR42u3csQ2DQBBE0SvPhbgll0psp5YcYpi93TcSMdJ/CUgca5mZmZmZ2fcez9f7X5eagegwCkWHUSz8aIhK4UdBVA7fGmKn8O0gdo6/PUKH+FsidAq/HUTn+OURJsQvizApfjmEifHLIEyOXwIBQBBA/CCC6EEEscMIQgcBRA4jCBwEEDeMIGwQQNQwgqBBADHDCEICmAsgYhhBwOYAx3H8XJ3udwogEf/KKHff7zRCKv4VUe6+HwAAAAAAAFAWwFNQkZewCe8BpQG8DQMAAAAAAAAAAAAAAAAAAAAAIPgqAgAAH2eJDwAAAAgOaACA4JAeAAgOagOA4GcdACD4aZP4EPy0DwCEGvEnI6xqEx/C7PgTENZOEx7C7PgdEFanCQ9idvjKEGvyhB+GoXIAQ00zMzOzSvsA0mFoTFMIUMIAAAAASUVORK5CYII="
    }
}

/** Preview-only roster fixtures for RN features/workspace/BotsTabScreen.tsx:700-760. */
internal fun previewBotRoster(): BotRosterSnapshot {
    val bots = listOf(
        BotRosterEntry("main", "GOAT", isMain = true, avatar = "goat", hasSession = true),
        BotRosterEntry("bot-android", "Android Release Bot", purpose = "Android releases", avatar = "bean", hasSession = true, waiting = true),
        BotRosterEntry("bot-docs", "Docs Bot", purpose = "Documentation", avatar = "hex", hasSession = true, working = true),
    ) + (1..8).map { BotRosterEntry("bot-$it", "Bot $it", purpose = "Member bot", avatar = "squircle", hasSession = true,
        working = it == 1, waiting = it == 2) }
    return BotRosterSnapshot(entries = bots, phase = BotRosterPhase.READY, environmentId = "host-mac-lan",
        computerLabel = "Mac Studio (Office)", connected = true, canCreate = true, supportsMembers = true)
}
