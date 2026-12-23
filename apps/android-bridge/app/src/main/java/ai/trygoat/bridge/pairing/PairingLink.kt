package ai.trygoat.bridge.pairing

import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import java.net.URI
import java.net.URLDecoder

/** What a pairing code holds. [toString] never shows the token. */
class PairingLink(val endpoint: String, val token: String) {
    val isLoopback: Boolean get() = endpoint.startsWith("ws://")

    /** The host name and port a person checks before they connect. */
    val displayAddress: String get() = URI(endpoint).let { if (it.port > 0) it.host + ":" + it.port else it.host }

    override fun toString(): String = "PairingLink($displayAddress)"

    companion object {
        private val TOKEN = Regex("[A-Za-z0-9_-]{32,512}")
        private const val PREFIX = "goat2-bridge://pair?"
        private const val MAX_LENGTH = 4096

        /** Null for anything that is not exactly a version 1 code with a safe address. */
        fun parse(text: String, allowLoopback: Boolean): PairingLink? {
            val trimmed = text.trim()
            if (trimmed.length > MAX_LENGTH || !trimmed.startsWith(PREFIX)) return null
            val fields = HashMap<String, String>()
            for (part in trimmed.removePrefix(PREFIX).split('&')) {
                val name = part.substringBefore('=', "")
                val value = runCatching { URLDecoder.decode(part.substringAfter('=', ""), "UTF-8") }.getOrNull() ?: return null
                if (name.isEmpty() || fields.put(name, value) != null) return null
            }
            if (fields["v"] != "1") return null
            val token = fields["token"]?.takeIf(TOKEN::matches) ?: return null
            val endpoint = fields["endpoint"]?.takeIf { isSafeEndpoint(it, allowLoopback) } ?: return null
            return PairingLink(endpoint, token)
        }

        fun isSafeEndpoint(endpoint: String, allowLoopback: Boolean): Boolean {
            val uri = runCatching { URI(endpoint) }.getOrNull() ?: return false
            if (uri.host.isNullOrEmpty() || uri.rawUserInfo != null || uri.rawFragment != null) return false
            // The library that dials is stricter than URI, for example about ports.
            if (endpoint.replaceFirst("ws", "http").toHttpUrlOrNull() == null) return false
            return when (uri.scheme) {
                "wss" -> true
                "ws" -> allowLoopback && uri.host == "127.0.0.1"
                else -> false
            }
        }
    }
}

