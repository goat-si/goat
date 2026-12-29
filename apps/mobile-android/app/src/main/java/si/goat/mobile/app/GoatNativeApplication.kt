package si.goat.mobile.app

import android.app.Application
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Build
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.ffi.DirectNativeClientListenersUniFfi
import si.goat.mobile.core.ffi.DirectNativeClientUniFfi
import si.goat.mobile.core.ffi.FfiBoundaryMetricsSnapshot
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.persistence.HotShellColdStartCoordinator
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.storage.SharedPreferencesAppPreferencesStore
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.storage.AndroidEncryptedSecretStore
import si.goat.mobile.core.storage.AndroidKeyStoreLookup
import si.goat.mobile.core.storage.CutoverHydrationResult
import si.goat.mobile.core.storage.CutoverMachineHydrator
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.CutoverSentinelState
import si.goat.mobile.core.storage.KeyStoreLookup
import si.goat.mobile.core.storage.LegacyExpoSecureStoreMigrator
import si.goat.mobile.core.storage.LocalCatalogMetadataProvider
import si.goat.mobile.core.storage.MigrationReport
import si.goat.mobile.core.storage.SQLiteCatalogMetadataProvider
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import java.io.File
import java.util.concurrent.CompletableFuture
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import si.goat.mobile.BuildConfig
import si.goat.mobile.R
import si.goat.mobile.crash.CrashCaptureManager
import si.goat.mobile.core.transport.retireOldPenTunnels

/**
 * Explicit, sanitized startup migration outcome observed by core startup (`M1-A` / `M1-INT`)
 * and diagnostics so cutover failures are never silently conflated with "no legacy data".
 */
sealed interface CutoverMigrationState {
    /** True ONLY after cutover has cleanly completed or confirmed there is no legacy RN data. */
    val allowsClientStartup: Boolean
        get() = this is NoLegacyData || this is Completed

    data object Pending : CutoverMigrationState

    data object Running : CutoverMigrationState

    data object NoLegacyData : CutoverMigrationState

    data class Completed(val report: MigrationReport) : CutoverMigrationState

    /**
     * Non-throwing migration finished with one or more failed/unmigrated keys or an unpersisted
     * completion marker (`report.isCleanSuccess == false`).
     */
    data class Incomplete(
        val report: MigrationReport,
        val retryable: Boolean = true,
    ) : CutoverMigrationState

    data class Failed(
        /** Sanitized error category (never includes secret material or raw payloads). */
        val errorCategory: String,
        val retryable: Boolean = true,
    ) : CutoverMigrationState
}

class GoatNativeApplication : Application() {
    val lifecycleDriver: GoatAndroidLifecycleDriver = GoatAndroidLifecycleDriver()
    private val jvmCacheTrimParticipant = GoatJvmCacheMemoryTrimParticipant()

    internal val appScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    internal val roamingRecoveryCoordinator: PenRoamingRecoveryCoordinator by lazy {
        PenRoamingRecoveryCoordinator(
            scope = appScope,
            onNetworkAvailable = { isPathChange -> liveCoreClient?.onNetworkAvailable(isPathChange) },
        )
    }
    private val roamingLifecycleParticipant = object : GoatLifecycleParticipant {
        override fun willResignActive() = Unit
        override fun didEnterBackground() = Unit
        override fun willEnterForeground() {
            roamingRecoveryCoordinator.onForegroundResume()
        }
        override fun didBecomeActive() = Unit
    }
    private val migrationRunning = AtomicBoolean(false)
    private val liveClientInitFuture = AtomicReference<CompletableFuture<LiveGoatCoreClient?>?>(null)
    internal val preferencesStore: SharedPreferencesAppPreferencesStore by lazy {
        SharedPreferencesAppPreferencesStore(this)
    }
    internal val hotShellCoordinator: HotShellColdStartCoordinator by lazy {
        HotShellColdStartCoordinator.forContext(this)
    }

    /** Zero-SDK redacted crash capture & opt-in bounded report store (zero main-thread disk I/O). */
    val crashCaptureManager: CrashCaptureManager by lazy {
        CrashCaptureManager.forContext(
            context = this,
            appVersion = BuildConfig.VERSION_NAME,
            appBuild = BuildConfig.VERSION_CODE.toString(),
        )
    }

