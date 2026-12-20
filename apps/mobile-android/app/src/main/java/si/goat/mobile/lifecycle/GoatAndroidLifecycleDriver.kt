package si.goat.mobile.lifecycle

import android.content.ComponentCallbacks2
import android.content.Context
import android.content.res.Configuration
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import java.util.concurrent.Executor
import java.util.concurrent.Executors

/**
 * Process lifecycle state matching `NativeSuspension` across iOS and Android.
 *
 * Processes begin in [BACKGROUND] (for example push / WorkManager cold launches) until
 * `ProcessLifecycleOwner` emits `ON_START`.
 */
enum class ProcessAppState {
    ACTIVE,
    INACTIVE,
    BACKGROUND,
}

/**
 * Coarse memory pressure severity forwarded to Rust caches (`ConversationCache.trimMemory()` and
 * `ThreadSessionHandle.trimOnMemoryWarning()`).
 */
enum class MemoryPressureLevel {
    LOW,
    MODERATE,
    CRITICAL,
}

/**
 * Participant driven by `ProcessLifecycleOwner` transitions on a dedicated lifecycle executor.
 *
 * SQLite WAL flush and handle quiescence MUST happen in [didEnterBackground] (`ON_STOP`),
 * NOT in [willResignActive] (`ON_PAUSE`), because `ON_PAUSE` fires during Android Split-Screen
 * and DeX focus switches while the app remains visible and interactive.
 */
interface GoatLifecycleParticipant {
    /** Process `ON_PAUSE` (e.g. Split-Screen/DeX focus loss): pause optional work only; do NOT close SQLite handles. */
    fun willResignActive()

    /** Process `ON_STOP`: flush SQLite WAL and close open cache handles cleanly. */
    fun didEnterBackground()

    /** Process `ON_START`: process returning to foreground. */
    fun willEnterForeground()

    /** Process `ON_RESUME`: process actively resumed. */
    fun didBecomeActive()
}

/**
 * Memory & UI-cache eviction participant bound to `ComponentCallbacks2`.
 */
interface GoatMemoryTrimParticipant {
    /**
     * Triggered strictly on [ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN]: evict pooled WebViews and
     * offscreen UI bitmaps without treating backgrounding as a critical memory warning.
     */
    fun onUiHidden()

    /**
     * Triggered on genuine memory pressure (`>= TRIM_MEMORY_RUNNING_LOW` or `onLowMemory()`):
     * trim Rust `ConversationCache` / streaming buffers.
     */
    fun onTrimMemory(androidLevel: Int, severity: MemoryPressureLevel)
}

/**
 * Bridges Android `ProcessLifecycleOwner` and `ComponentCallbacks2` to Rust `ConversationCache`
 * SQLite WAL quiescence, `trimMemory()`, and WebView UI-cache eviction.
 *
 * All participant callbacks (including registration catch-up) run sequentially on a single daemon
 * executor off the main thread and outside the internal monitor lock, skipping any participant
 * unregistered before its queued task runs.
 */
