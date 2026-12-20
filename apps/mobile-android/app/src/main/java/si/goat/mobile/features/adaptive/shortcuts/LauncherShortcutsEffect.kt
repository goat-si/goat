package si.goat.mobile.features.adaptive.shortcuts

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.open

/**
 * Opens an allowlisted launcher shortcut destination through [GoatDeepLink] and [GoatNavigator]
 * (`apps/mobile/src/features/shortcuts/useAppShortcuts.ts:34-56`,
 * `apps/mobile/src/features/shortcuts/appShortcuts.ts:62-70`,
 * `apps/mobile/src/Stack.tsx:827`).
 *
 * Returns `false` when [href] is not allowlisted, fails to parse, or its destination cannot open.
 */
fun GoatNavigator.openLauncherShortcut(href: String): Boolean {
    val allowedHref = shortcutHref(href) ?: return false
    // The path overload: the one-argument parse(url) expects a scheme.
    val link = GoatDeepLink.parse(allowedHref.trimStart('/'), emptyMap()) ?: return false
    return open(link)
}

/**
 * Extracts the active existing thread shortcut candidate from [topRoute] and resolves its title
 * from [threads] (`apps/mobile/src/features/shortcuts/appShortcuts.ts:28-55`,
 * `apps/mobile/src/features/shortcuts/useAppShortcuts.ts:60-64, 98`).
 */
fun activeThreadShortcut(
    topRoute: GoatRoute?,
    threads: List<ThreadSummary>,
): RecentThreadShortcut? {
    val threadRoute = topRoute as? GoatRoute.Thread ?: return null
    val existing = threadRoute.target as? GoatThreadTarget.Existing ?: return null
    val environmentId = existing.ref.environmentId.trim()
    val threadId = existing.ref.threadId.trim()
    if (environmentId.isEmpty() || threadId.isEmpty()) return null
    val matched = threads.firstOrNull { it.id == threadId && it.environmentId == environmentId }
        ?: threads.firstOrNull { it.id == threadId && it.environmentId.isEmpty() }
        ?: threads.firstOrNull { it.id == threadId }
    return RecentThreadShortcut(
        environmentId = environmentId,
        threadId = threadId,
        title = matched?.title ?: "",
    )
}

/**
 * Inputs observed by [RecentThreadShortcutSync] on each navigation, thread-list, environment, or
 * destination-registry update (`apps/mobile/src/features/shortcuts/useAppShortcuts.ts:58-117`).
 */
data class LauncherShortcutSyncState(
    val activeThread: RecentThreadShortcut?,
    val knownEnvironmentIds: Set<String>?,
    val includeNewTask: Boolean,
    val includeThreads: Boolean,
)

/**
 * Pure, Compose-free coordinator porting RN `useRecentThreadShortcutSync`
 * (`apps/mobile/src/features/shortcuts/useAppShortcuts.ts:58-117`).
 *
 * Loads persisted recents once, reconciles them whenever [LauncherShortcutSyncState] changes while
 * `knownEnvironmentIds != null`, and serializes saves and dynamic shortcut publishes in order off
 * the main thread without throwing on storage or publisher failures.
 */
class RecentThreadShortcutSync(
    private val store: RecentThreadShortcutStore,
    private val publisher: LauncherShortcutPublisher,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val onWarning: (message: String, error: Throwable) -> Unit = ::logLauncherShortcutWarning,
) {
    private data class Snapshot(
        val threads: List<RecentThreadShortcut>,
        val persistable: Boolean,
    )

    private val mutex = Mutex()
    private var snapshot: Snapshot? = null
    private var snapshotVersion: Int = 0
    private var lastSavedVersion: Int = -1
    private var lastPublishedActions: List<LauncherShortcutAction>? = null

    /**
     * Reconciles [state] against persisted recent threads, persisting and publishing updated
     * dynamic shortcuts in order on [ioDispatcher].
     */
    suspend fun sync(state: LauncherShortcutSyncState) {
        mutex.withLock {
            withContext(ioDispatcher) {
                val loaded = ensureLoaded()
                val knownEnvironments = state.knownEnvironmentIds ?: return@withContext

                val reconciled = reconcileRecentThreadShortcuts(
                    current = loaded.threads,
                    opened = state.activeThread,
                    knownEnvironments = knownEnvironments,
                )
                val current = if (reconciled != loaded.threads) {
                    val updated = Snapshot(threads = reconciled, persistable = true)
                    snapshot = updated
                    snapshotVersion += 1
                    updated
                } else {
                    loaded
                }

                val shouldSave = current.persistable && snapshotVersion != lastSavedVersion
                if (shouldSave) {
                    lastSavedVersion = snapshotVersion
                    try {
                        store.save(current.threads)
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (error: Exception) {
                        onWarning("[app-shortcuts] failed to persist recent threads", error)
                    }
                }

                val actions = buildShortcutActions(
                    recents = current.threads,
                    includeNewTask = state.includeNewTask,
                    includeThreads = state.includeThreads,
                )
                if (lastPublishedActions == null || actions != lastPublishedActions) {
                    lastPublishedActions = actions
                    try {
                        publisher.publish(actions)
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (error: Exception) {
                        onWarning("[app-shortcuts] failed to update launcher shortcuts", error)
                    }
                }
            }
        }
    }

    private fun ensureLoaded(): Snapshot {
        snapshot?.let { return it }
        val loaded = try {
            Snapshot(threads = store.load(), persistable = true)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            onWarning("[app-shortcuts] failed to load recent threads", error)
            Snapshot(threads = emptyList(), persistable = false)
        }
        snapshot = loaded
        snapshotVersion = 1
        return loaded
    }
}

/**
 * Keeps Android dynamic launcher shortcuts synchronized with the active thread, known
 * environments, and registered navigation destinations
 * (`apps/mobile/src/features/shortcuts/useAppShortcuts.ts:58-117`).
 */
@Composable
fun LauncherShortcutsEffect(
    navigator: GoatNavigator,
    threads: List<ThreadSummary>,
    knownEnvironmentIds: Set<String>?,
    store: RecentThreadShortcutStore,
    publisher: LauncherShortcutPublisher,
) {
    val syncState = LauncherShortcutSyncState(
        activeThread = activeThreadShortcut(navigator.topRoute, threads),
        knownEnvironmentIds = knownEnvironmentIds,
        includeNewTask = navigator.canOpen(GoatRouteName.NewTaskProject),
        includeThreads = navigator.canOpen(GoatRouteName.Thread),
    )
    val sync = remember(store, publisher) {
        RecentThreadShortcutSync(store = store, publisher = publisher)
    }
    val latestState = rememberUpdatedState(syncState)
    LaunchedEffect(sync) {
        snapshotFlow { latestState.value }.collect { state ->
            sync.sync(state)
        }
    }
}
