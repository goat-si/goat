package si.goat.mobile.app

import android.content.BroadcastReceiver
import android.content.ComponentCallbacks2
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.res.Configuration
import android.os.PowerManager
import androidx.core.content.ContextCompat
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.features.devtools.mcpapp.McpAppInlineHeightCache
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.richcontent.code.SyntaxHighlighter
import si.goat.mobile.features.richcontent.livehtml.clearWidgetWebViewMemoryWarning
import si.goat.mobile.features.richcontent.livehtml.evictWidgetWebViewsOnMemoryWarning
import si.goat.mobile.features.richcontent.markdown.RichMarkdownBlockCache
import si.goat.mobile.features.richcontent.mermaid.MermaidRenderCache
import si.goat.mobile.features.threads.detail.ThreadMarkdownBlockCache
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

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
 * Optional lifecycle participant that holds a [NativeClientBridge]. When the same bridge is also
 * bound directly to [GoatAndroidLifecycleDriver], the driver takes sole ownership of bridge-level
 * `quiesceAndClose` / `resumeWrites` / `willResignActive` / `trimMemory` calls so `ON_STOP` never
 * double-quiesces the Rust SQLite handles.
 */
internal interface GoatBridgeLifecycleParticipant : GoatLifecycleParticipant {
    val nativeClientBridge: NativeClientBridge
    fun setBridgeLifecycleOwnedByDriver(owned: Boolean)
    fun setBridgeMemoryOwnedByDriver(owned: Boolean) = Unit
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
 * Built-in JVM cache and WebView memory-trim participant wired to [GoatAndroidLifecycleDriver].
 *
 * - On `TRIM_MEMORY_UI_HIDDEN`: evicts pooled live-visual WebViews via
 *   [evictWidgetWebViewsOnMemoryWarning] and clears [MermaidRenderCache] + [UnifiedMediaCache] L1 memory.
 * - On `onTrimMemory(>= TRIM_MEMORY_RUNNING_LOW)` and `onLowMemory()`: evicts WebViews and clears
 *   [MermaidRenderCache], [UnifiedMediaCache] L1 memory, [ThreadMarkdownBlockCache], and
 *   [SyntaxHighlighter], plus [McpAppInlineHeightCache] on
 *   [MemoryPressureLevel.MODERATE] and [MemoryPressureLevel.CRITICAL].
 * - On foreground return (`ON_START` / `ON_RESUME`): clears the WebView memory-warning cap via
 *   [clearWidgetWebViewMemoryWarning] so normal live-visual capacity recovers cleanly.
 */
class GoatJvmCacheMemoryTrimParticipant(
    private val onEvictWidgetWebViews: () -> Int = ::evictWidgetWebViewsOnMemoryWarning,
    private val onClearWidgetWebViewWarning: () -> Int = ::clearWidgetWebViewMemoryWarning,
    private val onClearMermaidCache: () -> Unit = MermaidRenderCache::clear,
    private val onClearMarkdownCache: () -> Unit = ThreadMarkdownBlockCache::clearForTests,
    private val onClearRichMarkdownCache: () -> Unit = RichMarkdownBlockCache::clear,
    private val onClearMcpHeightCache: () -> Unit = McpAppInlineHeightCache::clear,
    private val onClearMediaMemoryCache: () -> Unit = UnifiedMediaCache::clearMemory,
    private val onClearSyntaxHighlightCache: () -> Unit = SyntaxHighlighter::clearCache,
) : GoatMemoryTrimParticipant, GoatLifecycleParticipant {

    override fun onUiHidden() {
        onEvictWidgetWebViews()
        onClearMermaidCache()
        onClearMediaMemoryCache()
    }

    override fun onTrimMemory(androidLevel: Int, severity: MemoryPressureLevel) {
        onEvictWidgetWebViews()
        onClearMermaidCache()
        onClearMediaMemoryCache()
        onClearMarkdownCache()
        onClearRichMarkdownCache()
        onClearSyntaxHighlightCache()
        if (severity == MemoryPressureLevel.MODERATE || severity == MemoryPressureLevel.CRITICAL) {
            onClearMcpHeightCache()
        }
    }

    override fun willResignActive() = Unit

    override fun didEnterBackground() = Unit

    override fun willEnterForeground() {
        onClearWidgetWebViewWarning()
    }

    override fun didBecomeActive() {
        onClearWidgetWebViewWarning()
    }
}

/**
 * Bridges Android `ProcessLifecycleOwner` and `ComponentCallbacks2` exclusively to Rust
 * `NativeClientHandle` quiesce/resume/trimMemory (`RS-5`), plus registered JVM UI-cache
 * participants.
 *
 * All transitions (including registration catch-up) run sequentially on a single daemon executor
 * off the main thread and outside the internal monitor lock, skipping any participant or bridge
 * unbound before its queued task runs.
 */
class GoatAndroidLifecycleDriver(
    private val executor: Executor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "goat-android-lifecycle").apply { isDaemon = true }
    },
    private val errorReporter: (String, Throwable) -> Unit = { op, error ->
        System.err.println("GoatAndroidLifecycleDriver: $op failed: $error")
    },
    private val clockMs: () -> Long = { System.currentTimeMillis() },
    private val quiesceDeadlineMs: Long = DEFAULT_QUIESCE_DEADLINE_MS,
    private val backgroundSyncScheduler: (Context) -> Boolean = { context ->
        GoatBackgroundSyncScheduler.schedulePeriodicSync(context)
    },
    private val backgroundSyncCooldownMs: Long = GoatBackgroundSyncScheduler.MIN_RESCHEDULE_COOLDOWN_MS,
    private val powerSaveModeProvider: (Context) -> Boolean = GoatBackgroundSyncScheduler::isDevicePowerSaveMode,
    private val onPowerSaveModeChanged: ((Boolean) -> Unit)? = null,
) : DefaultLifecycleObserver, ComponentCallbacks2 {

    private data class RegisteredLifecycle(
        val participant: GoatLifecycleParticipant,
        val token: Long,
    )

    private data class RegisteredMemory(
        val participant: GoatMemoryTrimParticipant,
        val token: Long,
    )

    private data class BoundBridge(
        val bridge: NativeClientBridge,
        val token: Long,
    )

    private val lock = Any()
    private val lifecycleParticipants = ArrayList<RegisteredLifecycle>()
    private val memoryParticipants = ArrayList<RegisteredMemory>()
    private val pendingDispatches = ArrayDeque<() -> Unit>()
    private var drainScheduled: Boolean = false
    private var nextRegistrationToken: Long = 1L
    private var stateEpoch: Long = 0L
    private var state: ProcessAppState = ProcessAppState.BACKGROUND
    private var boundBridge: BoundBridge? = null
    private var lastBridgeQuiescedAtEpoch: Pair<NativeClientBridge, Long>? = null
    private var lastBridgeResignedAtEpoch: Pair<NativeClientBridge, Long>? = null
    private var attachedContext: Context? = null
    private var attachedOwner: LifecycleOwner? = null
    private var powerSaveReceiver: BroadcastReceiver? = null
    @Volatile private var powerSaveMode: Boolean = false
    private var lastBackgroundSyncScheduledAtMs: Long = Long.MIN_VALUE

    val currentState: ProcessAppState
        get() = synchronized(lock) { state }

    val isForeground: Boolean
        get() = synchronized(lock) { state != ProcessAppState.BACKGROUND }

    val isPowerSaveMode: Boolean
        get() = powerSaveMode

    val lifecycleParticipantCount: Int
        get() = synchronized(lock) { lifecycleParticipants.size }

    val memoryParticipantCount: Int
        get() = synchronized(lock) { memoryParticipants.size }

    val boundNativeClientBridge: NativeClientBridge?
        get() = synchronized(lock) { boundBridge?.bridge }

    val isAttached: Boolean
        get() = synchronized(lock) { attachedOwner != null }

    fun attach(
        context: Context,
        lifecycleOwner: LifecycleOwner = ProcessLifecycleOwner.get(),
    ) {
        val appContext = context.applicationContext
        val initialPowerSave = runCatching { powerSaveModeProvider(appContext) }.getOrDefault(false)
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(ctx: Context?, intent: Intent?) {
                if (intent?.action != PowerManager.ACTION_POWER_SAVE_MODE_CHANGED) return
                handlePowerSaveModeBroadcast(appContext)
            }
        }
        val shouldSchedule = synchronized(lock) {
            if (attachedOwner != null) return
            attachedContext = appContext
            attachedOwner = lifecycleOwner
            powerSaveMode = initialPowerSave
            powerSaveReceiver = receiver
            enqueueBackgroundSyncIfDueLocked(appContext, force = true)
        }
        lifecycleOwner.lifecycle.addObserver(this)
        appContext.registerComponentCallbacks(this)
        runCatching {
            ContextCompat.registerReceiver(
                appContext,
                receiver,
                IntentFilter(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED),
                ContextCompat.RECEIVER_NOT_EXPORTED,
            )
        }
        // Re-read after receiver registration so a toggle during attach is never missed.
        handlePowerSaveModeBroadcast(appContext)
        scheduleDrainIfNeeded(shouldSchedule)
    }

    fun detach() {
        val (context, owner, receiver) = synchronized(lock) {
            val triple = Triple(attachedContext, attachedOwner, powerSaveReceiver)
            attachedContext = null
            attachedOwner = null
            powerSaveReceiver = null
            powerSaveMode = false
            lastBackgroundSyncScheduledAtMs = Long.MIN_VALUE
            triple
        }
        owner?.lifecycle?.removeObserver(this)
        context?.unregisterComponentCallbacks(this)
        if (context != null && receiver != null) {
            runCatching { context.unregisterReceiver(receiver) }
        }
    }

    internal fun handlePowerSaveModeBroadcast(context: Context) {
        val next = runCatching { powerSaveModeProvider(context) }.getOrDefault(false)
        val shouldSchedule = synchronized(lock) {
            if (attachedContext == null) return@synchronized false
            val changed = powerSaveMode != next
            powerSaveMode = next
            if (!changed) return@synchronized false
            lastBackgroundSyncScheduledAtMs = clockMs()
            enqueueOnLock {
                val stillAttached = synchronized(lock) { attachedContext === context }
                if (stillAttached) {
                    guarded("powerSaveModeChanged") {
                        onPowerSaveModeChanged?.invoke(next)
                        backgroundSyncScheduler(context)
                    }
                }
            }
        }
        scheduleDrainIfNeeded(shouldSchedule)
    }

    /**
     * Binds (or unbinds with `null`) the Rust [NativeClientBridge] so `ProcessLifecycleOwner`
     * stop/start/pause/resume and `ComponentCallbacks2` trim transitions route directly through
     * Rust `NativeClientHandle` quiesce/resume/trimMemory (`RS-5`).
     */
    fun bindNativeClientBridge(bridge: NativeClientBridge?): Boolean {
        val shouldSchedule = synchronized(lock) {
            if (boundBridge?.bridge === bridge) return false
            if (bridge == null) {
                boundBridge = null
                syncBridgeOwnershipLocked()
                return true
            }
            val assignedToken = nextRegistrationToken++
            boundBridge = BoundBridge(bridge, assignedToken)
            syncBridgeOwnershipLocked()
            val catchUpState = state
            val capturedEpoch = stateEpoch
            when (catchUpState) {
                ProcessAppState.ACTIVE -> false
                ProcessAppState.INACTIVE -> enqueueOnLock {
                    val shouldRun = synchronized(lock) {
                        isBridgeBoundAtEpoch(bridge, assignedToken, capturedEpoch) &&
                            lastBridgeResignedAtEpoch != (bridge to capturedEpoch)
                    }
                    if (shouldRun && guarded("rust.catchUp.willResignActive") { bridge.willResignActive(clockMs()) }) {
                        synchronized(lock) { lastBridgeResignedAtEpoch = bridge to capturedEpoch }
                    }
                }

                ProcessAppState.BACKGROUND -> enqueueOnLock {
                    val shouldRun = synchronized(lock) {
                        isBridgeBoundAtEpoch(bridge, assignedToken, capturedEpoch) &&
                            lastBridgeQuiescedAtEpoch != (bridge to capturedEpoch)
                    }
                    if (shouldRun && guarded("rust.catchUp.didEnterBackground") { bridge.quiesceAndClose(quiesceDeadlineMs, clockMs()) }) {
                        synchronized(lock) { lastBridgeQuiescedAtEpoch = bridge to capturedEpoch }
                    }
                }
            }
        }
        scheduleDrainIfNeeded(shouldSchedule)
        return true
    }

    /**
     * Registers [participant] and schedules an executor catch-up transition to [currentState]
     * strictly ordered under [lock] with lifecycle transitions, while running callbacks outside
     * [lock] on [executor] so no blocking SQLite/IO runs on the caller thread or under monitor lock
     * and an out-of-order background catch-up can never quiesce an active foreground app.
     */
    fun registerLifecycleParticipant(participant: GoatLifecycleParticipant): Boolean {
        val shouldSchedule = synchronized(lock) {
            if (lifecycleParticipants.any { it.participant === participant }) return false
            val assignedToken = nextRegistrationToken++
            lifecycleParticipants.add(RegisteredLifecycle(participant, assignedToken))
            syncBridgeOwnershipLocked()
            val catchUpState = state
            val capturedEpoch = stateEpoch
            when (catchUpState) {
                ProcessAppState.ACTIVE -> false
                ProcessAppState.INACTIVE -> enqueueOnLock {
                    val bridgeParticipant = participant as? GoatBridgeLifecycleParticipant
                    val ownedByDriverBefore = synchronized(lock) {
                        bridgeParticipant != null && boundBridge?.bridge === bridgeParticipant.nativeClientBridge
                    }
                    if (isLifecycleRegistrationActiveAtEpoch(participant, assignedToken, capturedEpoch)) {
                        if (guarded("catchUp.willResignActive") { participant.willResignActive() } &&
                            bridgeParticipant != null && !ownedByDriverBefore
                        ) {
                            synchronized(lock) { lastBridgeResignedAtEpoch = bridgeParticipant.nativeClientBridge to capturedEpoch }
                        }
                    }
                }

                ProcessAppState.BACKGROUND -> enqueueOnLock {
                    val bridgeParticipant = participant as? GoatBridgeLifecycleParticipant
                    val ownedByDriverBefore = synchronized(lock) {
                        bridgeParticipant != null && boundBridge?.bridge === bridgeParticipant.nativeClientBridge
                    }
                    if (isLifecycleRegistrationActiveAtEpoch(participant, assignedToken, capturedEpoch)) {
                        if (guarded("catchUp.didEnterBackground") { participant.didEnterBackground() } &&
                            bridgeParticipant != null && !ownedByDriverBefore
                        ) {
                            synchronized(lock) { lastBridgeQuiescedAtEpoch = bridgeParticipant.nativeClientBridge to capturedEpoch }
                        }
                    }
                }
            }
        }
        scheduleDrainIfNeeded(shouldSchedule)
        return true
    }

    fun unregisterLifecycleParticipant(participant: GoatLifecycleParticipant): Boolean =
        synchronized(lock) {
            val removed = lifecycleParticipants.removeAll { it.participant === participant }
            if (removed && participant is GoatBridgeLifecycleParticipant) {
                participant.setBridgeLifecycleOwnedByDriver(false)
            }
            removed
        }

    fun registerMemoryParticipant(participant: GoatMemoryTrimParticipant): Boolean =
        synchronized(lock) {
            if (memoryParticipants.any { it.participant === participant }) return@synchronized false
            val assignedToken = nextRegistrationToken++
            memoryParticipants.add(RegisteredMemory(participant, assignedToken))
            syncBridgeOwnershipLocked()
            true
        }

    fun unregisterMemoryParticipant(participant: GoatMemoryTrimParticipant): Boolean =
        synchronized(lock) {
            val removed = memoryParticipants.removeAll { it.participant === participant }
            if (removed && participant is GoatBridgeLifecycleParticipant) {
                participant.setBridgeMemoryOwnedByDriver(false)
            }
            removed
        }

    /** Must be called only while holding [lock]. */
    private fun syncBridgeOwnershipLocked() {
        val activeBridge = boundBridge?.bridge
        for (entry in lifecycleParticipants) {
            val bp = entry.participant as? GoatBridgeLifecycleParticipant ?: continue
            bp.setBridgeLifecycleOwnedByDriver(activeBridge != null && bp.nativeClientBridge === activeBridge)
        }
        for (entry in memoryParticipants) {
            val bp = entry.participant as? GoatBridgeLifecycleParticipant ?: continue
            bp.setBridgeMemoryOwnedByDriver(activeBridge != null && bp.nativeClientBridge === activeBridge)
        }
    }

    // DefaultLifecycleObserver (ProcessLifecycleOwner)

    override fun onStart(owner: LifecycleOwner) {
        dispatchLifecycle(
            what = "willEnterForeground",
            nextState = { ProcessAppState.INACTIVE },
            invokeBridge = { it.resumeWrites(clockMs()) },
        ) { it.willEnterForeground() }
    }

    override fun onResume(owner: LifecycleOwner) {
        dispatchLifecycle(
            what = "didBecomeActive",
            nextState = { ProcessAppState.ACTIVE },
            invokeBridge = { it.resumeWrites(clockMs()) },
        ) { it.didBecomeActive() }
    }

    override fun onPause(owner: LifecycleOwner) {
        // Split-Screen / DeX triggers ON_PAUSE while the UI remains visible: transition to INACTIVE
        // without triggering SQLite WAL close (which belongs strictly to ON_STOP). Skip if already
        // BACKGROUND so a stray ON_PAUSE never reverts Rust Supervisor from Background to Resigning.
        dispatchLifecycle(
            what = "willResignActive",
            nextState = { current ->
                if (current == ProcessAppState.ACTIVE) ProcessAppState.INACTIVE else current
            },
            skipWhen = { current -> current == ProcessAppState.BACKGROUND },
            bridgeFirst = false,
            invokeBridge = { it.willResignActive(clockMs()) },
        ) { it.willResignActive() }
    }

    override fun onStop(owner: LifecycleOwner) {
        // Genuine process backgrounding: skip if already BACKGROUND so duplicate ON_STOP never
        // double-quiesces Rust SQLite handles. Notify participants first so they update surface
        // state, then flush SQLite WAL and close handles cleanly once via Rust, and ensure
        // bounded periodic background sync is scheduled (`U-P0-14`).
        dispatchLifecycle(
            what = "didEnterBackground",
            nextState = { ProcessAppState.BACKGROUND },
            skipWhen = { current -> current == ProcessAppState.BACKGROUND },
            bridgeFirst = false,
            invokeBridge = { it.quiesceAndClose(quiesceDeadlineMs, clockMs()) },
        ) { it.didEnterBackground() }
        val shouldScheduleSync = synchronized(lock) {
            val context = attachedContext ?: return@synchronized false
            enqueueBackgroundSyncIfDueLocked(context, force = false)
        }
        scheduleDrainIfNeeded(shouldScheduleSync)
    }

    /** Schedules bounded periodic background sync off the main thread when cooldown has elapsed. */
    fun ensureBackgroundSyncScheduled(force: Boolean = false): Boolean {
        val shouldSchedule = synchronized(lock) {
            val context = attachedContext ?: return false
            enqueueBackgroundSyncIfDueLocked(context, force = force)
        }
        scheduleDrainIfNeeded(shouldSchedule)
        return true
    }

    /** Drains queued lifecycle executor tasks in unit tests so background threads never race assertions. */
    internal fun awaitIdleForTests(timeoutMs: Long = 2_000L): Boolean {
        val latch = CountDownLatch(1)
        return runCatching {
            executor.execute { latch.countDown() }
            latch.await(timeoutMs, TimeUnit.MILLISECONDS)
        }.getOrDefault(false)
    }

    /** Must be called only while holding [lock]. */
    private fun enqueueBackgroundSyncIfDueLocked(context: Context, force: Boolean): Boolean {
        val now = clockMs()
        if (!force &&
            lastBackgroundSyncScheduledAtMs != Long.MIN_VALUE &&
            (now - lastBackgroundSyncScheduledAtMs) < backgroundSyncCooldownMs
        ) {
            return false
        }
        lastBackgroundSyncScheduledAtMs = now
        return enqueueOnLock {
            val stillAttached = synchronized(lock) { attachedContext === context }
            if (stillAttached) {
                guarded("scheduleBackgroundSync") { backgroundSyncScheduler(context) }
            }
        }
    }

    // ComponentCallbacks2

    override fun onTrimMemory(level: Int) {
        if (level == ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN) {
            dispatchMemoryTrim(
                what = "onUiHidden",
                keepActiveSurface = true,
            ) { it.onUiHidden() }
            return
        }

        val severity = classifyMemoryPressure(level) ?: return
        dispatchMemoryTrim(
            what = "onTrimMemory($level)",
            keepActiveSurface = severity != MemoryPressureLevel.CRITICAL,
        ) { it.onTrimMemory(level, severity) }
    }

    @Deprecated("Deprecated in Android API 34; retained for minSdk 24 compatibility.")
    override fun onLowMemory() {
        dispatchMemoryTrim(
            what = "onLowMemory",
            keepActiveSurface = false,
        ) {
            it.onTrimMemory(
                ComponentCallbacks2.TRIM_MEMORY_COMPLETE,
                MemoryPressureLevel.CRITICAL,
            )
        }
    }

    /** Reaches the whole process, also with no activity, for example while a notification is written. */
    override fun onConfigurationChanged(newConfig: Configuration) {
        synchronized(lock) { attachedContext }?.let { MainActivity.applyLegacyLocaleDefault(it) }
    }

    private fun dispatchMemoryTrim(
        what: String,
        keepActiveSurface: Boolean,
        invoke: (GoatMemoryTrimParticipant) -> Unit,
    ) {
        val shouldSchedule = synchronized(lock) {
            val snapshot = memoryParticipants.toList()
            val bridgeSnapshot = boundBridge
            if (snapshot.isEmpty() && bridgeSnapshot == null) {
                false
            } else {
                enqueueOnLock {
                    if (bridgeSnapshot != null && isBridgeBound(bridgeSnapshot.bridge, bridgeSnapshot.token)) {
                        guarded("rust.$what") { bridgeSnapshot.bridge.trimMemory(keepActiveSurface) }
                    }
                    snapshot.forEach { entry ->
                        if (isMemoryRegistrationActive(entry.participant, entry.token)) {
                            guarded(what) { invoke(entry.participant) }
                        }
                    }
                }
            }
        }
        scheduleDrainIfNeeded(shouldSchedule)
    }

    private fun isBridgeBound(bridge: NativeClientBridge, token: Long): Boolean =
        synchronized(lock) { boundBridge?.let { it.bridge === bridge && it.token == token } == true }

    private fun isBridgeBoundAtEpoch(
        bridge: NativeClientBridge,
        token: Long,
        expectedEpoch: Long,
    ): Boolean = synchronized(lock) {
        stateEpoch == expectedEpoch && boundBridge?.let { it.bridge === bridge && it.token == token } == true
    }

    private fun isLifecycleRegistrationActive(
        participant: GoatLifecycleParticipant,
        token: Long,
    ): Boolean = synchronized(lock) {
        lifecycleParticipants.any { it.participant === participant && it.token == token }
    }

    private fun isLifecycleRegistrationActiveAtEpoch(
        participant: GoatLifecycleParticipant,
        token: Long,
        expectedEpoch: Long,
    ): Boolean = synchronized(lock) {
        stateEpoch == expectedEpoch &&
            lifecycleParticipants.any { it.participant === participant && it.token == token }
    }

    private fun isBackgroundTransitionSupersededByForeground(capturedEpoch: Long): Boolean =
        synchronized(lock) {
            stateEpoch != capturedEpoch && state != ProcessAppState.BACKGROUND
        }

    /** Must be called only while holding [lock]. */
    private fun enqueueOnLock(task: () -> Unit): Boolean {
        pendingDispatches.addLast(task)
        if (!drainScheduled) {
            drainScheduled = true
            return true
        }
        return false
    }

    private fun scheduleDrainIfNeeded(shouldSchedule: Boolean) {
        if (!shouldSchedule) return
        try {
            executor.execute(::drainPendingDispatches)
        } catch (error: Throwable) {
            synchronized(lock) { drainScheduled = false }
            errorReporter("executor.execute", error)
        }
    }

    private fun drainPendingDispatches() {
        var finishedCleanly = false
        try {
            while (true) {
                val next = synchronized(lock) {
                    if (pendingDispatches.isEmpty()) {
                        drainScheduled = false
                        finishedCleanly = true
                        return
                    }
                    pendingDispatches.removeFirst()
                }
                guarded("drainPendingDispatches", next)
            }
        } finally {
            if (!finishedCleanly) {
                val shouldReschedule = synchronized(lock) {
                    drainScheduled = false
                    if (pendingDispatches.isNotEmpty()) {
                        drainScheduled = true
                        true
                    } else {
                        false
                    }
                }
                scheduleDrainIfNeeded(shouldReschedule)
            }
        }
    }

    private fun isMemoryRegistrationActive(
        participant: GoatMemoryTrimParticipant,
        token: Long,
    ): Boolean = synchronized(lock) {
        memoryParticipants.any { it.participant === participant && it.token == token }
    }

    private fun dispatchLifecycle(
        what: String,
        nextState: (ProcessAppState) -> ProcessAppState,
        skipWhen: (ProcessAppState) -> Boolean = { false },
        bridgeFirst: Boolean = true,
        invokeBridge: (NativeClientBridge) -> Unit,
        invoke: (GoatLifecycleParticipant) -> Unit,
    ) {
        val shouldSchedule = synchronized(lock) {
            if (skipWhen(state)) return@synchronized false
            state = nextState(state)
            stateEpoch++
            val capturedEpoch = stateEpoch
            val capturedState = state
            val snapshot = lifecycleParticipants.toList()
            val bridgeSnapshot = boundBridge
            if (snapshot.isEmpty() && bridgeSnapshot == null) {
                false
            } else {
                enqueueOnLock {
                    if (capturedState == ProcessAppState.BACKGROUND &&
                        isBackgroundTransitionSupersededByForeground(capturedEpoch)
                    ) {
                        return@enqueueOnLock
                    }
                    val runBridge = {
                        if (bridgeSnapshot != null && isBridgeBound(bridgeSnapshot.bridge, bridgeSnapshot.token)) {
                            guarded("rust.$what") { invokeBridge(bridgeSnapshot.bridge) }
                        }
                    }
                    val runParticipants = {
                        snapshot.forEach { entry ->
                            if (isLifecycleRegistrationActive(entry.participant, entry.token)) {
                                guarded(what) { invoke(entry.participant) }
                            }
                        }
                    }
                    if (bridgeFirst) {
                        runBridge()
                        runParticipants()
                    } else {
                        runParticipants()
                        runBridge()
                    }
                }
            }
        }
        scheduleDrainIfNeeded(shouldSchedule)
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
        const val DEFAULT_QUIESCE_DEADLINE_MS: Long = 20L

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
