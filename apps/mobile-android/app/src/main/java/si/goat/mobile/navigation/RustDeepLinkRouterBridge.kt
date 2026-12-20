package si.goat.mobile.navigation

import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport as Ffi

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

    // BETA7_DIRECT_UNIFFI_BIND: call `expo.modules.goatpenrs.core.DeepLinkRouterHandle.withCapacity(maxEntries.toUInt())` directly
    fun createRouter(maxEntries: Int = 16): RustDeepLinkRouter {
        val cap = maxEntries.coerceIn(1, 256)
        if (UniFFINativeClientBridge.isAvailable()) {
            runCatching {
                val cls = Ffi.loadClassOrNull("$PKG.DeepLinkRouterHandle") ?: return@runCatching null
                val raw = if (Ffi.findMethod(cls, "withCapacity", 1) != null) Ffi.invokeStatic(cls, "withCapacity", cap)
                else Ffi.constructRecord(cls)
                raw?.let(::UniFfiDeepLinkRouter)
            }.getOrNull()?.let { return it }
        }
        return InProcessDeepLinkRouter(cap)
    }

    fun isBlockedPath(rawPath: String): Boolean {
        val lower = rawPath.trim('/').lowercase()
        if (lower.isEmpty() || lower.any { it.isISOControl() || it == '\\' }) return true
        val segments = lower.split('/')
        return segments.any { it == ".." || it.contains("%2e%2e") } || segments.first() in BLOCKED_PREFIXES || lower in BLOCKED_EXACT
    }

    // BETA7_DIRECT_UNIFFI_BIND: call `expo.modules.goatpenrs.core.parseDeepLinkUrl(rawUrl)` directly
    fun validateUrlSecurity(rawUrl: String): Boolean {
        val t = rawUrl.trim()
        val colon = t.indexOf(':')
        if (colon <= 0 || t.any { it.isISOControl() }) return false
        if (t.substring(0, colon).lowercase() in DANGEROUS_SCHEMES) return false
        if (UniFFINativeClientBridge.isAvailable()) {
            val top = Ffi.loadClassOrNull("$PKG.Goat_client_coreKt")
            if (top != null && Ffi.findMethod(top, "parseDeepLinkUrl", 1) != null) {
                if (runCatching { Ffi.invokeStatic(top, "parseDeepLinkUrl", t) }.isSuccess) return true
            }
        }
        return !isBlockedPath(t.substring(colon + 1).substringBefore('#').substringBefore('?'))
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
        (Ffi.invokeInstance(raw, "markReady") as? List<*>).orEmpty().mapNotNull { it?.let { x -> RustPendingDeepLink(x.toString(), Ffi.readLong(x, "receivedAtMs")) } }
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
        val scheme = rawUrl.substringBefore(':', "").lowercase()
        if (scheme !in GoatDeepLink.schemes && scheme != "https") throw IllegalArgumentException("Unsupported scheme: $scheme")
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