    @Volatile
    private var liveCoreClient: LiveGoatCoreClient? = null

    /** Optional test hook overriding live-client construction for deterministic `AND-P0-2` retry tests. */
    @Volatile
    internal var liveClientOpenerForTest: (() -> LiveGoatCoreClient)? = null

    @Volatile
    var lastCoreStartupStatus: String = "pending"
        private set

    private val fallbackUnboundClient: UnboundGoatCoreClient by lazy {
        UnboundGoatCoreClient(
            penChannel = PenChannel.fromBuildConfig(),
            preferencesStore = preferencesStore,
        )
    }

    /**
     * Active core client bound by the application.
     *
     * - When `M1-INT` UniFFI bindings (`expo.modules.goatpenrs.core.NativeClientHandle`) are linked
     *   into the APK, returns a fail-closed [CutoverGatedGoatCoreClient] that opens [LiveGoatCoreClient]
     *   strictly post-cutover off the main thread inside `noBackupFilesDir/goat-conversation-cache`.
     * - In pure JVM/Robolectric builds without `.so` / UniFFI bindings, returns [UnboundGoatCoreClient]
     *   honestly with zero fabricated data.
     */
    val coreClient: GoatCoreClient by lazy {
        val channel = PenChannel.fromBuildConfig()
        // Probes via compile-time binding flag / ClassLoader.loadClass so main-thread coreClient
        // resolution before setContent never triggers UniFFI/JNA <clinit> or synchronous .so loading.
        if (isUniFfiNativeBridgeLinked()) {
            val gated = CutoverGatedGoatCoreClient(
                penChannel = channel,
                cutoverState = cutoverMigrationState,
                underlyingProvider = { resolveOrOpenLiveCoreClient() ?: fallbackUnboundClient },
                scope = appScope,
                preferencesStore = preferencesStore,
            )
            HotShellOverlayGoatCoreClient(
                gated = gated,
                cutoverState = cutoverMigrationState,
                hotShellWorkspace = hotShellCoordinator.hotShellWorkspace,
                scope = appScope,
                dispatcher = Dispatchers.IO,
                onClearHotShell = { hotShellCoordinator.clearAsync(appScope, Dispatchers.IO) },
            )
        } else {
            val diag = uniFfiAvailabilityDiagnostic()
            val status = "Active core client: UnboundGoatCoreClient (penChannel=${channel.wireName}, reason=$diag)"
            lastCoreStartupStatus = status
            GoatCoreLog.w(status)
            fallbackUnboundClient
        }
    }

    private val _cutoverMigrationState = MutableStateFlow<CutoverMigrationState>(
        CutoverMigrationState.Pending,
    )
    val cutoverMigrationState: StateFlow<CutoverMigrationState> =
        _cutoverMigrationState.asStateFlow()

    private val _cutoverHydrationResult = MutableStateFlow<CutoverHydrationResult?>(null)
    val cutoverHydrationResult: StateFlow<CutoverHydrationResult?> =
        _cutoverHydrationResult.asStateFlow()

    /** Synchronous pre-cutover guard mirroring iOS `BootstrapCutoverGate.allowsClientStartupSync`. */
    val isCutoverAllowedSync: Boolean
        get() = _cutoverMigrationState.value.allowsClientStartup

