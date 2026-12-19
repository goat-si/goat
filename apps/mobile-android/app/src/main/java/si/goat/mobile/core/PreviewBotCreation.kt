package si.goat.mobile.core

import kotlin.io.encoding.Base64
import kotlin.io.encoding.ExperimentalEncodingApi
import java.util.UUID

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
        require(bytes.isNotEmpty() && mimeType.startsWith("image/")) { "Could not read the selected photo." }
        val id = "preview-avatar:${UUID.randomUUID()}"
        synchronized(images) { images[id] = bytes.copyOf() }
        return id
    }
    fun image(url: String): ByteArray = synchronized(images) { requireNotNull(images[url]) { "Avatar image unavailable" }.copyOf() }

    private companion object {
        const val PREVIEW_PNG = "iVBORw0KGgoAAAANSUhEUgAAAGAAAABgCAYAAADimHc4AAABOklEQVR42u3csQ2DQBBE0SvPhbgll0psp5YcYpi93TcSMdJ/CUgca5mZmZmZ2fcez9f7X5eagegwCkWHUSz8aIhK4UdBVA7fGmKn8O0gdo6/PUKH+FsidAq/HUTn+OURJsQvizApfjmEifHLIEyOXwIBQBBA/CCC6EEEscMIQgcBRA4jCBwEEDeMIGwQQNQwgqBBADHDCEICmAsgYhhBwOYAx3H8XJ3udwogEf/KKHff7zRCKv4VUe6+HwAAAAAAAFAWwFNQkZewCe8BpQG8DQMAAAAAAAAAAAAAAAAAAAAAIPgqAgAAH2eJDwAAAAgOaACA4JAeAAgOagOA4GcdACD4aZP4EPy0DwCEGvEnI6xqEx/C7PgTENZOEx7C7PgdEFanCQ9idvjKEGvyhB+GoXIAQ00zMzOzSvsA0mFoTFMIUMIAAAAASUVORK5CYII="
    }
}
