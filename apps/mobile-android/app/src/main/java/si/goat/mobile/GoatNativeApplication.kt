package si.goat.mobile

import android.app.Application
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PenChannel
import si.goat.mobile.core.SharedPreferencesAppPreferencesStore
import si.goat.mobile.core.UnboundGoatCoreClient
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
import java.util.concurrent.atomic.AtomicBoolean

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

    val coreClient: GoatCoreClient by lazy {
        UnboundGoatCoreClient(
            penChannel = PenChannel.fromBuildConfig(),
            preferencesStore = SharedPreferencesAppPreferencesStore(this),
        )
    }

    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val migrationRunning = AtomicBoolean(false)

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
        scheduleLegacySecureStoreMigration()
    }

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
}