    override fun onCreate() {
        super.onCreate()
        // Failure-isolated synchronous handler installation (in-memory only, zero main-thread disk I/O).
        runCatching { crashCaptureManager.install() }
        // Before any activity: it only starts the read, and the first composer needs the saved drafts.
        ThreadDraftStore.installDefaultPersistence(this)
        lifecycleDriver.attach(this)
        lifecycleDriver.registerMemoryParticipant(jvmCacheTrimParticipant)
        lifecycleDriver.registerLifecycleParticipant(jvmCacheTrimParticipant)
        lifecycleDriver.registerLifecycleParticipant(roamingLifecycleParticipant)
        lifecycleDriver.registerLifecycleParticipant(hotShellCoordinator.lifecycleParticipant)
        hotShellCoordinator.preloadAsync(appScope, Dispatchers.IO)
        preferencesStore.preloadAsync(appScope)
        appScope.launch(Dispatchers.IO) {
            runCatching { crashCaptureManager.collectHistoricalProcessExits() }
            PhoneAlertPoster.ensureNotificationChannels(this@GoatNativeApplication)
            UnifiedMediaCache.initCacheDir(this@GoatNativeApplication.cacheDir)
            // Warm-ups only: each screen reads its store itself when one of these could not run.
            runCatching { FleetSelectionStore.preload(this@GoatNativeApplication) }
                .onFailure { GoatCoreLog.w("FleetSelectionStore preload skipped: ${it.javaClass.simpleName}") }
            runCatching { ThreadsFilterStore.preload(this@GoatNativeApplication) }
                .onFailure { GoatCoreLog.w("ThreadsFilterStore preload skipped: ${it.javaClass.simpleName}") }
        }
        registerNetworkRetryCallback()
        scheduleLegacySecureStoreMigration()
    }

    /** Only test runtimes call this. The next test's app must not read this one's drafts. */
    override fun onTerminate() {
        ThreadDraftStore.defaultPersistence = null
        super.onTerminate()
    }

    private fun registerNetworkRetryCallback() {
        runCatching {
            val cm = getSystemService(ConnectivityManager::class.java) ?: return
            val coordinator = roamingRecoveryCoordinator
            cm.registerDefaultNetworkCallback(
                object : ConnectivityManager.NetworkCallback() {
                    override fun onAvailable(network: Network) {
                        coordinator.onAvailable(network.toString())
                    }

                    override fun onLost(network: Network) {
                        coordinator.onLost(network.toString())
                    }

                    override fun onCapabilitiesChanged(
                        network: Network,
                        networkCapabilities: NetworkCapabilities,
                    ) {
                        coordinator.onCapabilitiesChanged(
                            networkKey = network.toString(),
                            capabilitiesFingerprint = RoamingNetworkFingerprint.fromCapabilities(networkCapabilities),
                        )
                    }

                    override fun onLinkPropertiesChanged(
                        network: Network,
                        linkProperties: LinkProperties,
                    ) {
                        coordinator.onLinkPropertiesChanged(
                            networkKey = network.toString(),
                            linkFingerprint = RoamingNetworkFingerprint.fromLinkProperties(linkProperties),
                        )
                    }
                },
            )
        }
    }

    /** Exposes live lock-free Rust `FfiBoundaryMetrics` for Diagnostics (`M4-C`). */
    fun ffiMetricsSnapshot(): FfiBoundaryMetricsSnapshot =
        liveCoreClient?.ffiMetricsSnapshot() ?: FfiBoundaryMetricsSnapshot()

