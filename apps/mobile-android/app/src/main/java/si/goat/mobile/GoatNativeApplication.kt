package si.goat.mobile

import android.app.Application
import android.net.ConnectivityManager
import android.net.Network
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import si.goat.mobile.core.CutoverGatedGoatCoreClient
import si.goat.mobile.core.FfiBoundaryMetricsSnapshot
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.GoatCoreLog
import si.goat.mobile.core.LiveGoatCoreClient
import si.goat.mobile.core.NativeClientBridge
import si.goat.mobile.core.PenChannel
import si.goat.mobile.core.SharedPreferencesAppPreferencesStore
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.core.UniFFINativeClientBridge
import si.goat.mobile.cutover.AndroidEncryptedSecretStore
import si.goat.mobile.cutover.AndroidKeyStoreLookup
import si.goat.mobile.cutover.CutoverHydrationResult
import si.goat.mobile.cutover.CutoverMachineHydrator
import si.goat.mobile.cutover.CutoverPairedMachineStore
import si.goat.mobile.cutover.KeyStoreLookup
import si.goat.mobile.cutover.LegacyExpoSecureStoreMigrator
import si.goat.mobile.cutover.LocalCatalogMetadataProvider
import si.goat.mobile.cutover.MigrationReport
import si.goat.mobile.cutover.SQLiteCatalogMetadataProvider
import si.goat.mobile.cutover.SecureSecretStore
import si.goat.mobile.lifecycle.GoatAndroidLifecycleDriver
import java.io.File
import java.util.concurrent.CompletableFuture
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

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

    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val migrationRunning = AtomicBoolean(false)
    private val liveClientInitFuture = AtomicReference<CompletableFuture<LiveGoatCoreClient?>?>(null)
    private val preferencesStore: SharedPreferencesAppPreferencesStore by lazy {
        SharedPreferencesAppPreferencesStore(this)
    }

    @Volatile
    private var liveCoreClient: LiveGoatCoreClient? = null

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
        if (UniFFINativeClientBridge.isAvailable()) {
            CutoverGatedGoatCoreClient(
                penChannel = channel,
                cutoverState = cutoverMigrationState,
                underlyingProvider = { resolveOrOpenLiveCoreClient() ?: fallbackUnboundClient },
                scope = appScope,
                preferencesStore = preferencesStore,
            )
        } else {
            val diag = UniFFINativeClientBridge.availabilityDiagnostic()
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
        lifecycleDriver.attach(this)
        registerNetworkRetryCallback()
        scheduleLegacySecureStoreMigration()
    }

    private fun registerNetworkRetryCallback() {
        runCatching {
            val cm = getSystemService(ConnectivityManager::class.java) ?: return
            cm.registerDefaultNetworkCallback(
                object : ConnectivityManager.NetworkCallback() {
                    override fun onAvailable(network: Network) {
                        liveCoreClient?.onNetworkAvailable()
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
        )
    }

    internal fun scheduleLegacySecureStoreMigration(
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
        secretStoreFactory: () -> SecureSecretStore = { AndroidEncryptedSecretStore.open(this) },
        keyStoreLookup: KeyStoreLookup = AndroidKeyStoreLookup(),
        localCatalogMetadataProvider: LocalCatalogMetadataProvider = SQLiteCatalogMetadataProvider.forContext(this),
    ) {
        if (!migrationRunning.compareAndSet(false, true)) return
        _cutoverHydrationResult.value = null
        _cutoverMigrationState.value = CutoverMigrationState.Running

        appScope.launch(dispatcher) {
            try {
                // All SharedPreferences, SQLite, and KeyStore disk IO runs strictly off the main thread.
                val legacyPrefs = getSharedPreferences(
                    LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME,
                    MODE_PRIVATE,
                )
                val hasLegacyCatalogMetadata =
                    localCatalogMetadataProvider.readCatalogMetadataEnvelopeJson() != null
                if (legacyPrefs.all.isEmpty() && !hasLegacyCatalogMetadata) {
                    _cutoverMigrationState.value = CutoverMigrationState.NoLegacyData
                    warmLiveCoreClientOffMainThread()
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
                    _cutoverHydrationResult.value = hydration
                    _cutoverMigrationState.value = completed
                } else {
                    _cutoverMigrationState.value = CutoverMigrationState.Incomplete(
                        report = report,
                        retryable = true,
                    )
                }
                if (report.isCleanSuccess) {
                    warmLiveCoreClientOffMainThread()
                }
            } catch (error: Throwable) {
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

    private fun warmLiveCoreClientOffMainThread() {
        if (!UniFFINativeClientBridge.isAvailable()) return
        appScope.launch(Dispatchers.IO) {
            resolveOrOpenLiveCoreClient()
        }
    }

    /**
     * Lock-free single-flight initializer for [LiveGoatCoreClient]: never holds a JVM monitor
     * across slow JNA `.so` load, SQLite open, or Android Keystore I/O.
     */
    private fun resolveOrOpenLiveCoreClient(): LiveGoatCoreClient? {
        liveCoreClient?.let { return it }
        val channel = PenChannel.fromBuildConfig()
        if (!UniFFINativeClientBridge.isAvailable()) {
            val diag = UniFFINativeClientBridge.availabilityDiagnostic()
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
            // Uses `no_backup/goat-conversation-cache` matching `backup_rules.xml` & RN cutover.
            val cacheDir = File(noBackupFilesDir, CONVERSATION_CACHE_DIR_NAME).apply { mkdirs() }
            val conversationsDbPath = File(cacheDir, "conversations.sqlite").absolutePath
            val shellStorePath = File(cacheDir, "shell-store.sqlite").absolutePath
            val bridge = UniFFINativeClientBridge.open(
                conversationsDbPath = conversationsDbPath,
                shellStorePath = shellStorePath,
                penChannel = channel,
            )
            val secretStoreStatus = "encrypted"
            val secretStore = try {
                AndroidEncryptedSecretStore.open(this)
            } catch (storeErr: Throwable) {
                if (storeErr is kotlinx.coroutines.CancellationException) throw storeErr
                throw si.goat.mobile.core.HostStorageFailure()
            }
            val client = LiveGoatCoreClient(
                missingKeyText = { getString(R.string.host_pair_again, it) },
                applicationContext = this,
                penChannel = channel,
                bridge = bridge,
                alertContext = this,
                secretStore = secretStore,
                ioDispatcher = Dispatchers.IO,
                preferencesStore = preferencesStore,
            )
            lifecycleDriver.registerLifecycleParticipant(client)
            lifecycleDriver.registerMemoryParticipant(client)
            liveCoreClient = client
            val status = "Active core client: LiveGoatCoreClient (penChannel=${channel.wireName}, secretStore=$secretStoreStatus)"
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
            null
        }
        created.complete(result)
        return result
    }

    companion object {
        const val CONVERSATION_CACHE_DIR_NAME: String = "goat-conversation-cache"
    }
}
