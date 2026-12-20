package si.goat.mobile.features.adaptive.shortcuts

import android.content.Context
import android.content.Intent
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import si.goat.mobile.R

/**
 * Intent extra carrying the launcher shortcut deep-link path to `MainActivity`
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:103-119`,
 * `apps/mobile/src/features/shortcuts/useAppShortcuts.ts:42-53`).
 */
const val EXTRA_SHORTCUT_HREF = "si.goat.mobile.SHORTCUT_HREF"

private const val MAIN_ACTIVITY_CLASS_NAME = "si.goat.mobile.app.MainActivity"

/**
 * Extracts and allowlists the launcher shortcut destination from [intent], returning `null` when
 * the extra is absent, non-string, or not in the shortcut allowlist
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:62-70`).
 */
fun launcherShortcutHref(intent: Intent?): String? {
    val raw = try {
        intent?.getStringExtra(EXTRA_SHORTCUT_HREF)
    } catch (_: RuntimeException) {
        null
    }
    return shortcutHref(raw)
}

/**
 * Publishes the current dynamic Android launcher shortcuts
 * (`apps/mobile/src/features/shortcuts/useAppShortcuts.ts:112-114`).
 */
interface LauncherShortcutPublisher {
    fun publish(actions: List<LauncherShortcutAction>)
}

/**
 * [LauncherShortcutPublisher] backed by [ShortcutManagerCompat.setDynamicShortcuts]
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:103-119`,
 * `apps/mobile/src/features/shortcuts/useAppShortcuts.ts:112-114`).
 */
class ShortcutManagerCompatPublisher(
    context: Context,
) : LauncherShortcutPublisher {

    private val appContext: Context = context.applicationContext ?: context

    override fun publish(actions: List<LauncherShortcutAction>) {
        val shortcuts = actions.mapIndexed { index, action ->
            val iconRes = if (action.id == NEW_TASK_SHORTCUT_ID) {
                R.drawable.ic_goat_new_thread
            } else {
                R.drawable.ic_goat_threads
            }
            val label = action.title.ifBlank { THREAD_SHORTCUT_FALLBACK_TITLE }
            val intent = Intent(Intent.ACTION_VIEW)
                .setClassName(appContext, MAIN_ACTIVITY_CLASS_NAME)
                .putExtra(EXTRA_SHORTCUT_HREF, action.href)
            ShortcutInfoCompat.Builder(appContext, action.id)
                .setShortLabel(label)
                .setIcon(IconCompat.createWithResource(appContext, iconRes))
                .setIntent(intent)
                .setRank(index)
                .build()
        }
        ShortcutManagerCompat.setDynamicShortcuts(appContext, shortcuts)
    }
}