    /**
     * Hydrates migrated RN paired machines into [CutoverPairedMachineStore] strictly post-cutover.
     * Refuses all pre-cutover states (`Pending`, `Running`, `Incomplete`, `Failed`) with zero
     * [SecureSecretStore] or SQLite access.
     */
    fun hydrateMigratedMachinesPostCutover(
        secretStore: SecureSecretStore,
        localCatalogMetadataProvider: LocalCatalogMetadataProvider? = SQLiteCatalogMetadataProvider.forContext(this),
    ): CutoverHydrationResult {
        val state = _cutoverMigrationState.value
        val result = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState = state,
            store = CutoverPairedMachineStore(secretStore),
            localCatalogMetadataProvider = localCatalogMetadataProvider,
        )
        if (state.allowsClientStartup) {
            _cutoverHydrationResult.value = result
        }
        return result
    }

    /**
     * Suspends until startup cutover migration settles to a terminal state
     * (`NoLegacyData`, `Completed`, or `Failed`), gating future `M1-A`/`M1-INT` secret reads.
     */
    suspend fun awaitCutoverMigration(): CutoverMigrationState =
        cutoverMigrationState.first { state ->
            state !is CutoverMigrationState.Pending && state !is CutoverMigrationState.Running
        }

    /**
     * Runs one-time idempotent cutover migration from `expo-secure-store` (`SecureStore.xml`) into
     * `EncryptedSharedPreferences` strictly off the main thread, publishing an explicit sanitized
     * [CutoverMigrationState] with retry support.
     */
    fun retryLegacySecureStoreMigration(
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
        secretStoreFactory: () -> SecureSecretStore = { AndroidEncryptedSecretStore.open(this) },
        keyStoreLookup: KeyStoreLookup = AndroidKeyStoreLookup(),
        localCatalogMetadataProvider: LocalCatalogMetadataProvider = SQLiteCatalogMetadataProvider.forContext(this),
    ) {
        scheduleLegacySecureStoreMigration(
            dispatcher = dispatcher,
            secretStoreFactory = secretStoreFactory,
            keyStoreLookup = keyStoreLookup,
            localCatalogMetadataProvider = localCatalogMetadataProvider,
            bypassSentinel = true,
        )
    }

    internal fun scheduleLegacySecureStoreMigration(
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
        secretStoreFactory: () -> SecureSecretStore = { AndroidEncryptedSecretStore.open(this) },
        keyStoreLookup: KeyStoreLookup = AndroidKeyStoreLookup(),
        localCatalogMetadataProvider: LocalCatalogMetadataProvider = SQLiteCatalogMetadataProvider.forContext(this),
        bypassSentinel: Boolean = false,
    ) {
        if (!migrationRunning.compareAndSet(false, true)) return
        _cutoverHydrationResult.value = null
        _cutoverMigrationState.value = CutoverMigrationState.Running

        appScope.launch(dispatcher) {
            try {
                // Fast-path persistent cutover sentinel: avoids opening legacy SecureStore.xml,
                // SQLite catalog metadata, or Keystore/Tink during migration on subsequent cold starts.
                if (!bypassSentinel) {
                    when (LegacyExpoSecureStoreMigrator.readCutoverSentinel(this@GoatNativeApplication)) {
                        CutoverSentinelState.NO_LEGACY_DATA -> {
                            publishAllowedStateAfterLiveClientOpen(CutoverMigrationState.NoLegacyData)
                            return@launch
                        }

                        CutoverSentinelState.COMPLETED -> {
                            publishAllowedStateAfterLiveClientOpen(
                                CutoverMigrationState.Completed(
                                    MigrationReport(
                                        alreadyMigrated = true,
                                        markedComplete = true,
                                        migratedKeys = emptyList(),
                                        skippedExistingKeys = emptyList(),
                                        failures = emptyList(),
                                    ),
                                ),
                            )
                            return@launch
                        }

                        CutoverSentinelState.NONE -> Unit
                    }
                }

                // All SharedPreferences, SQLite, and KeyStore disk IO runs strictly off the main thread.
                val legacyPrefs = getSharedPreferences(
                    LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME,
                    MODE_PRIVATE,
                )
                val hasLegacyCatalogMetadata =
                    localCatalogMetadataProvider.readCatalogMetadataEnvelopeJson() != null
                if (legacyPrefs.all.isEmpty() && !hasLegacyCatalogMetadata) {
                    LegacyExpoSecureStoreMigrator.writeCutoverSentinel(
                        this@GoatNativeApplication,
                        CutoverSentinelState.NO_LEGACY_DATA,
                    )
                    publishAllowedStateAfterLiveClientOpen(CutoverMigrationState.NoLegacyData)
                    return@launch
                }

                val targetStore = secretStoreFactory()
                val migrator = LegacyExpoSecureStoreMigrator(
                    legacyPrefs = legacyPrefs,
                    targetStore = targetStore,
                    keyStore = keyStoreLookup,
                    localCatalogMetadataProvider = localCatalogMetadataProvider,
                )
                val report = migrator.migrateIfNeeded()
                if (report.isCleanSuccess) {
                    val completed = CutoverMigrationState.Completed(report)
                    val hydration = CutoverMachineHydrator.hydrateIfNeeded(
                        cutoverState = completed,
                        store = CutoverPairedMachineStore(targetStore),
                        localCatalogMetadataProvider = localCatalogMetadataProvider,
                    )
                    val hydrationFailed =
                        hydration.source == "catalog_v2_error" ||
                            hydration.source == "catalog_v2_invalid" ||
                            (hydration.machines.isNotEmpty() && !hydration.didPersist && hydration.source != "already_initialized")
                    if (!hydrationFailed) {
                        LegacyExpoSecureStoreMigrator.writeCutoverSentinel(
                            this@GoatNativeApplication,
                            CutoverSentinelState.COMPLETED,
                        )
                    } else {
                        LegacyExpoSecureStoreMigrator.clearCutoverSentinel(this@GoatNativeApplication)
                    }
                    _cutoverHydrationResult.value = hydration
                    publishAllowedStateAfterLiveClientOpen(completed)
                } else {
                    LegacyExpoSecureStoreMigrator.clearCutoverSentinel(this@GoatNativeApplication)
                    _cutoverMigrationState.value = CutoverMigrationState.Incomplete(
                        report = report,
                        retryable = true,
                    )
                }
            } catch (error: Throwable) {
                LegacyExpoSecureStoreMigrator.clearCutoverSentinel(this@GoatNativeApplication)
                val category = error::class.simpleName ?: "CutoverMigrationException"
                _cutoverMigrationState.value = CutoverMigrationState.Failed(
                    errorCategory = category,
                    retryable = true,
                )
            } finally {
                migrationRunning.set(false)
            }
        }
    }

    internal fun createCutoverGatedClientForBridge(
        bridgeFactory: () -> NativeClientBridge,
        secretStore: SecureSecretStore? = null,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    ): CutoverGatedGoatCoreClient {
        val channel = PenChannel.fromBuildConfig()
        return CutoverGatedGoatCoreClient(
            penChannel = channel,
            cutoverState = cutoverMigrationState,
            underlyingProvider = {
                val client = LiveGoatCoreClient(
                    missingKeyText = { getString(R.string.host_pair_again, it) },
                    applicationContext = this,
                    penChannel = channel,
                    bridge = bridgeFactory(),
                    alertContext = this,
                    secretStore = secretStore,
                    ioDispatcher = ioDispatcher,
                )
                lifecycleDriver.registerLifecycleParticipant(client)
                lifecycleDriver.registerMemoryParticipant(client)
                liveCoreClient = client
                client
            },
            scope = appScope,
        )
    }

    /**
     * Opens [LiveGoatCoreClient] before lifting the cutover gate when native UniFFI bindings are
     * linked so a transient startup error transitions to retryable [CutoverMigrationState.Failed]
     * instead of permanently caching [fallbackUnboundClient] (`AND-P0-2`).
     */
    private fun publishAllowedStateAfterLiveClientOpen(allowedState: CutoverMigrationState) {
        if (isUniFfiNativeBridgeLinked() || liveClientOpenerForTest != null) {
            val opened = resolveOrOpenLiveCoreClient()
            if (opened == null) {
                _cutoverMigrationState.value = CutoverMigrationState.Failed(
                    errorCategory = "CoreStartupInitFailed",
                    retryable = true,
                )
                return
            }
        }
        _cutoverMigrationState.value = allowedState
    }

    /**
     * Lock-free single-flight initializer for [LiveGoatCoreClient]: never holds a JVM monitor
     * across slow JNA `.so` load, SQLite open, or Android Keystore I/O.
     *
     * `AND-P0-2`: Clears [liveClientInitFuture] on EVERY failure so transient startup errors
     * (Keystore, SQLite busy, or native open failure) are cleanly retryable and never brick the app.
     */
    internal fun resolveOrOpenLiveCoreClient(): LiveGoatCoreClient? {
        liveCoreClient?.let { return it }
        val channel = PenChannel.fromBuildConfig()
        val testOpener = liveClientOpenerForTest
        if (testOpener == null && !isUniFfiNativeBridgeLinked()) {
            val diag = uniFfiAvailabilityDiagnostic()
            val status = "Active core client: UnboundGoatCoreClient (penChannel=${channel.wireName}, reason=$diag)"
            lastCoreStartupStatus = status
            GoatCoreLog.w(status)
            return null
        }

        val existing = liveClientInitFuture.get()
        if (existing != null) {
            return runCatching { existing.get() }.getOrNull()
        }
        val created = CompletableFuture<LiveGoatCoreClient?>()
        if (!liveClientInitFuture.compareAndSet(null, created)) {
            return runCatching { liveClientInitFuture.get()?.get() }.getOrNull()
        }

        val result = try {
            val client = if (testOpener != null) {
                testOpener()
            } else {
                // Uses `no_backup/goat-conversation-cache` matching `backup_rules.xml` & RN cutover.
                val cacheDir = File(noBackupFilesDir, CONVERSATION_CACHE_DIR_NAME).apply { mkdirs() }
                val conversationsDbPath = File(cacheDir, "conversations.sqlite").absolutePath
                val shellStorePath = File(cacheDir, "shell-store.sqlite").absolutePath
                val bridge = UniFFINativeClientBridge.open(
                    conversationsDbPath = conversationsDbPath,
                    shellStorePath = shellStorePath,
                    penChannel = channel,
                )
                val secretStore = try {
                    AndroidEncryptedSecretStore.open(this)
                } catch (storeErr: Throwable) {
                    if (storeErr is kotlinx.coroutines.CancellationException) throw storeErr
                    throw si.goat.mobile.core.storage.HostStorageFailure()
                }
                LiveGoatCoreClient(
                    missingKeyText = { getString(R.string.host_pair_again, it) },
                    applicationContext = this,
                    penChannel = channel,
                    bridge = bridge,
                    alertContext = this,
                    secretStore = secretStore,
                    ioDispatcher = Dispatchers.IO,
                    preferencesStore = preferencesStore,
                )
            }
            lifecycleDriver.registerLifecycleParticipant(client)
            lifecycleDriver.registerMemoryParticipant(client)
            liveCoreClient = client
            hotShellCoordinator.attachLiveClient(client, appScope, Dispatchers.IO) { (coreClient as? HotShellOverlayGoatCoreClient)?.workspaceNow() ?: coreClient.workspace }
            GoatPushMessageHandler.syncTokenForClient(this, client)
            val status = "Active core client: LiveGoatCoreClient (penChannel=${channel.wireName}, secretStore=encrypted)"
            lastCoreStartupStatus = status
            GoatCoreLog.i(status)
            client
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            created.completeExceptionally(cancelled)
            liveClientInitFuture.compareAndSet(created, null)
            throw cancelled
        } catch (error: Throwable) {
            val status = "Active core client: UnboundGoatCoreClient " +
                "(penChannel=${channel.wireName}, reason=${error::class.java.name}: ${error.message})"
            lastCoreStartupStatus = status
            GoatCoreLog.e(status, error)
            liveClientInitFuture.compareAndSet(created, null)
            null
        }
        if (result == null) {
            liveClientInitFuture.compareAndSet(created, null)
        }
        created.complete(result)
        return result
    }

    companion object {
        const val CONVERSATION_CACHE_DIR_NAME: String = "goat-conversation-cache"
        private const val UNIFFI_HANDLE_CLASS: String = "${UniFFINativeClientBridge.PKG}.NativeClientHandle"
        private const val UNIFFI_TOP_LEVEL_CLASS: String = "${UniFFINativeClientBridge.PKG}.Goat_client_coreKt"

        /**
         * Probes class presence via [ClassLoader.loadClass] (which never runs `<clinit>`), ensuring
         * UniFFI/JNA native library loading never happens on the main thread before `setContent`.
         */
        internal fun isClassLoadableWithoutInit(
            className: String,
            classLoader: ClassLoader? = GoatNativeApplication::class.java.classLoader,
        ): Boolean {
            val loader = classLoader
                ?: GoatNativeApplication::class.java.classLoader
                ?: Thread.currentThread().contextClassLoader
                ?: return false
            return runCatching { loader.loadClass(className) != null }.getOrDefault(false)
        }

        internal fun isUniFfiNativeBridgeLinked(
            classLoader: ClassLoader? = GoatNativeApplication::class.java.classLoader,
            fingerprint: String? = Build.FINGERPRINT,
        ): Boolean {
            if (fingerprint.equals("robolectric", ignoreCase = true)) return false
            if (classLoader === GoatNativeApplication::class.java.classLoader) {
                return DirectNativeClientUniFfi.IS_DIRECT_COMPILED
            }
            return isClassLoadableWithoutInit(UNIFFI_HANDLE_CLASS, classLoader) &&
                isClassLoadableWithoutInit(UNIFFI_TOP_LEVEL_CLASS, classLoader)
        }

        internal fun uniFfiAvailabilityDiagnostic(
            classLoader: ClassLoader? = GoatNativeApplication::class.java.classLoader,
            fingerprint: String? = Build.FINGERPRINT,
        ): String {
            if (fingerprint.equals("robolectric", ignoreCase = true)) {
                return "robolectric_jvm_fingerprint"
            }
            if (classLoader === GoatNativeApplication::class.java.classLoader) {
                return DirectNativeClientUniFfi.availabilityDiagnostic(fingerprint)
            }
            val missing = buildList {
                if (!isClassLoadableWithoutInit(UNIFFI_HANDLE_CLASS, classLoader)) add(UNIFFI_HANDLE_CLASS)
                if (!isClassLoadableWithoutInit(UNIFFI_TOP_LEVEL_CLASS, classLoader)) add(UNIFFI_TOP_LEVEL_CLASS)
            }
            return if (missing.isEmpty()) "available" else "missing_classes=${missing.joinToString(",")}"
        }
    }
}