class GoatAndroidLifecycleDriver(
    private val executor: Executor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "goat-android-lifecycle").apply { isDaemon = true }
    },
    private val errorReporter: (String, Throwable) -> Unit = { op, error ->
        System.err.println("GoatAndroidLifecycleDriver: $op failed: $error")
    },
) : DefaultLifecycleObserver, ComponentCallbacks2 {

    private data class RegisteredLifecycle(
        val participant: GoatLifecycleParticipant,
        val token: Long,
    )

    private data class RegisteredMemory(
        val participant: GoatMemoryTrimParticipant,
        val token: Long,
    )

    private val lock = Any()
    private val lifecycleParticipants = ArrayList<RegisteredLifecycle>()
    private val memoryParticipants = ArrayList<RegisteredMemory>()
    private var nextRegistrationToken: Long = 1L
    private var state: ProcessAppState = ProcessAppState.BACKGROUND
    private var attachedContext: Context? = null
    private var attachedOwner: LifecycleOwner? = null

    val currentState: ProcessAppState
        get() = synchronized(lock) { state }

    val lifecycleParticipantCount: Int
        get() = synchronized(lock) { lifecycleParticipants.size }

    val memoryParticipantCount: Int
        get() = synchronized(lock) { memoryParticipants.size }

    val isAttached: Boolean
        get() = synchronized(lock) { attachedOwner != null }

    fun attach(
        context: Context,
        lifecycleOwner: LifecycleOwner = ProcessLifecycleOwner.get(),
    ) {
        val appContext = context.applicationContext
        synchronized(lock) {
            if (attachedOwner != null) return
            attachedContext = appContext
            attachedOwner = lifecycleOwner
        }
        lifecycleOwner.lifecycle.addObserver(this)
        appContext.registerComponentCallbacks(this)
    }

    fun detach() {
        val (context, owner) = synchronized(lock) {
            val pair = attachedContext to attachedOwner
            attachedContext = null
            attachedOwner = null
            pair
        }
        owner?.lifecycle?.removeObserver(this)
        context?.unregisterComponentCallbacks(this)
    }

    /**
     * Registers [participant] and schedules an executor catch-up transition to [currentState]
     * outside [lock], ensuring no blocking SQLite/IO runs on the caller thread or under monitor lock.
     */
    fun registerLifecycleParticipant(participant: GoatLifecycleParticipant): Boolean {
        val (catchUpState, token) = synchronized(lock) {
            if (lifecycleParticipants.any { it.participant === participant }) return false
            val assignedToken = nextRegistrationToken++
            lifecycleParticipants.add(RegisteredLifecycle(participant, assignedToken))
            state to assignedToken
        }
        when (catchUpState) {
            ProcessAppState.ACTIVE -> Unit
            ProcessAppState.INACTIVE -> executor.execute {
                if (isLifecycleRegistrationActive(participant, token)) {
                    guarded("catchUp.willResignActive") { participant.willResignActive() }
                }
            }

            ProcessAppState.BACKGROUND -> executor.execute {
                if (isLifecycleRegistrationActive(participant, token)) {
                    guarded("catchUp.didEnterBackground") { participant.didEnterBackground() }
                }
            }
        }
        return true
    }

    fun unregisterLifecycleParticipant(participant: GoatLifecycleParticipant): Boolean =
        synchronized(lock) { lifecycleParticipants.removeAll { it.participant === participant } }

    fun registerMemoryParticipant(participant: GoatMemoryTrimParticipant): Boolean =
        synchronized(lock) {
            if (memoryParticipants.any { it.participant === participant }) return@synchronized false
            val assignedToken = nextRegistrationToken++
            memoryParticipants.add(RegisteredMemory(participant, assignedToken))
            true
        }

    fun unregisterMemoryParticipant(participant: GoatMemoryTrimParticipant): Boolean =
        synchronized(lock) { memoryParticipants.removeAll { it.participant === participant } }

    // DefaultLifecycleObserver (ProcessLifecycleOwner)

    override fun onStart(owner: LifecycleOwner) {
        dispatchLifecycle("willEnterForeground", { ProcessAppState.INACTIVE }) {
            it.willEnterForeground()
        }
    }

    override fun onResume(owner: LifecycleOwner) {
        dispatchLifecycle("didBecomeActive", { ProcessAppState.ACTIVE }) {
            it.didBecomeActive()
        }
    }

    override fun onPause(owner: LifecycleOwner) {
        // Split-Screen / DeX triggers ON_PAUSE while the UI remains visible: transition to INACTIVE
        // without triggering SQLite WAL close (which belongs strictly to ON_STOP).
        dispatchLifecycle(
            what = "willResignActive",
            nextState = { current ->
                if (current == ProcessAppState.ACTIVE) ProcessAppState.INACTIVE else current
            },
        ) { it.willResignActive() }
    }

    override fun onStop(owner: LifecycleOwner) {
        // Genuine process backgrounding: flush SQLite WAL and close handles cleanly.
        dispatchLifecycle("didEnterBackground", { ProcessAppState.BACKGROUND }) {
            it.didEnterBackground()
        }
    }

    // ComponentCallbacks2

    override fun onTrimMemory(level: Int) {
        val snapshot = synchronized(lock) { memoryParticipants.toList() }
        if (snapshot.isEmpty()) return

        if (level == ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN) {
            executor.execute {
                snapshot.forEach { entry ->
                    if (isMemoryRegistrationActive(entry.participant, entry.token)) {
                        guarded("onUiHidden") { entry.participant.onUiHidden() }
                    }
                }
            }
            return
        }

        val severity = classifyMemoryPressure(level) ?: return
        executor.execute {
            snapshot.forEach { entry ->
                if (isMemoryRegistrationActive(entry.participant, entry.token)) {
                    guarded("onTrimMemory($level)") { entry.participant.onTrimMemory(level, severity) }
                }
            }
        }
    }

    @Deprecated("Deprecated in Android API 34; retained for minSdk 24 compatibility.")
    override fun onLowMemory() {
        val snapshot = synchronized(lock) { memoryParticipants.toList() }
        if (snapshot.isEmpty()) return
        executor.execute {
            snapshot.forEach { entry ->
                if (isMemoryRegistrationActive(entry.participant, entry.token)) {
                    guarded("onLowMemory") {
                        entry.participant.onTrimMemory(
                            ComponentCallbacks2.TRIM_MEMORY_COMPLETE,
                            MemoryPressureLevel.CRITICAL,
                        )
                    }
                }
            }
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) = Unit

    private fun isLifecycleRegistrationActive(
        participant: GoatLifecycleParticipant,
        token: Long,
    ): Boolean = synchronized(lock) {
        lifecycleParticipants.any { it.participant === participant && it.token == token }
    }

    private fun isMemoryRegistrationActive(
        participant: GoatMemoryTrimParticipant,
        token: Long,
    ): Boolean = synchronized(lock) {
        memoryParticipants.any { it.participant === participant && it.token == token }
    }

    private val sharedNativeSuspension: Any? by lazy {
        val clazz = runCatching {
            Class.forName("si.goat.mobile.platform.NativeSuspension")
        }.getOrNull() ?: return@lazy null
        val companion = runCatching { clazz.getField("Companion").get(null) }.getOrNull() ?: return@lazy null
        runCatching { companion.javaClass.getMethod("getShared").invoke(companion) }.getOrNull()
    }

    private fun dispatchLifecycle(
        what: String,
        nextState: (ProcessAppState) -> ProcessAppState,
        invoke: (GoatLifecycleParticipant) -> Unit,
    ) {
        val snapshot = synchronized(lock) {
            state = nextState(state)
            lifecycleParticipants.toList()
        }
        val shared = sharedNativeSuspension
        if (snapshot.isEmpty() && shared == null) return
        executor.execute {
            if (shared != null) {
                guarded("nativeSuspension.$what") {
                    runCatching { shared.javaClass.getMethod(what).invoke(shared) }
                }
            }
            snapshot.forEach { entry ->
                if (isLifecycleRegistrationActive(entry.participant, entry.token)) {
                    guarded(what) { invoke(entry.participant) }
                }
            }
        }
    }

    private fun guarded(what: String, block: () -> Unit): Boolean =
        try {
            block()
            true
        } catch (error: Throwable) {
            errorReporter(what, error)
            false
        }

    companion object {
        /**
         * Classifies Android `ComponentCallbacks2` trim levels into [MemoryPressureLevel], or
         * `null` for non-pressure hints (`TRIM_MEMORY_UI_HIDDEN` or `< TRIM_MEMORY_RUNNING_LOW`).
         */
        fun classifyMemoryPressure(level: Int): MemoryPressureLevel? = when {
            level == ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN -> null
            level < ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW -> null
            level >= ComponentCallbacks2.TRIM_MEMORY_COMPLETE -> MemoryPressureLevel.CRITICAL
            level == ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL -> MemoryPressureLevel.CRITICAL
            level >= ComponentCallbacks2.TRIM_MEMORY_MODERATE -> MemoryPressureLevel.MODERATE
            else -> MemoryPressureLevel.LOW
        }
    }
}
