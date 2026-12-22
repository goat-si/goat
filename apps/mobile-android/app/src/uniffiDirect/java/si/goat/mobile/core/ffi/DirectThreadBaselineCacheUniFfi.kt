package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.CacheReadClass
import expo.modules.goatpenrs.core.CacheWriteClass
import expo.modules.goatpenrs.core.CacheWriteOp
import expo.modules.goatpenrs.core.ConversationCache
import expo.modules.goatpenrs.core.NativeClientHandle
import si.goat.mobile.features.settings.ThreadBaselineCache

/**
 * Measures and removes saved threads through the Rust cache that has conversations.sqlite open. Android's own SQLite
 * must never open that file in this process: closing it would drop the locks Rust holds.
 */
internal object DirectThreadBaselineCacheUniFfi {
    fun open(bridge: NativeClientBridge): ThreadBaselineCache? {
        val handle = (bridge as? UniFFINativeClientBridge)?.rawHandle as? NativeClientHandle ?: return null
        return runCatching { Adapter(handle.conversationCache()) }.getOrNull()
    }

    private class Adapter(private val cache: ConversationCache) : ThreadBaselineCache {
        override fun sizes(): Map<String, Long> {
            val generation = cache.generation()
            return cache.listScopes(generation, CacheReadClass.REQUIRED).associateWith { scope ->
                val saved = cache.loadScope(generation, CacheReadClass.REQUIRED, scope)
                if (saved == null) 0L else saved.baseline.size.toLong() + saved.deltas.sumOf { it.payload.size.toLong() }
            }
        }

        override fun remove(scopes: List<String>) {
            scopes.chunked(MAX_OPS_PER_WRITE).forEach { chunk ->
                cache.writeBatch(cache.generation(), CacheWriteClass.ESSENTIAL, chunk.map { CacheWriteOp.RemoveScope(it) })
            }
        }
    }

    private const val MAX_OPS_PER_WRITE = 512
}