/**
 * Extracts topology-only fingerprints from Android [NetworkCapabilities] and [LinkProperties]
 * so roaming recovery reacts to Wi-Fi/Cellular/Ethernet/VPN/Tailscale/IP/DNS transitions while
 * ignoring noisy signal-strength (RSSI) or bandwidth estimate ticks.
 */
internal object RoamingNetworkFingerprint {
    fun fromCapabilities(capabilities: NetworkCapabilities): String {
        val parts = ArrayList<String>(9)
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) parts += "wifi"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) parts += "cell"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) parts += "eth"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) parts += "vpn"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_BLUETOOTH)) parts += "bt"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) parts += "internet"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)) parts += "validated"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)) parts += "not_vpn"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)) parts += "unmetered"
        return parts.joinToString("|")
    }

    fun fromLinkProperties(linkProperties: LinkProperties): String {
        val iface = linkProperties.interfaceName.orEmpty().trim()
        val addrs = linkProperties.linkAddresses
            .mapNotNull { it.address?.hostAddress }
            .sorted()
            .joinToString(",")
        val dns = linkProperties.dnsServers
            .mapNotNull { it.hostAddress }
            .sorted()
            .joinToString(",")
        val domains = linkProperties.domains.orEmpty().trim()
        return "$iface|$addrs|dns=$dns|domains=$domains"
    }
}

