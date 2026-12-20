package si.goat.mobile.ui.adaptive.shortcuts

import android.content.Context
import android.content.Intent
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.test.core.app.ApplicationProvider
import java.io.IOException
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.adaptive.shortcuts.EXTRA_SHORTCUT_HREF
import si.goat.mobile.features.adaptive.shortcuts.LauncherShortcutSyncState
import si.goat.mobile.features.adaptive.shortcuts.NEW_TASK_SHORTCUT_ID
import si.goat.mobile.features.adaptive.shortcuts.NEW_TASK_SHORTCUT_TITLE
import si.goat.mobile.features.adaptive.shortcuts.RecentThreadShortcut
import si.goat.mobile.features.adaptive.shortcuts.RecentThreadShortcutSync
import si.goat.mobile.features.adaptive.shortcuts.SharedPreferencesRecentThreadShortcutStore
import si.goat.mobile.features.adaptive.shortcuts.ShortcutManagerCompatPublisher
import si.goat.mobile.features.adaptive.shortcuts.buildShortcutActions
import si.goat.mobile.features.adaptive.shortcuts.launcherShortcutHref

/**
 * Robolectric tests for [ShortcutManagerCompatPublisher],
 * [SharedPreferencesRecentThreadShortcutStore], and [launcherShortcutHref].
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ShortcutManagerCompatPublisherTest {

    @Test
    fun publisherSetsDynamicShortcutsWithExpectedIdsLabelsAndIntentExtras() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val publisher = ShortcutManagerCompatPublisher(context)
        val actions = buildShortcutActions(
            recents = listOf(
                RecentThreadShortcut(
                    environmentId = "env 1",
                    threadId = "thread/2",
                    title = "Spaced out",
                ),
                RecentThreadShortcut(
                    environmentId = "env-2",
                    threadId = "thread-3",
                    title = "   ",
                ),
            ),
            includeNewTask = true,
            includeThreads = true,
        )

        publisher.publish(actions)

        val dynamic = ShortcutManagerCompat.getDynamicShortcuts(context).sortedBy { it.rank }
        assertEquals(3, dynamic.size)

        assertEquals(NEW_TASK_SHORTCUT_ID, dynamic[0].id)
        assertEquals(NEW_TASK_SHORTCUT_TITLE, dynamic[0].shortLabel.toString())
        assertEquals(Intent.ACTION_VIEW, dynamic[0].intent.action)
        assertEquals("si.goat.mobile.app.MainActivity", dynamic[0].intent.component?.className)
        assertEquals("/new", dynamic[0].intent.getStringExtra(EXTRA_SHORTCUT_HREF))
        assertEquals("/new", launcherShortcutHref(dynamic[0].intent))

        assertEquals("thread:/threads/env%201/thread%2F2", dynamic[1].id)
        assertEquals("Spaced out", dynamic[1].shortLabel.toString())
        assertEquals(Intent.ACTION_VIEW, dynamic[1].intent.action)
        assertEquals("si.goat.mobile.app.MainActivity", dynamic[1].intent.component?.className)
        assertEquals("/threads/env%201/thread%2F2", dynamic[1].intent.getStringExtra(EXTRA_SHORTCUT_HREF))
        assertEquals("/threads/env%201/thread%2F2", launcherShortcutHref(dynamic[1].intent))

        assertEquals("thread:/threads/env-2/thread-3", dynamic[2].id)
        assertEquals("Thread", dynamic[2].shortLabel.toString())
        assertEquals("/threads/env-2/thread-3", launcherShortcutHref(dynamic[2].intent))

        // Replacing with a smaller set removes previously published dynamic shortcuts.
        publisher.publish(buildShortcutActions(emptyList(), includeNewTask = true, includeThreads = false))
        val updated = ShortcutManagerCompat.getDynamicShortcuts(context)
        assertEquals(listOf(NEW_TASK_SHORTCUT_ID), updated.map { it.id })
    }

    @Test
    fun sharedPreferencesStoreRoundTripsAndFiltersMalformedEntries() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val writer = SharedPreferencesRecentThreadShortcutStore(context)
        assertTrue(writer.load().isEmpty())

        val saved = listOf(
            RecentThreadShortcut("env 1", "thread/2", "Fix build"),
            RecentThreadShortcut("env-2", "thread-3", ""),
        )
        writer.save(saved)

        val reader = SharedPreferencesRecentThreadShortcutStore(context)
        assertEquals(saved, reader.load())

        // Malformed individual records are filtered out like RN mobile-storage.ts:245-253.
        val prefs = context.getSharedPreferences(
            SharedPreferencesRecentThreadShortcutStore.PREFS_NAME,
            Context.MODE_PRIVATE,
        )
        prefs.edit().putString(
            SharedPreferencesRecentThreadShortcutStore.KEY_RECENT_THREAD_SHORTCUTS,
            """{"threads":[""" +
                """{"environmentId":"","threadId":"t1","title":"bad"},""" +
                """{"environmentId":"e1","threadId":"","title":"bad"},""" +
                """{"environmentId":"e1","threadId":"t1","title":42},""" +
                """{"environmentId":"e1","threadId":"t2","title":"good"}]}""",
        ).commit()
        assertEquals(
            listOf(RecentThreadShortcut("e1", "t2", "good")),
            reader.load(),
        )
    }

    @Test
    fun sharedPreferencesStoreCorruptJsonTriggersNonPersistableFallbackInSync() = runTest {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences(
            SharedPreferencesRecentThreadShortcutStore.PREFS_NAME,
            Context.MODE_PRIVATE,
        )
        val corrupt = "{not-valid-json"
        prefs.edit().putString(
            SharedPreferencesRecentThreadShortcutStore.KEY_RECENT_THREAD_SHORTCUTS,
            corrupt,
        ).commit()

        val store = SharedPreferencesRecentThreadShortcutStore(context)
        assertThrows(IOException::class.java) { store.load() }

        val publisher = ShortcutManagerCompatPublisher(context)
        val warnings = mutableListOf<String>()
        val sync = RecentThreadShortcutSync(
            store = store,
            publisher = publisher,
            ioDispatcher = StandardTestDispatcher(testScheduler),
            onWarning = { msg, _ -> warnings += msg },
        )

        sync.sync(
            LauncherShortcutSyncState(
                activeThread = null,
                knownEnvironmentIds = setOf("env-1"),
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(1, warnings.size)
        // Corrupt stored payload was not clobbered because the failed load is non-persistable.
        assertEquals(
            corrupt,
            prefs.getString(SharedPreferencesRecentThreadShortcutStore.KEY_RECENT_THREAD_SHORTCUTS, null),
        )
        assertEquals(
            listOf(NEW_TASK_SHORTCUT_ID),
            ShortcutManagerCompat.getDynamicShortcuts(context).map { it.id },
        )
    }

    @Test
    fun launcherShortcutHrefRejectsNonAllowlistedAndMalformedExtras() {
        assertNull(launcherShortcutHref(null))
        assertNull(launcherShortcutHref(Intent(Intent.ACTION_VIEW)))

        val nonStringExtra = Intent(Intent.ACTION_VIEW).putExtra(EXTRA_SHORTCUT_HREF, 3)
        assertNull(launcherShortcutHref(nonStringExtra))

        for (disallowed in listOf(
            "https://evil.example",
            "//evil.example",
            "/settings",
            "/threads/only-one-segment",
            "/threads/a/b/c",
            "/threads//x",
            "/threads/a/b?x=1",
            "/threads/a/b#frag",
            "/new/extra",
        )) {
            val intent = Intent(Intent.ACTION_VIEW).putExtra(EXTRA_SHORTCUT_HREF, disallowed)
            assertNull("Expected null for '$disallowed'", launcherShortcutHref(intent))
        }

        val validNew = Intent(Intent.ACTION_VIEW).putExtra(EXTRA_SHORTCUT_HREF, "/new")
        assertEquals("/new", launcherShortcutHref(validNew))

        val validThread = Intent(Intent.ACTION_VIEW)
            .putExtra(EXTRA_SHORTCUT_HREF, "/threads/env%201/thread%2F2")
        assertEquals("/threads/env%201/thread%2F2", launcherShortcutHref(validThread))
    }
}
