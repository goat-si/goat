package si.goat.mobile

import android.content.ComponentCallbacks2
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.SharedPreferences
import android.os.Looper
import android.util.Base64
import androidx.activity.ComponentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetPreferences
import si.goat.mobile.core.transport.FleetSelectionState
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.storage.SharedPreferencesAppPreferencesStore
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.core.storage.AndroidEncryptedSecretStore
import si.goat.mobile.core.storage.CutoverSentinelState
import si.goat.mobile.core.storage.KeyStoreLookup
import si.goat.mobile.core.storage.LegacyExpoSecureStoreMigrator
import si.goat.mobile.core.storage.LocalCatalogMetadataProvider
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.devtools.mcpapp.McpAppInlineHeightCache
import si.goat.mobile.features.richcontent.livehtml.WidgetWebViewSlotRegistration
import si.goat.mobile.features.richcontent.livehtml.mobileWidgetWebViewLru
import si.goat.mobile.features.richcontent.mermaid.MermaidParseResult
import si.goat.mobile.features.richcontent.mermaid.MermaidRenderCache
import si.goat.mobile.features.richcontent.mermaid.MermaidRenderState
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetStore
import si.goat.mobile.features.usage.widget.attachSubscriptionUsageWidgetCoordinator
import si.goat.mobile.features.usage.widget.defaultWidgetPublishDispatcher
import si.goat.mobile.app.GoatAndroidLifecycleDriver
import si.goat.mobile.app.GoatJvmCacheMemoryTrimParticipant
import si.goat.mobile.features.threads.detail.ThreadMarkdownBlockCache
import java.io.File
import java.nio.charset.StandardCharsets
import java.security.PrivateKey
import java.security.SecureRandom
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity

private object ClinitProbeObserver {
    @JvmField
    var clinitExecuted: Boolean = false
}

