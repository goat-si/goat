package si.goat.mobile.features.threads.list

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** The groups folded on this phone (web `sections.ts:55-91`). Group ids are unique across machines. */
internal class ThreadGroupFolds(private val preferences: SharedPreferences? = null) {
    private var folded: Set<String> = preferences?.getStringSet(KEY, null).orEmpty().toSet()

    val groupIds: Set<String> get() = folded

    fun toggle(groupId: String): Set<String> = save(if (groupId in folded) folded - groupId else folded + groupId)

    fun forget(groupId: String) {
        if (groupId in folded) save(folded - groupId)
    }

    private fun save(next: Set<String>): Set<String> {
        folded = next
        preferences?.edit()?.putStringSet(KEY, next)?.apply()
        return next
    }

    companion object {
        private const val PREFS_NAME = "goat2_thread_group_folds"
        private const val KEY = "folded"

        fun of(context: Context): ThreadGroupFolds =
            ThreadGroupFolds(context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE))
    }
}

/**
 * The thread groups and bot attention of every connected machine (iOS `ThreadsGroupsAndAttentionStore`).
 *
 * The view model keeps it, so what each machine sent, its read position and what the person dismissed outlive a
 * search, the Terminals filter, a machine switch and a visit to another tab. Used on the main thread.
 */
internal class ThreadGroupsHub(private val rpc: LiveViewHostRpc, private val scope: CoroutineScope) {
    private val controllers = LinkedHashMap<String, ThreadGroupsAndAttentionController>()
    private val _machines = MutableStateFlow<List<ThreadGroupsAndAttentionController>>(emptyList())

    /** One controller for each machine that is connected now. */
    val machines: StateFlow<List<ThreadGroupsAndAttentionController>> = _machines.asStateFlow()

    private var folds: ThreadGroupFolds? = null
    private var wanted: List<String> = emptyList()
    private var onScreen = false

    fun attach(context: Context) {
        if (folds == null) folds = ThreadGroupFolds.of(context)
    }

    /** The machines to follow. One that dropped keeps its state and continues from its last event when it returns. */
    fun follow(environmentIds: List<String>) {
        wanted = environmentIds
        reconcile()
    }

    fun setOnScreen(isOnScreen: Boolean) {
        onScreen = isOnScreen
        reconcile()
    }

    private fun reconcile() {
        val following = if (onScreen) wanted.toSet() else emptySet()
        controllers.forEach { (environmentId, controller) -> if (environmentId !in following) controller.stop() }
        for (environmentId in following) {
            controllers.getOrPut(environmentId) {
                ThreadGroupsAndAttentionController(rpc, environmentId, scope, folds = folds ?: ThreadGroupFolds())
            }.start()
        }
        _machines.value = wanted.mapNotNull(controllers::get)
    }
}

/**
 * The machines that can keep groups and send attention: the ones this phone is connected to. A machine that only
 * comes through another one has no connection of its own to subscribe on.
 */
internal fun threadGroupMachineIds(machines: List<FleetMachine>, isOffline: Boolean, access: ThreadHostAccessSnapshot): List<String> =
    if (isOffline) {
        emptyList()
    } else {
        machines.filter { it.status == FleetStatus.ONLINE && (it.id in access.byEnvironment || it.id !in access.routes) }.map { it.id }
    }
