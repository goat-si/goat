package si.goat.mobile.ui.adaptive.shortcuts

import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.shortcuts.LauncherShortcutAction
import si.goat.mobile.features.adaptive.shortcuts.LauncherShortcutPublisher
import si.goat.mobile.features.adaptive.shortcuts.LauncherShortcutSyncState
import si.goat.mobile.features.adaptive.shortcuts.NEW_TASK_SHORTCUT_ID
import si.goat.mobile.features.adaptive.shortcuts.RecentThreadShortcut
import si.goat.mobile.features.adaptive.shortcuts.RecentThreadShortcutStore
import si.goat.mobile.features.adaptive.shortcuts.RecentThreadShortcutSync

/**
 * Pure JVM tests for [RecentThreadShortcutSync] mirroring
 * `apps/mobile/src/features/shortcuts/useAppShortcuts.ts:58-117`.
 */
class RecentThreadShortcutSyncTest {

    private class FakeStore(
        initial: List<RecentThreadShortcut> = emptyList(),
        var failLoad: Throwable? = null,
        var failSave: Throwable? = null,
        private val events: MutableList<String>? = null,
    ) : RecentThreadShortcutStore {
        var persisted: List<RecentThreadShortcut> = initial
        var loadCalls: Int = 0
        val savedHistory = mutableListOf<List<RecentThreadShortcut>>()

        override fun load(): List<RecentThreadShortcut> {
            loadCalls += 1
            events?.add("load")
            failLoad?.let { throw it }
            return persisted
        }

        override fun save(threads: List<RecentThreadShortcut>) {
            events?.add("save:${threads.map { it.threadId }}")
            failSave?.let { throw it }
            persisted = threads
            savedHistory += threads
        }
    }

    private class FakePublisher(
        var failPublish: Throwable? = null,
        private val events: MutableList<String>? = null,
    ) : LauncherShortcutPublisher {
        val publishedHistory = mutableListOf<List<LauncherShortcutAction>>()

        override fun publish(actions: List<LauncherShortcutAction>) {
            events?.add("publish:${actions.map { it.id }}")
            failPublish?.let { throw it }
            publishedHistory += actions
        }
    }

    private fun thread(suffix: String, title: String = "Thread $suffix"): RecentThreadShortcut =
        RecentThreadShortcut(
            environmentId = "env-$suffix",
            threadId = "thread-$suffix",
            title = title,
        )