/**
 * Debounced roaming recovery coordinator invoking Rust `pen_forget_paths()` and
 * [retireOldPenTunnels] off the main thread on real network topology transitions and foreground
 * resume without storming relays during rapid Wi-Fi/Cellular/VPN handover bursts.
 */
internal class PenRoamingRecoveryCoordinator(
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val debounceMs: Long = DEFAULT_DEBOUNCE_MS,
    private val onForgetPaths: () -> Boolean = { DirectCoreUtilityUniFfi.penForgetPaths() },
    private val onRetireTunnels: () -> Int? = { retireOldPenTunnels() },
    private val onNetworkAvailable: (isPathChange: Boolean) -> Unit = {},
) {
    private val lock = Any()
    private var hasObservedNetwork: Boolean = false
    private var lastNetworkKey: String? = null
    private var lastCapabilitiesFingerprint: String? = null
    private var lastLinkFingerprint: String? = null
    private var networkLostSinceLastAvailable: Boolean = false
    private var pendingJob: Job? = null
    private var pendingGeneration: Long = 0L
    private var pendingNotifyNetworkAvailable: Boolean = false

    fun onAvailable(networkKey: String) {
        val notifyInitial = synchronized(lock) {
            if (!hasObservedNetwork) {
                hasObservedNetwork = true
                lastNetworkKey = networkKey
                networkLostSinceLastAvailable = false
                true
            } else {
                val changed = networkKey != lastNetworkKey || networkLostSinceLastAvailable
                lastNetworkKey = networkKey
                networkLostSinceLastAvailable = false
                if (changed) {
                    lastCapabilitiesFingerprint = null
                    lastLinkFingerprint = null
                    scheduleRecoveryLocked(notifyNetworkAvailable = true)
                }
                false
            }
        }
        if (notifyInitial) {
            scope.launch(dispatcher) { runCatching { onNetworkAvailable(false) } }
        }
    }

    fun onLost(networkKey: String) {
        synchronized(lock) {
            if (hasObservedNetwork && (lastNetworkKey == null || lastNetworkKey == networkKey)) {
                networkLostSinceLastAvailable = true
            }
        }
    }

    fun onCapabilitiesChanged(networkKey: String, capabilitiesFingerprint: String) {
        synchronized(lock) {
            if (!hasObservedNetwork) {
                hasObservedNetwork = true
                lastNetworkKey = networkKey
                lastCapabilitiesFingerprint = capabilitiesFingerprint
                return
            }
            val networkChanged = lastNetworkKey != null && lastNetworkKey != networkKey
            if (networkChanged) {
                lastNetworkKey = networkKey
                networkLostSinceLastAvailable = false
                lastCapabilitiesFingerprint = capabilitiesFingerprint
                lastLinkFingerprint = null
                scheduleRecoveryLocked(notifyNetworkAvailable = true)
                return
            }
            val previous = lastCapabilitiesFingerprint
            if (previous == null) {
                lastCapabilitiesFingerprint = capabilitiesFingerprint
                if (pendingJob?.isActive == true && pendingNotifyNetworkAvailable) {
                    scheduleRecoveryLocked(notifyNetworkAvailable = true)
                }
                return
            }
            if (previous == capabilitiesFingerprint) return
            lastCapabilitiesFingerprint = capabilitiesFingerprint
            scheduleRecoveryLocked(notifyNetworkAvailable = true)
        }
    }

    fun onLinkPropertiesChanged(networkKey: String, linkFingerprint: String) {
        synchronized(lock) {
            if (!hasObservedNetwork) {
                hasObservedNetwork = true
                lastNetworkKey = networkKey
                lastLinkFingerprint = linkFingerprint
                return
            }
            val networkChanged = lastNetworkKey != null && lastNetworkKey != networkKey
            if (networkChanged) {
                lastNetworkKey = networkKey
                networkLostSinceLastAvailable = false
                lastLinkFingerprint = linkFingerprint
                lastCapabilitiesFingerprint = null
                scheduleRecoveryLocked(notifyNetworkAvailable = true)
                return
            }
            val previous = lastLinkFingerprint
            if (previous == null) {
                lastLinkFingerprint = linkFingerprint
                if (pendingJob?.isActive == true && pendingNotifyNetworkAvailable) {
                    scheduleRecoveryLocked(notifyNetworkAvailable = true)
                }
                return
            }
            if (previous == linkFingerprint) return
            lastLinkFingerprint = linkFingerprint
            scheduleRecoveryLocked(notifyNetworkAvailable = true)
        }
    }

    fun onForegroundResume() {
        synchronized(lock) {
            scheduleRecoveryLocked(notifyNetworkAvailable = false)
        }
    }

    private fun scheduleRecoveryLocked(notifyNetworkAvailable: Boolean) {
        pendingNotifyNetworkAvailable = pendingNotifyNetworkAvailable || notifyNetworkAvailable
        val generation = ++pendingGeneration
        pendingJob?.cancel()
        pendingJob = scope.launch(dispatcher) {
            if (debounceMs > 0L) delay(debounceMs)
            val shouldNotify = synchronized(lock) {
                if (generation != pendingGeneration) return@launch
                val notify = pendingNotifyNetworkAvailable
                pendingNotifyNetworkAvailable = false
                pendingJob = null
                notify
            }
            runCatching { onForgetPaths() }
            runCatching { onRetireTunnels() }
            if (shouldNotify) {
                runCatching { onNetworkAvailable(true) }
            }
        }
    }

    companion object {
        const val DEFAULT_DEBOUNCE_MS: Long = 350L
    }
}
