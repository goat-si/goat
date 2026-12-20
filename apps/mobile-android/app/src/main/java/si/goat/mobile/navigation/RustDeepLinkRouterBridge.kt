package si.goat.mobile.navigation

import si.goat.mobile.core.ffi.Wave2DirectCorePlatformUniFfi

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
    private val DANGEROUS_SCHEMES = setOf("javascript", "data", "file", "vbscript", "blob", "intent")
    private val BLOCKED_PREFIXES = setOf("approve", "mesh-join", "web-login", "expo-development-client", "expo-sharing", "connect-onboarding")
    private val BLOCKED_EXACT = setOf("oauth/callback", "oauth/connector-callback", "settings/auth", "settings/waitlist")
    private val TRUSTED_HTTPS_HOSTS = setOf("goat.si", "app.goat.si")

    fun createRouter(maxEntries: Int = 16): RustDeepLinkRouter {
        val cap = maxEntries.coerceIn(1, 256)
        return Wave2DirectCorePlatformUniFfi.createDeepLinkRouter(cap)
            ?: InProcessDeepLinkRouter(cap)
    }

    fun isBlockedPath(rawPath: String): Boolean {
        val lower = rawPath.trim('/').lowercase()
        if (lower.isEmpty() || lower.any { it.isISOControl() || it == '\\' }) return true
        if (lower.contains("%0d") || lower.contains("%0a") || lower.contains("%5c") || lower.contains("%252e")) return true
        val segments = lower.split('/')
        return segments.any { it == ".." || it.contains("%2e%2e") } || segments.first() in BLOCKED_PREFIXES || lower in BLOCKED_EXACT
    }

    fun validateUrlSecurity(rawUrl: String): Boolean {
        val t = rawUrl.trim()
        val colon = t.indexOf(':')
        if (colon <= 0 || t.any { it.isISOControl() }) return false
        val scheme = t.substring(0, colon).lowercase()
        if (scheme in DANGEROUS_SCHEMES) return false
        Wave2DirectCorePlatformUniFfi.validateDeepLinkUrl(t)?.let { return it }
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
