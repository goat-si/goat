package si.goat.mobile

import android.content.Context
import android.content.res.XmlResourceParser
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.drawable.AdaptiveIconDrawable
import android.graphics.drawable.Drawable
import android.util.Base64
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.storage.KeyStoreLookup
import si.goat.mobile.core.storage.LegacyExpoSecureStoreMigrator
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetProvider
import java.io.File
import java.nio.charset.StandardCharsets
import java.security.PrivateKey
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.GoatNativeApplication

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class GoatCutoverConfigAndAppTest {

    @Test
    fun buildConfigFlavorIdentityAndPenChannelMatchContract() {
        when (BuildConfig.GOAT_APP_CHANNEL) {
            "preview" -> {
                assertEquals("si.goat.goat2.native", BuildConfig.APPLICATION_ID)
                assertEquals(PenChannel.RELEASE, PenChannel.fromBuildConfig())
            }

            "dev" -> {
                assertEquals("si.goat.goat2.native.dev", BuildConfig.APPLICATION_ID)
                assertEquals(PenChannel.DEV, PenChannel.fromBuildConfig())
                assertEquals("goat2-native-dev", SubscriptionUsageWidgetProvider.defaultWidgetAppScheme())
            }

            "devCutover" -> {
                assertEquals("si.goat.goat2.mobile.dev", BuildConfig.APPLICATION_ID)
                assertEquals(PenChannel.DEV, PenChannel.fromBuildConfig())
                assertEquals("goat2-dev", SubscriptionUsageWidgetProvider.defaultWidgetAppScheme())
            }

            "production" -> {
                assertEquals("si.goat.goat2.mobile", BuildConfig.APPLICATION_ID)
                assertEquals(PenChannel.RELEASE, PenChannel.fromBuildConfig())
                assertEquals("goat2", SubscriptionUsageWidgetProvider.defaultWidgetAppScheme())
            }

            else -> error("Unexpected GOAT_APP_CHANNEL '${BuildConfig.GOAT_APP_CHANNEL}'")
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun launcherTileIsNightlyOnlyInPreview() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val tile = if (BuildConfig.GOAT_APP_CHANNEL == "preview") 0xFF4C35B5.toInt() else 0xFF181818.toInt()
        for (id in listOf(R.mipmap.ic_launcher, R.mipmap.ic_launcher_round)) {
            val icon = context.getDrawable(id) as AdaptiveIconDrawable
            assertEquals(tile, centerColor(icon.background))
            assertEquals(0xFFECECEC.toInt(), centerColor(icon.foreground))
        }
    }

    private fun centerColor(layer: Drawable): Int {
        val bitmap = Bitmap.createBitmap(108, 108, Bitmap.Config.ARGB_8888)
        layer.setBounds(0, 0, 108, 108)
        layer.draw(Canvas(bitmap))
        return bitmap.getPixel(54, 54)
    }

    @Test
    fun cutoverApplicationIdsRejectMismatchedPenChannels() {
        assertEquals(
            PenChannel.RELEASE,
            PenChannel.fromBuildConfigForApplication("release", PenChannel.PRODUCTION_CUTOVER_APP_ID),
        )
        assertEquals(
            PenChannel.DEV,
            PenChannel.fromBuildConfigForApplication("dev", PenChannel.DEV_CUTOVER_APP_ID),
        )
        assertEquals("goat2-dev", SubscriptionUsageWidgetProvider.defaultWidgetAppScheme("devCutover"))
        assertEquals("goat2", SubscriptionUsageWidgetProvider.defaultWidgetAppScheme("production"))

        val prodRejected = runCatching {
            PenChannel.fromBuildConfigForApplication("dev", PenChannel.PRODUCTION_CUTOVER_APP_ID)
        }.exceptionOrNull()
        assertTrue(prodRejected is IllegalArgumentException)

        val devCutoverRejected = runCatching {
            PenChannel.fromBuildConfigForApplication("release", PenChannel.DEV_CUTOVER_APP_ID)
        }.exceptionOrNull()
        assertTrue(devCutoverRejected is IllegalArgumentException)
    }

    @Test
    fun buildGradleDeclaresIsolatedDevCutoverAndProductionFlavors() {
        val gradleFile = listOf(
            File("app/build.gradle.kts"),
            File("build.gradle.kts"),
            File("../app/build.gradle.kts"),
        ).firstOrNull { it.isFile && it.readText().contains("productFlavors") }
            ?: error("Could not locate apps/mobile-android/app/build.gradle.kts from ${File(".").absolutePath}")
        val text = gradleFile.readText()
        assertTrue(text.contains("create(\"devCutover\")"))
        assertTrue(text.contains("applicationId = \"si.goat.goat2.mobile.dev\""))
        assertTrue(text.contains("manifestPlaceholders[\"appScheme\"] = \"goat2-dev\""))
        assertTrue(text.contains("buildConfigField(\"String\", \"GOAT_APP_CHANNEL\", \"\\\"devCutover\\\"\")"))
        assertTrue(text.contains("withFlavor(\"channel\" to \"devCutover\").withBuildType(\"debug\")"))
        assertTrue(text.contains("testDevCutoverDebugUnitTest"))
    }

    @Test
    fun applicationAttachesLifecycleDriverAndReportsNoLegacyDataWhenEmpty() = runTest {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        assertTrue(app.lifecycleDriver.isAttached)
        assertEquals(PenChannel.fromBuildConfig(), app.coreClient.penChannel)

        val initialState = app.awaitCutoverMigration()
        assertEquals(CutoverMigrationState.NoLegacyData, initialState)
    }

    @Test
    fun applicationPublishesSanitizedFailureAndRecoversOnRetry() = runTest {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        // Wait for startup empty check to settle first.
        app.awaitCutoverMigration()

        val aesKey = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        val iv = ByteArray(12).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance(LegacyExpoSecureStoreMigrator.AES_GCM_TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, aesKey, GCMParameterSpec(128, iv))
        val ct = cipher.doFinal("retry-secret".toByteArray(StandardCharsets.UTF_8))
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
        legacyPrefs.edit().putString("key_v1-goat.retry.key", envelope).commit()

        try {
            // Simulate EncryptedSharedPreferences open failure -> explicit Failed state, sanitized.
            app.retryLegacySecureStoreMigration(
                dispatcher = Dispatchers.Unconfined,
                secretStoreFactory = { throw IllegalStateException("raw secret detail must not leak") },
            )
            val failed = app.awaitCutoverMigration()
            assertTrue(failed is CutoverMigrationState.Failed)
            val failedState = failed as CutoverMigrationState.Failed
            assertEquals("IllegalStateException", failedState.errorCategory)
            assertTrue(failedState.retryable)
            assertFalse(failedState.errorCategory.contains("raw secret detail"))

            // Non-throwing migration failure (e.g., key unavailable) MUST publish Incomplete, not Completed.
            val emptyLookup = object : KeyStoreLookup {
                override fun getSecretKey(alias: String): SecretKey? = null
                override fun getPrivateKey(alias: String): PrivateKey? = null
            }
            val memoryStore = SimpleMapSecretStore()
            app.retryLegacySecureStoreMigration(
                dispatcher = Dispatchers.Unconfined,
                secretStoreFactory = { memoryStore },
                keyStoreLookup = emptyLookup,
            )
            val incomplete = app.awaitCutoverMigration()
            assertTrue(incomplete is CutoverMigrationState.Incomplete)
            val incompleteState = incomplete as CutoverMigrationState.Incomplete
            assertFalse(incompleteState.report.isCleanSuccess)
            assertFalse(incompleteState.report.markedComplete)
            assertTrue(incompleteState.retryable)

            // Retry with healthy store + key lookup -> Completed cleanly.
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
            val completed = app.awaitCutoverMigration()
            assertTrue(completed is CutoverMigrationState.Completed)
            val report = (completed as CutoverMigrationState.Completed).report
            assertTrue(report.isCleanSuccess)
            assertEquals("retry-secret", memoryStore.getString("goat.retry.key"))
        } finally {
            legacyPrefs.edit().clear().commit()
        }
    }

    @Test
    fun backupAndDataExtractionRulesExcludeSecureStoreAndSqliteCaches() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val backupExcludes = collectExcludePaths(context.resources.getXml(R.xml.backup_rules))
        val extractionExcludes = collectExcludePaths(context.resources.getXml(R.xml.data_extraction_rules))

        val requiredPaths = listOf(
            "sharedpref:SecureStore.xml",
            "sharedpref:goat2_native_secure_prefs.xml",
            "sharedpref:si.goat.mobile.approvalSignKey.prefs.v1.xml",
            "root:no_backup/goat-conversation-cache",
            "file:SQLite",
            "file:offline-outbox",
            "database:.",
        )
        for (entry in requiredPaths) {
            assertTrue("backup_rules.xml missing $entry", backupExcludes.contains(entry))
            assertTrue("data_extraction_rules.xml missing $entry", extractionExcludes.contains(entry))
        }
        // data_extraction_rules.xml must exclude in BOTH cloud-backup AND device-transfer blocks.
        for (entry in requiredPaths) {
            assertEquals(
                "data_extraction_rules.xml should exclude $entry in both cloud-backup and device-transfer",
                2,
                extractionExcludes.count { it == entry },
            )
        }
    }

    private fun collectExcludePaths(parser: XmlResourceParser): List<String> {
        val results = mutableListOf<String>()
        parser.use { xml ->
            var eventType = xml.eventType
            while (eventType != XmlResourceParser.END_DOCUMENT) {
                if (eventType == XmlResourceParser.START_TAG && xml.name == "exclude") {
                    val domain = xml.getAttributeValue(null, "domain").orEmpty()
                    val path = xml.getAttributeValue(null, "path").orEmpty()
                    results.add("$domain:$path")
                }
                eventType = xml.next()
            }
        }
        return results
    }

    private class SimpleMapSecretStore : SecureSecretStore {
        private val map = LinkedHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }

        override fun remove(key: String): Boolean {
            map.remove(key)
            return true
        }

        override fun contains(key: String): Boolean = map.containsKey(key)
    }
}
