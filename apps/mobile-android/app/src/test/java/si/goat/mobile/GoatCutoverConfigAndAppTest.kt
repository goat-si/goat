package si.goat.mobile

import android.content.Context
import android.content.res.XmlResourceParser
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.PenChannel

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
            }

            "production" -> {
                assertEquals("si.goat.goat2.mobile", BuildConfig.APPLICATION_ID)
                assertEquals(PenChannel.RELEASE, PenChannel.fromBuildConfig())
            }

            else -> error("Unexpected GOAT_APP_CHANNEL '${BuildConfig.GOAT_APP_CHANNEL}'")
        }
    }

    @Test
    fun applicationAttachesLifecycleDriverOnCreate() {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        assertTrue(app.lifecycleDriver.isAttached)
        assertEquals(PenChannel.fromBuildConfig(), app.coreClient.penChannel)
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
}
