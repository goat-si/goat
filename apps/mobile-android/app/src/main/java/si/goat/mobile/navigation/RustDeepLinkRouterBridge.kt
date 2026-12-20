package si.goat.mobile.navigation

import java.net.URLEncoder
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport as Ffi
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections

data class RustPendingDeepLink(val rawUrl: String, val receivedAtMs: Long)

sealed interface RustDeepLinkDispatchOutcome {
    data class Immediate(val navigation: RustPendingDeepLink) : RustDeepLinkDispatchOutcome
    data class Buffered(val pendingCount: Int) : RustDeepLinkDispatchOutcome
    data class Deduplicated(val pendingCount: Int) : RustDeepLinkDispatchOutcome
}

/** Domain interface mirroring `crates/goat2-client-ffi/src/core_platform_ffi/handles.rs` (`DeepLinkRouterHandle`). */
interface RustDeepLinkRouter : AutoCloseable {
    fun submitUrl(rawUrl: String, receivedAtMs: Long): RustDeepLinkDispatchOutcome
    fun markReady(): List<RustPendingDeepLink>
    fun markNotReady()
    fun isReady(): Boolean
    fun pendingCount(): Int
    fun clear()
    override fun close() = Unit
}

object RustDeepLinkRouterBridge {
    private const val PKG = UniFFINativeClientBridge.PKG
    private val DANGEROUS_SCHEMES = setOf("javascript", "data", "file", "vbscript", "blob", "intent")
    private val BLOCKED_PREFIXES = setOf("approve", "mesh-join", "web-login", "expo-development-client", "expo-sharing", "connect-onboarding")
    private val BLOCKED_EXACT = setOf("oauth/callback", "oauth/connector-callback", "settings/auth", "settings/waitlist")
    private val TRUSTED_HTTPS_HOSTS = setOf("goat.si", "app.goat.si")

    // BETA7_DIRECT_UNIFFI_BIND: call `expo.modules.goatpenrs.core.DeepLinkRouterHandle.withCapacity(maxEntries.toUInt())` directly
    fun createRouter(maxEntries: Int = 16): RustDeepLinkRouter {
        val cap = maxEntries.coerceIn(1, 256)
        if (UniFFINativeClientBridge.isAvailable()) {
            runCatching {
                val cls = Ffi.loadClassOrNull("$PKG.DeepLinkRouterHandle") ?: return@runCatching null
                val raw = runCatching { LiveGoatCoreClientProjections.invokeCompanionOrStatic(cls, "withCapacity", cap) }
                    .getOrNull() ?: Ffi.constructRecord(cls)
                UniFfiDeepLinkRouter(raw)
            }.getOrNull()?.let { return it }
        }
        return InProcessDeepLinkRouter(cap)
    }

    fun isBlockedPath(rawPath: String): Boolean {
        val lower = rawPath.trim('/').lowercase()
        if (lower.isEmpty() || lower.any { it.isISOControl() || it == '\\' }) return true
        if (lower.contains("%0d") || lower.contains("%0a") || lower.contains("%5c") || lower.contains("%252e")) return true
        val segments = lower.split('/')
        return segments.any { it == ".." || it.contains("%2e%2e") } || segments.first() in BLOCKED_PREFIXES || lower in BLOCKED_EXACT
    }

    // BETA7_DIRECT_UNIFFI_BIND: call `expo.modules.goatpenrs.core.parseDeepLinkUrl(rawUrl)` directly
    fun validateUrlSecurity(rawUrl: String): Boolean {
        val t = rawUrl.trim()
        val colon = t.indexOf(':')
        if (colon <= 0 || t.any { it.isISOControl() }) return false
        val scheme = t.substring(0, colon).lowercase()
        if (scheme in DANGEROUS_SCHEMES) return false
        if (UniFFINativeClientBridge.isAvailable()) {
            val top = Ffi.loadClassOrNull("$PKG.Goat_client_coreKt")
            if (top != null && Ffi.findMethod(top, "parseDeepLinkUrl", 1) != null) {
                return try {
                    Ffi.invokeStatic(top, "parseDeepLinkUrl", t)
                    true
                } catch (_: UnsatisfiedLinkError) {
                    validateFallback(scheme, t.substring(colon + 1))
                } catch (_: ClassNotFoundException) {
                    validateFallback(scheme, t.substring(colon + 1))
                } catch (_: NoSuchMethodException) {
                    validateFallback(scheme, t.substring(colon + 1))
                } catch (_: Throwable) {
                    // Authoritative Rust FfiCorePlatformError rejection: fail closed!
                    false
                }
            }
        }
        return validateFallback(scheme, t.substring(colon + 1))
    }