    @Test
    fun waitsForKnownEnvironmentsBeforeSavingOrPublishingAndLoadsOnlyOnce() = runTest {
        val events = mutableListOf<String>()
        val persisted = listOf(thread("a"))
        val store = FakeStore(initial = persisted, events = events)
        val publisher = FakePublisher(events = events)
        val warnings = mutableListOf<Pair<String, Throwable>>()
        val sync = RecentThreadShortcutSync(
            store = store,
            publisher = publisher,
            ioDispatcher = StandardTestDispatcher(testScheduler),
            onWarning = { msg, err -> warnings += msg to err },
        )

        sync.sync(
            LauncherShortcutSyncState(
                activeThread = thread("b"),
                knownEnvironmentIds = null,
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(1, store.loadCalls)
        assertTrue(store.savedHistory.isEmpty())
        assertTrue(publisher.publishedHistory.isEmpty())

        sync.sync(
            LauncherShortcutSyncState(
                activeThread = thread("b"),
                knownEnvironmentIds = setOf("env-a", "env-b"),
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(1, store.loadCalls)
        assertEquals(listOf(listOf(thread("b"), thread("a"))), store.savedHistory)
        assertEquals(1, publisher.publishedHistory.size)
        assertEquals(
            listOf(
                NEW_TASK_SHORTCUT_ID,
                "thread:/threads/env-b/thread-b",
                "thread:/threads/env-a/thread-a",
            ),
            publisher.publishedHistory.single().map { it.id },
        )
        assertEquals(
            listOf(
                "load",
                "save:[thread-b, thread-a]",
                "publish:[new-task, thread:/threads/env-b/thread-b, thread:/threads/env-a/thread-a]",
            ),
            events,
        )
        assertTrue(warnings.isEmpty())
    }

    @Test
    fun updatesTitleWhenLoadedAndSkipsRedundantSavesOrPublishes() = runTest {
        val store = FakeStore(initial = emptyList())
        val publisher = FakePublisher()
        val sync = RecentThreadShortcutSync(
            store = store,
            publisher = publisher,
            ioDispatcher = StandardTestDispatcher(testScheduler),
            onWarning = { _, _ -> },
        )

        val envSet = setOf("env-a")
        // Open before title is resolved -> falls back to "Thread" in shortcut action.
        sync.sync(
            LauncherShortcutSyncState(
                activeThread = thread("a", title = ""),
                knownEnvironmentIds = envSet,
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(1, store.savedHistory.size)
        assertEquals("Thread", publisher.publishedHistory.last()[1].title)

        // Identical state -> no redundant save or publish.
        sync.sync(
            LauncherShortcutSyncState(
                activeThread = thread("a", title = ""),
                knownEnvironmentIds = envSet,
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(1, store.savedHistory.size)
        assertEquals(1, publisher.publishedHistory.size)

        // Thread summary title arrives -> saves and re-publishes with real title.
        sync.sync(
            LauncherShortcutSyncState(
                activeThread = thread("a", title = "Fix build"),
                knownEnvironmentIds = envSet,
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(2, store.savedHistory.size)
        assertEquals("Fix build", store.savedHistory.last().single().title)
        assertEquals("Fix build", publisher.publishedHistory.last()[1].title)
    }

    @Test
    fun dropsRemovedEnvironmentsAndIgnoresUnknownActiveThread() = runTest {
        val kept = thread("keep")
        val removed = thread("gone")
        val store = FakeStore(initial = listOf(removed, kept))
        val publisher = FakePublisher()
        val sync = RecentThreadShortcutSync(
            store = store,
            publisher = publisher,
            ioDispatcher = StandardTestDispatcher(testScheduler),
            onWarning = { _, _ -> },
        )

        sync.sync(
            LauncherShortcutSyncState(
                activeThread = removed,
                knownEnvironmentIds = setOf(kept.environmentId),
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(listOf(kept), store.savedHistory.single())
        assertEquals(
            listOf(NEW_TASK_SHORTCUT_ID, "thread:/threads/env-keep/thread-keep"),
            publisher.publishedHistory.single().map { it.id },
        )
    }

    @Test
    fun loadFailureLeavesStateEmptyAndNonPersistableUntilNextReconcileChange() = runTest {
        val store = FakeStore(failLoad = IllegalStateException("prefs locked"))
        val publisher = FakePublisher()
        val warnings = mutableListOf<Pair<String, Throwable>>()
        val sync = RecentThreadShortcutSync(
            store = store,
            publisher = publisher,
            ioDispatcher = StandardTestDispatcher(testScheduler),
            onWarning = { msg, err -> warnings += msg to err },
        )

        // Load fails -> do NOT overwrite persisted storage with empty list, still publish New task.
        sync.sync(
            LauncherShortcutSyncState(
                activeThread = null,
                knownEnvironmentIds = setOf("env-a"),
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(1, warnings.size)
        assertTrue(store.savedHistory.isEmpty())
        assertEquals(listOf(NEW_TASK_SHORTCUT_ID), publisher.publishedHistory.single().map { it.id })

        // Opening a thread changes the reconciled list -> becomes persistable and saves.
        sync.sync(
            LauncherShortcutSyncState(
                activeThread = thread("a"),
                knownEnvironmentIds = setOf("env-a"),
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(listOf(listOf(thread("a"))), store.savedHistory)
        assertEquals(
            listOf(NEW_TASK_SHORTCUT_ID, "thread:/threads/env-a/thread-a"),
            publisher.publishedHistory.last().map { it.id },
        )
    }

    @Test
    fun logsSaveAndPublishFailuresWithoutThrowing() = runTest {
        val store = FakeStore(failSave = IllegalStateException("disk full"))
        val publisher = FakePublisher()
        val warnings = mutableListOf<Pair<String, Throwable>>()
        val sync = RecentThreadShortcutSync(
            store = store,
            publisher = publisher,
            ioDispatcher = StandardTestDispatcher(testScheduler),
            onWarning = { msg, err -> warnings += msg to err },
        )

        // Save fails -> logs warning and STILL publishes shortcuts.
        sync.sync(
            LauncherShortcutSyncState(
                activeThread = thread("a"),
                knownEnvironmentIds = setOf("env-a"),
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(1, warnings.size)
        assertTrue(warnings.single().first.contains("persist"))
        assertEquals(1, publisher.publishedHistory.size)

        // Publish fails -> logs warning without throwing.
        publisher.failPublish = IllegalStateException("shortcut manager unavailable")
        sync.sync(
            LauncherShortcutSyncState(
                activeThread = thread("b"),
                knownEnvironmentIds = setOf("env-a", "env-b"),
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(3, warnings.size)
        assertTrue(warnings.last().first.contains("update launcher shortcuts"))
    }

    @Test
    fun republishesWhenDestinationRegistrationChangesWithoutRedundantSave() = runTest {
        val store = FakeStore(initial = listOf(thread("a")))
        val publisher = FakePublisher()
        val sync = RecentThreadShortcutSync(
            store = store,
            publisher = publisher,
            ioDispatcher = StandardTestDispatcher(testScheduler),
            onWarning = { _, _ -> },
        )

        sync.sync(
            LauncherShortcutSyncState(
                activeThread = null,
                knownEnvironmentIds = setOf("env-a"),
                includeNewTask = false,
                includeThreads = true,
            ),
        )
        assertEquals(1, store.savedHistory.size)
        assertEquals(
            listOf("thread:/threads/env-a/thread-a"),
            publisher.publishedHistory.last().map { it.id },
        )

        // NewTaskProject registers -> re-publishes with New task first without re-saving.
        sync.sync(
            LauncherShortcutSyncState(
                activeThread = null,
                knownEnvironmentIds = setOf("env-a"),
                includeNewTask = true,
                includeThreads = true,
            ),
        )
        assertEquals(1, store.savedHistory.size)
        assertEquals(2, publisher.publishedHistory.size)
        assertEquals(
            listOf(NEW_TASK_SHORTCUT_ID, "thread:/threads/env-a/thread-a"),
            publisher.publishedHistory.last().map { it.id },
        )
    }

    @Test
    fun serializesConcurrentSyncCallsInOrder() = runTest {
        val events = mutableListOf<String>()
        val store = FakeStore(events = events)
        val publisher = FakePublisher(events = events)
        val sync = RecentThreadShortcutSync(
            store = store,
            publisher = publisher,
            ioDispatcher = StandardTestDispatcher(testScheduler),
            onWarning = { _, _ -> },
        )
        val envs = setOf("env-a", "env-b")

        val first = async {
            sync.sync(
                LauncherShortcutSyncState(
                    activeThread = thread("a"),
                    knownEnvironmentIds = envs,
                    includeNewTask = true,
                    includeThreads = true,
                ),
            )
        }
        val second = async {
            sync.sync(
                LauncherShortcutSyncState(
                    activeThread = thread("b"),
                    knownEnvironmentIds = envs,
                    includeNewTask = true,
                    includeThreads = true,
                ),
            )
        }
        awaitAll(first, second)

        assertEquals(1, store.loadCalls)
        assertEquals(
            listOf(
                "load",
                "save:[thread-a]",
                "publish:[new-task, thread:/threads/env-a/thread-a]",
                "save:[thread-b, thread-a]",
                "publish:[new-task, thread:/threads/env-b/thread-b, thread:/threads/env-a/thread-a]",
            ),
            events,
        )
    }
}
