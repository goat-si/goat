package si.goat.mobile.crash

import android.content.Context
import android.content.res.XmlResourceParser
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.R

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CrashCaptureApplicationIntegrationTest {

    @Test
    fun applicationOnCreateInstallsCrashCaptureAndDefaultsOptInToFalse() {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        assertTrue(
            "GoatNativeApplication.onCreate must install CrashCaptureManager",
            app.crashCaptureManager.isInstalled,
        )
        assertFalse(
            "Crash export opt-in must default to false",
            app.crashCaptureManager.isOptedIn(),
        )
    }

    @Test
    fun brokenCrashHandlerInstallerNeverCrashesApplicationBoot() {
        val brokenAccessor = object : DefaultUncaughtExceptionHandlerAccessor {
            override fun get(): Thread.UncaughtExceptionHandler? {
                throw SecurityException("simulated SecurityManager refusal")
            }

            override fun set(handler: Thread.UncaughtExceptionHandler?) {
                throw SecurityException("simulated SecurityManager refusal")
            }
        }
        val manager = CrashCaptureManager(
            store = AtomicBoundedCrashStore(storeDirProvider = { throw IllegalStateException("no dir") }),
            optInStore = InMemoryCrashOptInStore(),
            appVersion = "2.1.0",
            appBuild = "42",
            defaultHandlerAccessor = brokenAccessor,
        )
        assertFalse("Broken installer must fail safely without throwing", manager.install())
        assertFalse(manager.isInstalled)
    }

    @Test
    fun backupAndDataExtractionRulesExcludeCrashReportsAndCrashPrefs() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val backupExcludes = collectExcludePaths(context.resources.getXml(R.xml.backup_rules))
        val extractionExcludes = collectExcludePaths(context.resources.getXml(R.xml.data_extraction_rules))

        val requiredPaths = listOf(
            "root:no_backup/crash-reports",
            "sharedpref:si.goat.mobile.crash_capture.xml",
        )
        for (entry in requiredPaths) {
            assertTrue("backup_rules.xml missing $entry", backupExcludes.contains(entry))
            assertTrue("data_extraction_rules.xml missing $entry", extractionExcludes.contains(entry))
            assertEquals(
                "data_extraction_rules.xml must exclude $entry in both cloud-backup and device-transfer",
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