@Suppress("unused")
private object ClinitProbeTarget {
    init {
        ClinitProbeObserver.clinitExecuted = true
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidPerfAColdStartAndTrimTest {

    private lateinit var app: GoatNativeApplication

    @Before
    fun setUp() {
        app = ApplicationProvider.getApplicationContext()
        mobileWidgetWebViewLru.reset()
        MermaidRenderCache.clear()
        McpAppInlineHeightCache.clear()
        ThreadMarkdownBlockCache.clearForTests()
        AndroidEncryptedSecretStore.resetForTests()
        SubscriptionUsageWidgetStore.clear(app)
    }

    @After
    fun tearDown() {
        mobileWidgetWebViewLru.reset()
        MermaidRenderCache.clear()
        McpAppInlineHeightCache.clear()
        ThreadMarkdownBlockCache.clearForTests()
        AndroidEncryptedSecretStore.resetForTests()
        SubscriptionUsageWidgetStore.clear(app)
    }

    @Test
    fun uniffiProbeUsesNonInitializingClassForNameWithoutTriggeringClinit() {
        val loaded = GoatNativeApplication.isClassLoadableWithoutInit(
            "si.goat.mobile.ClinitProbeTarget",
            AndroidPerfAColdStartAndTrimTest::class.java.classLoader,
        )
        assertTrue("Class.forName(name, false, loader) must resolve existing class", loaded)
        assertFalse(
            "Class.forName(name, false, loader) must NOT run static initializer (<clinit>)",
            ClinitProbeObserver.clinitExecuted,
        )
        // Positive control: initializing Class.forName DOES run <clinit>.
        Class.forName("si.goat.mobile.ClinitProbeTarget", true, AndroidPerfAColdStartAndTrimTest::class.java.classLoader)
        assertTrue(
            "Control check: initializing Class.forName must execute <clinit>",
            ClinitProbeObserver.clinitExecuted,
        )
        assertFalse(
            "Missing class must cleanly return false without throwing",
            GoatNativeApplication.isClassLoadableWithoutInit(
                "si.goat.mobile.NonExistentUniFfiBridgeClass",
                AndroidPerfAColdStartAndTrimTest::class.java.classLoader,
            ),
        )
    }

    @Test
    fun gradleConfigDeclaresProfileInstallerSplashscreenAndComposeStabilityConfig() {
        val androidRoot = locateAndroidRoot()
        val versionsToml = File(androidRoot, "gradle/libs.versions.toml").readText()
        val appGradle = File(androidRoot, "app/build.gradle.kts").readText()

        assertTrue(
            "libs.versions.toml must declare androidx.profileinstaller",
            versionsToml.contains("androidx.profileinstaller"),
        )
        assertTrue(
            "libs.versions.toml must declare androidx.core:core-splashscreen",
            versionsToml.contains("core-splashscreen"),
        )
        assertTrue(
            "app/build.gradle.kts must implement profileinstaller",
            appGradle.contains("libs.androidx.profileinstaller"),
        )
        assertTrue(
            "app/build.gradle.kts must implement core-splashscreen",
            appGradle.contains("libs.androidx.core.splashscreen"),
        )
        assertTrue(
            "app/build.gradle.kts must configure composeCompiler stability",
            appGradle.contains("composeCompiler") && appGradle.contains("stabilityConfigurationFiles"),
        )
    }

    @Test
    fun appPreferencesStoreDefersMainThreadDiskReadAndPreservesConcurrentWrites() = runTest {
        val prefsName = "perf-a-app-prefs"
        app.getSharedPreferences(prefsName, Context.MODE_PRIVATE)
            .edit()
            .putString("theme_mode", AppThemeMode.DARK.name)
            .putString("light_theme_id", "grove")
            .commit()

        val deferredStore = SharedPreferencesAppPreferencesStore(
            context = app,
            prefsName = prefsName,
            deferMainThreadDiskRead = true,
        )

        // Frame 0 on main thread returns defaults without blocking on SharedPreferences disk read.
        assertEquals(AppPreferences(), deferredStore.load())
        assertNull(deferredStore.preferencesFlow.value)

        // Background preload hydrates preferencesFlow and subsequent load().
        val dispatcher = StandardTestDispatcher(testScheduler)
        val scope = CoroutineScope(SupervisorJob() + dispatcher)
        try {
            deferredStore.preloadAsync(scope, dispatcher)
            testScheduler.advanceUntilIdle()
            val hydrated = deferredStore.preferencesFlow.value
            assertNotNull(hydrated)
            assertEquals(AppThemeMode.DARK, hydrated?.themeMode)
            assertEquals("grove", hydrated?.lightThemeId)
            assertEquals(hydrated, deferredStore.load())
        } finally {
            scope.cancel()
        }

        // Negative case: concurrent user save before preload completes must never be overwritten.
        val raceStore = SharedPreferencesAppPreferencesStore(
            context = app,
            prefsName = prefsName,
            deferMainThreadDiskRead = true,
        )
        val raceDispatcher = StandardTestDispatcher(testScheduler)
        val raceScope = CoroutineScope(SupervisorJob() + raceDispatcher)
        try {
            raceStore.preloadAsync(raceScope, raceDispatcher)
            val userOverride = AppPreferences(themeMode = AppThemeMode.LIGHT, lightThemeId = "ocean")
            raceStore.save(userOverride)
            testScheduler.advanceUntilIdle()
            assertEquals(userOverride, raceStore.load())
            assertEquals(userOverride, raceStore.preferencesFlow.value)
        } finally {
            raceScope.cancel()
        }

        // P1-1 regression: GoatNativeApplication's preferencesStore must NOT return stale defaults
        // to one-shot clients (UnboundGoatCoreClient / CutoverGatedGoatCoreClient) or wipe other
        // persisted preferences when a single field is edited.
        val appPrefsName = "perf-a-one-shot-client-prefs"
        app.getSharedPreferences(appPrefsName, Context.MODE_PRIVATE)
            .edit()
            .putString("theme_mode", AppThemeMode.DARK.name)
            .putString("light_theme_id", "grove")
            .putString("dark_theme_id", "ember")
            .putString("notification_privacy", NotificationPrivacyMode.FULL.wireName)
            .commit()
        val storeForClient = SharedPreferencesAppPreferencesStore(context = app, prefsName = appPrefsName)
        val oneShotClient = UnboundGoatCoreClient(preferencesStore = storeForClient)
        assertEquals(AppThemeMode.DARK, oneShotClient.preferences.value.themeMode)
        assertEquals("grove", oneShotClient.preferences.value.lightThemeId)
        assertEquals("ember", oneShotClient.preferences.value.darkThemeId)
        assertEquals(NotificationPrivacyMode.FULL, oneShotClient.preferences.value.notificationPrivacy)
        oneShotClient.updateAppTheme(AppThemeMode.LIGHT)
        val reloaded = SharedPreferencesAppPreferencesStore(context = app, prefsName = appPrefsName).load()
        assertEquals(AppThemeMode.LIGHT, reloaded.themeMode)
        assertEquals("grove", reloaded.lightThemeId)
        assertEquals("ember", reloaded.darkThemeId)
        assertEquals(NotificationPrivacyMode.FULL, reloaded.notificationPrivacy)
    }

    @Test
    fun aPreloadThatFailsIsNotFatalAndTheNextReadLoadsTheSavedSettings() = runTest {
        val prefsName = "perf-a-preload-fails"
        app.getSharedPreferences(prefsName, Context.MODE_PRIVATE).edit().putString("theme_mode", AppThemeMode.DARK.name).commit()
        var failing = true
        val context = object : ContextWrapper(app) {
            override fun getApplicationContext(): Context = this
            override fun getSharedPreferences(name: String, mode: Int): SharedPreferences {
                if (failing) throw IllegalStateException("not available yet")
                return super.getSharedPreferences(name, mode)
            }
        }
        val store = SharedPreferencesAppPreferencesStore(context, prefsName)
        val uncaught = mutableListOf<Throwable>()
        val dispatcher = StandardTestDispatcher(testScheduler)
        val scope = CoroutineScope(SupervisorJob() + dispatcher + CoroutineExceptionHandler { _, error -> uncaught += error })
        try {
            store.preloadAsync(scope, dispatcher)
            testScheduler.advanceUntilIdle()
        } finally {
            scope.cancel()
        }
        assertEquals(emptyList<Throwable>(), uncaught)
        assertNull("A failed preload must not publish defaults as if they were saved", store.preferencesFlow.value)
        failing = false
        assertEquals(AppThemeMode.DARK, store.load().themeMode)
        assertEquals(AppThemeMode.DARK, store.preferencesFlow.value?.themeMode)
    }

    @Test
    fun fleetSelectionStoreDefersSharedPreferencesReadOffMainThreadAndPreservesWrites() = runTest {
        val prefs = app.getSharedPreferences("perf-a-fleet-frame0", Context.MODE_PRIVATE)
        prefs.edit()
            .putString(
                FleetSelectionStore.KEY,
                """{"selectedEnvironmentId":"env-disk","pinnedIds":["pin-1"],"recentIds":["env-disk"],"selectionRevision":3}""",
            )
            .commit()

        val countingPrefs = CountingSharedPreferences(prefs)
        val dispatcher = StandardTestDispatcher(testScheduler)
        val store = FleetSelectionStore(FleetPreferences(countingPrefs), ioDispatcher = dispatcher)

        assertEquals(
            "FleetSelectionStore must not synchronously read SharedPreferences on main thread Frame 0",
            0,
            countingPrefs.getStringCalls.get(),
        )
        assertEquals(FleetSelectionState(), store.state)

        // Advance IO dispatcher -> disk state hydrates asynchronously.
        testScheduler.advanceUntilIdle()
        assertEquals("env-disk", store.stateFlow.value.selectedMachineId)
        assertEquals(listOf("pin-1"), store.stateFlow.value.pinnedIds)
        assertEquals(3L, store.stateFlow.value.selectionRevision)

        // External SharedPreferences clear resets cached state immediately.
        prefs.edit().clear().commit()
        assertEquals(FleetSelectionState(), store.stateFlow.value)

        // Negative case: user mutation before hydration completes wins over stale disk state.
        val racePrefs = app.getSharedPreferences("perf-a-fleet-race", Context.MODE_PRIVATE)
        racePrefs.edit()
            .putString(FleetSelectionStore.KEY, """{"selectedEnvironmentId":"stale-disk"}""")
            .commit()
        val raceDispatcher = StandardTestDispatcher(testScheduler)
        val raceStore = FleetSelectionStore(FleetPreferences(racePrefs), ioDispatcher = raceDispatcher)
        raceStore.select("fresh-user-choice")
        testScheduler.advanceUntilIdle()
        assertEquals("fresh-user-choice", raceStore.stateFlow.value.selectedMachineId)

        // P2-1 regression: external KEY edit while hydration is in flight invalidates stale hydration.
        val extPrefs = app.getSharedPreferences("perf-a-fleet-ext-race", Context.MODE_PRIVATE)
        extPrefs.edit()
            .putString(FleetSelectionStore.KEY, """{"selectedEnvironmentId":"old-disk"}""")
            .commit()
        val extDispatcher = StandardTestDispatcher(testScheduler)
        val extStore = FleetSelectionStore(FleetPreferences(extPrefs), ioDispatcher = extDispatcher)
        extPrefs.edit()
            .putString(FleetSelectionStore.KEY, """{"selectedEnvironmentId":"external-write"}""")
            .commit()
        testScheduler.advanceUntilIdle()
        assertEquals(
            "Stale in-flight hydration must not clobber after external KEY update",
            FleetSelectionState(),
            extStore.stateFlow.value,
        )
        // Subsequent store creation re-hydrates the new external value cleanly.
        val extReloaded = FleetSelectionStore(FleetPreferences(extPrefs), ioDispatcher = extDispatcher)
        testScheduler.advanceUntilIdle()
        assertEquals("external-write", extReloaded.stateFlow.value.selectedMachineId)
    }

    @Test
    fun threadsFilterStoreDefersSharedPreferencesReadOffMainThreadAndPreservesWrites() = runTest {
        val prefs = app.getSharedPreferences("perf-a-threads-frame0", Context.MODE_PRIVATE)
        prefs.edit()
            .putString(ThreadsFilterStore.KEY, """{"projectKey":"goat-proj"}""")
            .putString(
                ThreadsFilterStore.SHELVES_KEY,
                """{"workingShelfEnabled":true,"workingShelfExpanded":true,"snoozedShelfExpanded":false,"settledShelfExpanded":false,"launchGroupsExpanded":{}}""",
            )
            .commit()

        val countingPrefs = CountingSharedPreferences(prefs)
        val dispatcher = StandardTestDispatcher(testScheduler)
        val store = ThreadsFilterStore(FleetPreferences(countingPrefs), ioDispatcher = dispatcher)

        assertEquals(
            "ThreadsFilterStore must not synchronously read SharedPreferences on main thread Frame 0",
            0,
            countingPrefs.getStringCalls.get(),
        )
        assertNull(store.selectedProjectKey)
        assertFalse(store.shelfPreferences.preferencesLoaded)

        // Advance IO dispatcher -> disk filter & shelf state hydrate asynchronously.
        testScheduler.advanceUntilIdle()
        assertEquals("goat-proj", store.selectedProjectKey)
        assertTrue(store.shelfPreferences.preferencesLoaded)
        assertTrue(store.shelfPreferences.workingShelfExpanded)

        // Negative case: user project selection before hydration finishes is not clobbered
        // either on the active instance or in preloadedSnapshots read by subsequent instances.
        val racePrefs = app.getSharedPreferences("perf-a-threads-race", Context.MODE_PRIVATE)
        racePrefs.edit()
            .putString(ThreadsFilterStore.KEY, """{"projectKey":"stale-proj"}""")
            .putString(
                ThreadsFilterStore.SHELVES_KEY,
                """{"workingShelfEnabled":true,"workingShelfExpanded":true,"snoozedShelfExpanded":false,"settledShelfExpanded":false,"launchGroupsExpanded":{}}""",
            )
            .commit()
        val raceDispatcher = StandardTestDispatcher(testScheduler)
        val raceStore = ThreadsFilterStore(FleetPreferences(racePrefs), ioDispatcher = raceDispatcher)
        raceStore.selectProject("user-proj")
        testScheduler.advanceUntilIdle()
        assertEquals("user-proj", raceStore.selectedProjectKey)
        assertTrue(raceStore.shelfPreferences.preferencesLoaded)
        assertTrue(raceStore.shelfPreferences.workingShelfExpanded)

        // Subsequent store instance reading from preloadedSnapshots must see post-merge state.
        val reloadedStore = ThreadsFilterStore(FleetPreferences(racePrefs))
        assertEquals("user-proj", reloadedStore.selectedProjectKey)
        assertTrue(reloadedStore.shelfPreferences.workingShelfExpanded)

        // Edge case: explicit selectProject(null) ("All projects") while unhydrated must
        // supersede in-flight hydration and remain null after IO completes.
        val clearPrefs = app.getSharedPreferences("perf-a-threads-clear-race", Context.MODE_PRIVATE)
        clearPrefs.edit()
            .putString(ThreadsFilterStore.KEY, """{"projectKey":"stale-disk-proj"}""")
            .commit()
        val clearDispatcher = StandardTestDispatcher(testScheduler)
        val clearStore = ThreadsFilterStore(FleetPreferences(clearPrefs), ioDispatcher = clearDispatcher)
        clearStore.selectProject(null)
        testScheduler.advanceUntilIdle()
        assertNull("Explicit selectProject(null) before hydration must not be overwritten", clearStore.selectedProjectKey)
        assertNull(ThreadsFilterStore(FleetPreferences(clearPrefs)).selectedProjectKey)
    }

    @Test
    fun subscriptionUsageWidgetCoordinatorPublishesOffMainThread() {
        assertEquals(
            "Real Android fingerprint must route widget publishing to Dispatchers.IO",
            Dispatchers.IO,
            defaultWidgetPublishDispatcher("google/panther/panther:15/AP3A/1234567:user/release-keys"),
        )

        val bgExecutor = Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, "perf-a-widget-io").apply { isDaemon = true }
        }
        val bgDispatcher = bgExecutor.asCoroutineDispatcher()
        val observedThread = AtomicReference<String?>(null)
        val publishedLatch = CountDownLatch(1)

        val preview = PreviewGoatCoreClient()
        val recordingClient = object : GoatCoreClient by preview {
            override suspend fun loadUsageSummary(
                window: UsageWindowRequest,
                environmentIds: Set<String>?,
                refresh: Boolean,
            ): CoreValueResult<UsageSnapshotData> {
                observedThread.set(Thread.currentThread().name)
                return preview.loadUsageSummary(window, environmentIds, refresh).also {
                    publishedLatch.countDown()
                }
            }
        }

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            attachSubscriptionUsageWidgetCoordinator(
                activity = controller.get(),
                coreClient = recordingClient,
                ioDispatcher = bgDispatcher,
            )
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue("Widget publish should run on background executor", publishedLatch.await(5, TimeUnit.SECONDS))
            val threadName = observedThread.get().orEmpty()
            assertTrue(
                "Expected widget publish on perf-a-widget-io thread, got '$threadName'",
                threadName.startsWith("perf-a-widget-io"),
            )
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idle()
            bgDispatcher.close()
            bgExecutor.shutdownNow()
        }
    }

    @Test
    fun mainActivityLaunchesCleanlyWithSplashScreenInstalled() {
        val intent = Intent(app, MainActivity::class.java)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        try {
            shadowOf(Looper.getMainLooper()).idle()
            assertNotNull(controller.get().activeCoreClient)
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idle()
        }
    }

    @Test
    fun androidEncryptedSecretStoreOpenCachesSingleInstanceAndDoesNotCacheFailures() {
        val factoryCalls = AtomicInteger(0)
        val shouldFail = AtomicBoolean(true)
        val backingPrefs = app.getSharedPreferences("perf-a-secret-singleton", Context.MODE_PRIVATE)
        AndroidEncryptedSecretStore.instanceFactoryForTests = {
            factoryCalls.incrementAndGet()
            if (shouldFail.get()) {
                throw IllegalStateException("transient keystore lock")
            }
            AndroidEncryptedSecretStore.fromSharedPreferencesForTests(backingPrefs)
        }

        // First call fails -> failure must NOT be cached.
        val firstFailure = runCatching { AndroidEncryptedSecretStore.open(app) }.exceptionOrNull()
        assertTrue(firstFailure is IllegalStateException)
        assertEquals(1, factoryCalls.get())

        // Retry succeeds and caches a single process-wide instance.
        shouldFail.set(false)
        val first = AndroidEncryptedSecretStore.open(app)
        val second = AndroidEncryptedSecretStore.open(app)
        assertSame("AndroidEncryptedSecretStore.open must return the single cached instance", first, second)
        assertEquals("Factory must only succeed once per process", 2, factoryCalls.get())
    }

    @Test
    fun persistentCutoverSentinelShortCircuitsSubsequentColdStartsAndBypassedByRetry() = runTest {
        // 1. Initial onCreate cutover check settles to NoLegacyData and writes device-local no-backup sentinel.
        assertEquals(CutoverMigrationState.NoLegacyData, app.awaitCutoverMigration())
        assertEquals(
            CutoverSentinelState.NO_LEGACY_DATA,
            LegacyExpoSecureStoreMigrator.readCutoverSentinel(app),
        )
        assertTrue(
            "Cutover sentinel must live in noBackupFilesDir (excluded from Auto Backup / D2D)",
            File(app.noBackupFilesDir, LegacyExpoSecureStoreMigrator.CUTOVER_SENTINEL_FILE_NAME).isFile,
        )

        val catalogReads = AtomicInteger(0)
        val secretStoreOpens = AtomicInteger(0)
        val throwingCatalogProvider = object : LocalCatalogMetadataProvider {
            override fun readCatalogMetadataEnvelopeJson(): String? {
                catalogReads.incrementAndGet()
                error("Persistent cutover sentinel should skip SQLite catalog reads on subsequent cold starts")
            }
        }
        val throwingSecretStoreFactory: () -> SecureSecretStore = {
            secretStoreOpens.incrementAndGet()
            error("Persistent cutover sentinel should skip EncryptedSharedPreferences open on subsequent cold starts")
        }

        // 2. Subsequent cold start hits NO_LEGACY_DATA sentinel with zero SQLite or Keystore opens.
        app.scheduleLegacySecureStoreMigration(
            dispatcher = Dispatchers.Unconfined,
            secretStoreFactory = throwingSecretStoreFactory,
            localCatalogMetadataProvider = throwingCatalogProvider,
        )
        assertEquals(CutoverMigrationState.NoLegacyData, app.awaitCutoverMigration())
        assertEquals("Sentinel must skip SQLite catalog reads", 0, catalogReads.get())
        assertEquals("Sentinel must skip secret store open", 0, secretStoreOpens.get())

        // 3. Explicit retry bypasses sentinel, clears it on failure, and persists COMPLETED on clean success.
        val aesKey = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        val iv = ByteArray(12).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance(LegacyExpoSecureStoreMigrator.AES_GCM_TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, aesKey, GCMParameterSpec(128, iv))
        val ct = cipher.doFinal("sentinel-secret".toByteArray(StandardCharsets.UTF_8))
        val envelope = JSONObject().apply {
            put("scheme", "aes")
            put("ct", Base64.encodeToString(ct, Base64.NO_WRAP))
            put("iv", Base64.encodeToString(iv, Base64.NO_WRAP))
            put("tlen", 128)
            put("usesKeystoreSuffix", true)
        }.toString()

        val legacyPrefs = app.getSharedPreferences(
            LegacyExpoSecureStoreMigrator.LEGACY_PREFS_NAME,
            Context.MODE_PRIVATE,
        )
        legacyPrefs.edit().putString("key_v1-goat.sentinel.key", envelope).commit()

        try {
            // Failure clears sentinel.
            app.retryLegacySecureStoreMigration(
                dispatcher = Dispatchers.Unconfined,
                secretStoreFactory = { throw IllegalStateException("keystore unavailable") },
            )
            assertTrue(app.awaitCutoverMigration() is CutoverMigrationState.Failed)
            assertEquals(CutoverSentinelState.NONE, LegacyExpoSecureStoreMigrator.readCutoverSentinel(app))

            // Clean completion persists COMPLETED sentinel.
            val memoryStore = SimpleMapSecretStore()
            val lookup = object : KeyStoreLookup {
                override fun getSecretKey(alias: String): SecretKey? =
                    if (alias == LegacyExpoSecureStoreMigrator.DEFAULT_SUFFIXED_AES_ALIAS) aesKey else null

                override fun getPrivateKey(alias: String): PrivateKey? = null
            }
            app.retryLegacySecureStoreMigration(
                dispatcher = Dispatchers.Unconfined,
                secretStoreFactory = { memoryStore },
                keyStoreLookup = lookup,
            )
            assertTrue(app.awaitCutoverMigration() is CutoverMigrationState.Completed)
            assertEquals(CutoverSentinelState.COMPLETED, LegacyExpoSecureStoreMigrator.readCutoverSentinel(app))

            // 4. Subsequent cold start short-circuits straight to Completed(alreadyMigrated=true).
            app.scheduleLegacySecureStoreMigration(
                dispatcher = Dispatchers.Unconfined,
                secretStoreFactory = throwingSecretStoreFactory,
                localCatalogMetadataProvider = throwingCatalogProvider,
            )
            val fastCompleted = app.awaitCutoverMigration()
            assertTrue(fastCompleted is CutoverMigrationState.Completed)
            assertTrue((fastCompleted as CutoverMigrationState.Completed).report.alreadyMigrated)
            assertEquals(0, catalogReads.get())
            assertEquals(0, secretStoreOpens.get())
        } finally {
            legacyPrefs.edit().clear().commit()
            LegacyExpoSecureStoreMigrator.clearCutoverSentinel(app)
        }
    }

    @Suppress("DEPRECATION")
    @Test
    fun onTrimMemoryAndOnLowMemoryEvictWidgetWebViewsAndJvmCachesAndRecoverOnForeground() {
        assertTrue(
            "GoatNativeApplication must register JVM cache memory trim participant onCreate",
            app.lifecycleDriver.memoryParticipantCount >= 1,
        )

        val owner = FakeLifecycleOwner()
        val driver = GoatAndroidLifecycleDriver(executor = Executor { it.run() })
        val participant = GoatJvmCacheMemoryTrimParticipant()
        driver.attach(app, owner)
        driver.registerMemoryParticipant(participant)
        driver.registerLifecycleParticipant(participant)

        try {
            // Seed 2 active WebViews + all 3 JVM caches.
            seedWebViewsAndCaches()
            assertEquals(2, mobileWidgetWebViewLru.getActiveCount())

            // RUNNING_LOW evicts WebViews, Mermaid, and Markdown caches while keeping MCP height cache.
            driver.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW)
            assertTrue(mobileWidgetWebViewLru.isMemoryWarningActive())
            assertTrue(mobileWidgetWebViewLru.getActiveCount() <= 1)
            assertNull(MermaidRenderCache.get("graph TD; A-->B"))
            assertEquals(0L, ThreadMarkdownBlockCache.parseCount)
            assertEquals(280, McpAppInlineHeightCache.get("mcp-app:env:thread:item"))

            // Foreground return clears WebView memory warning so normal capacity recovers.
            owner.handleEvent(Lifecycle.Event.ON_START)
            owner.handleEvent(Lifecycle.Event.ON_RESUME)
            assertFalse(mobileWidgetWebViewLru.isMemoryWarningActive())
            assertEquals(2, mobileWidgetWebViewLru.getActiveCount())

            // onLowMemory() evicts WebViews AND all 3 JVM caches including McpAppInlineHeightCache.
            seedWebViewsAndCaches()
            driver.onLowMemory()
            assertTrue(mobileWidgetWebViewLru.isMemoryWarningActive())
            assertTrue(mobileWidgetWebViewLru.getActiveCount() <= 1)
            assertNull(MermaidRenderCache.get("graph TD; A-->B"))
            assertEquals(0L, ThreadMarkdownBlockCache.parseCount)
            assertNull(McpAppInlineHeightCache.get("mcp-app:env:thread:item"))

            // End-to-end through Application.onTrimMemory(TRIM_MEMORY_COMPLETE).
            mobileWidgetWebViewLru.reset()
            seedWebViewsAndCaches()
            app.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_COMPLETE)
            val deadlineNanos = System.nanoTime() + 5_000_000_000L
            while (System.nanoTime() < deadlineNanos && !mobileWidgetWebViewLru.isMemoryWarningActive()) {
                Thread.yield()
            }
            assertTrue(mobileWidgetWebViewLru.isMemoryWarningActive())
            assertTrue(mobileWidgetWebViewLru.getActiveCount() <= 1)
            assertNull(MermaidRenderCache.get("graph TD; A-->B"))
            assertNull(McpAppInlineHeightCache.get("mcp-app:env:thread:item"))
            assertEquals(0L, ThreadMarkdownBlockCache.parseCount)
        } finally {
            driver.detach()
        }
    }

    private fun seedWebViewsAndCaches() {
        mobileWidgetWebViewLru.updateSlot(
            id = "widget-1",
            input = WidgetWebViewSlotRegistration(visible = true, streaming = false, sizeVisible = 200f),
            debounceHydrationMs = 0L,
        )
        mobileWidgetWebViewLru.updateSlot(
            id = "widget-2",
            input = WidgetWebViewSlotRegistration(visible = true, streaming = false, sizeVisible = 200f),
            debounceHydrationMs = 0L,
        )
        MermaidRenderCache.put("graph TD; A-->B", MermaidRenderState.Error(MermaidParseResult.Error(0)))
        McpAppInlineHeightCache.put("mcp-app:env:thread:item", 280)
        ThreadMarkdownBlockCache.getOrParse("# PerfA heading")
    }

    private fun locateAndroidRoot(): File = listOf(
        File("."),
        File(".."),
        File("apps/mobile-android"),
    ).firstOrNull { File(it, "gradle/libs.versions.toml").isFile }
        ?: error("Could not locate apps/mobile-android from ${File(".").absolutePath}")

    private class CountingSharedPreferences(
        private val delegate: SharedPreferences,
    ) : SharedPreferences by delegate {
        val getStringCalls = AtomicInteger(0)
        override fun getString(key: String?, defValue: String?): String? {
            getStringCalls.incrementAndGet()
            return delegate.getString(key, defValue)
        }
    }

    private class SimpleMapSecretStore : SecureSecretStore {
        private val map = LinkedHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }

        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private class FakeLifecycleOwner : LifecycleOwner {
        private val registry = LifecycleRegistry(this)
        override val lifecycle: Lifecycle get() = registry
        fun handleEvent(event: Lifecycle.Event) {
            registry.handleLifecycleEvent(event)
        }
    }
}
