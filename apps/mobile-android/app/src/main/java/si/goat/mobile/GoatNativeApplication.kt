package si.goat.mobile

import android.app.Application
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PenChannel
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.cutover.AndroidEncryptedSecretStore
import si.goat.mobile.cutover.LegacyExpoSecureStoreMigrator
import si.goat.mobile.cutover.MigrationReport
import si.goat.mobile.cutover.SecureSecretStore
import si.goat.mobile.lifecycle.GoatAndroidLifecycleDriver

class GoatNativeApplication : Application() {
    val lifecycleDriver: GoatAndroidLifecycleDriver = GoatAndroidLifecycleDriver()

    val coreClient: GoatCoreClient by lazy {
        UnboundGoatCoreClient(
            penChannel = PenChannel.fromBuildConfig(),
        )
    }

    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val _cutoverMigrationReport = MutableStateFlow<MigrationReport?>(null)
    val cutoverMigrationReport: StateFlow<MigrationReport?> = _cutoverMigrationReport.asStateFlow()

    override fun onCreate() {
        super.onCreate()
        lifecycleDriver.attach(this)
        scheduleLegacySecureStoreMigration()
    }

    /**
     * Runs one-time idempotent cutover migration from `expo-secure-store` (`SecureStore.xml`) into
     * `EncryptedSharedPreferences` off the main thread whenever legacy entries exist on disk.
     */
    internal fun scheduleLegacySecureStoreMigration(
        secretStoreFactory: () -> SecureSecretStore = { AndroidEncryptedSecretStore.open(this) },
    ) {
        val legacyPrefs = getSharedPreferences(
            LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME,
            MODE_PRIVATE,
        )
        if (legacyPrefs.all.isEmpty()) return

        appScope.launch {
            runCatching {
                val targetStore = secretStoreFactory()
                val migrator = LegacyExpoSecureStoreMigrator(
                    legacyPrefs = legacyPrefs,
                    targetStore = targetStore,
                )
                _cutoverMigrationReport.value = migrator.migrateIfNeeded()
            }
        }
    }
}