    private fun validateFallback(scheme: String, afterColon: String): Boolean {
        val body = afterColon.substringBefore('#').substringBefore('?')
        if (body.contains('@')) return false
        if (scheme == "https") {
            val withoutSlashes = body.removePrefix("//")
            val host = withoutSlashes.substringBefore('/').lowercase()
            if (host !in TRUSTED_HTTPS_HOSTS) return false
            return !isBlockedPath(withoutSlashes.substringAfter('/', ""))
        }
        if (scheme !in GoatDeepLink.schemes) return false
        return !isBlockedPath(body)
    }

    internal fun reconstructUrlFromFfiTarget(target: Any?): String? {
        target ?: return null
        val s = GoatDeepLink.appScheme
        fun enc(v: String) = URLEncoder.encode(v, Charsets.UTF_8.name())
        return when (target.javaClass.simpleName) {
            "Thread" -> "$s://threads/${enc(Ffi.readString(target, "environmentId"))}/${enc(Ffi.readString(target, "threadId"))}"
            "Bot" -> buildString {
                append("$s://bot")
                val q = listOfNotNull(
                    Ffi.readNullableString(target, "botId")?.let { "botId=${enc(it)}" },
                    Ffi.readNullableString(target, "environmentId")?.let { "rosterEnvironmentId=${enc(it)}" },
                )
                if (q.isNotEmpty()) append('?').append(q.joinToString("&"))
            }
            "Inbox" -> "$s://inbox"
            "Pairing" -> "$s://pair"
            "PullRequest" -> "$s://pull-request/${enc(Ffi.readString(target, "environmentId"))}/${enc(Ffi.readString(target, "repository"))}/${Ffi.readLong(target, "number")}"
            "Settings" -> Ffi.readNullableString(target, "section")?.takeIf { it.isNotBlank() }?.let { "$s://settings/${enc(it)}" } ?: "$s://settings"
            else -> null
        }
    }
}

private class UniFfiDeepLinkRouter(private val raw: Any) : RustDeepLinkRouter {
    override fun submitUrl(rawUrl: String, receivedAtMs: Long): RustDeepLinkDispatchOutcome {
        val o = Ffi.invokeInstance(raw, "submitUrl", rawUrl, receivedAtMs) ?: error("submitUrl returned null")
        return when (o.javaClass.simpleName) {
            "Immediate" -> RustDeepLinkDispatchOutcome.Immediate(RustPendingDeepLink(rawUrl, receivedAtMs))
            "Deduplicated" -> RustDeepLinkDispatchOutcome.Deduplicated(Ffi.readInt(o, "pendingCount", pendingCount()))
            else -> RustDeepLinkDispatchOutcome.Buffered(Ffi.readInt(o, "pendingCount", pendingCount()))
        }
    }
    override fun markReady(): List<RustPendingDeepLink> =
        (Ffi.invokeInstance(raw, "markReady") as? List<*>).orEmpty().mapNotNull { item ->
            item ?: return@mapNotNull null
            val url = RustDeepLinkRouterBridge.reconstructUrlFromFfiTarget(Ffi.readProperty(item, "target")) ?: return@mapNotNull null
            RustPendingDeepLink(url, Ffi.readLong(item, "receivedAtMs"))
        }
    override fun markNotReady() { Ffi.invokeInstance(raw, "markNotReady") }
    override fun isReady(): Boolean = Ffi.invokeInstance(raw, "isReady") as? Boolean ?: false
    override fun pendingCount(): Int = (Ffi.invokeInstance(raw, "pendingCount") as? Number)?.toInt() ?: 0
    override fun clear() { Ffi.invokeInstance(raw, "clear") }
    override fun close() { runCatching { (raw as? AutoCloseable)?.close() } }
}

private class InProcessDeepLinkRouter(private val maxEntries: Int) : RustDeepLinkRouter {
    private val lock = Any()
    private val buffer = ArrayDeque<RustPendingDeepLink>()
    private var ready = false

    override fun submitUrl(rawUrl: String, receivedAtMs: Long): RustDeepLinkDispatchOutcome = synchronized(lock) {
        if (!RustDeepLinkRouterBridge.validateUrlSecurity(rawUrl)) throw IllegalArgumentException("Deep link blocked: $rawUrl")
        val item = RustPendingDeepLink(rawUrl, receivedAtMs)
        if (ready) return@synchronized RustDeepLinkDispatchOutcome.Immediate(item)
        if (buffer.any { it.rawUrl == rawUrl }) return@synchronized RustDeepLinkDispatchOutcome.Deduplicated(buffer.size)
        while (buffer.size >= maxEntries) buffer.removeFirst()
        buffer.addLast(item)
        RustDeepLinkDispatchOutcome.Buffered(buffer.size)
    }
    override fun markReady(): List<RustPendingDeepLink> = synchronized(lock) { ready = true; buffer.toList().also { buffer.clear() } }
    override fun markNotReady() = synchronized(lock) { ready = false }
    override fun isReady(): Boolean = synchronized(lock) { ready }
    override fun pendingCount(): Int = synchronized(lock) { buffer.size }
    override fun clear() = synchronized(lock) { buffer.clear() }
}
