package expo.modules.goatwidgetexpiry

import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Context

/**
 * Pure widget-presence cache and Android AppWidgetManager gate.
 * Skips redundant widget pushes and expiry alarm wakeups when no widget instance is placed.
 */
internal class WidgetPresenceGate(
  private val nowMs: () -> Long = { System.currentTimeMillis() },
  private val cacheTtlMs: Long = DEFAULT_CACHE_TTL_MS,
) {
  private data class CachedPresence(val installed: Boolean, val observedAtMs: Long)

  private val cache = HashMap<String, CachedPresence>()

  @Synchronized
  fun isInstalled(name: String, query: (String) -> Boolean): Boolean {
    val now = nowMs()
    val cached = cache[name]
    if (cached != null && now - cached.observedAtMs in 0 until cacheTtlMs) {
      return cached.installed
    }
    val installed = try {
      query(name)
    } catch (_: Throwable) {
      // Fail open on transient binder/AppWidgetManager errors.
      true
    }
    cache[name] = CachedPresence(installed = installed, observedAtMs = now)
    return installed
  }

  @Synchronized
  fun invalidate(name: String? = null) {
    if (name == null) {
      cache.clear()
    } else {
      cache.remove(name)
    }
  }

  companion object {
    const val DEFAULT_CACHE_TTL_MS = 30_000L

    fun hasInstalledWidgets(context: Context, name: String): Boolean {
      return try {
        val manager = AppWidgetManager.getInstance(context) ?: return true
        val provider = ComponentName(context.packageName, "${context.packageName}.${name}Provider")
        manager.getAppWidgetIds(provider).isNotEmpty()
      } catch (_: Throwable) {
        true
      }
    }
  }
}
