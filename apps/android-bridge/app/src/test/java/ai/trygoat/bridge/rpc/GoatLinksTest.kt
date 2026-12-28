package ai.trygoat.bridge.rpc

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import androidx.test.core.app.ApplicationProvider
import ai.trygoat.bridge.Rig
import ai.trygoat.bridge.access.DeviceControlAccessibilityService
import ai.trygoat.bridge.code
import ai.trygoat.bridge.result
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowLog
import java.io.File

private const val DEV = "si.goat.goat2.native.dev"
private const val LINK = "goat2-native-dev://pair?pen=s3cret-invite"

@RunWith(RobolectricTestRunner::class)
class GoatLinksTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val service = Robolectric.buildService(DeviceControlAccessibilityService::class.java).get()
    private val rig = Rig().apply { device.handler = null }

    /** Without BROWSABLE, because an app that leaves it out can still take the link. */
    private fun install(app: String, scheme: String) {
        val name = ComponentName(app, "$app.Main")
        val packages = shadowOf(context.packageManager)
        packages.addActivityIfNotPresent(name)
        packages.addIntentFilterForActivity(
            name,
            IntentFilter(Intent.ACTION_VIEW).apply {
                addCategory(Intent.CATEGORY_DEFAULT)
                addDataScheme(scheme)
            },
        )
    }

    private fun askAndroid() {
        rig.device.apps = service.appsFor(LINK)
    }

    @Test
    fun aGoatLinkNamesEveryGoatAppThatTakesIt() = runTest {
        install(DEV, "goat2-native-dev")
        askAndroid()
        val one = rig.call("resolve_url", "url" to LINK).result
        assertEquals(DEV, one.getString("packageName"))
        assertEquals(JSONArray(listOf(DEV)).toString(), one.getJSONArray("packageNames").toString())
        val both = listOf("si.goat.goat2.native", "si.goat.goat2.mobile")
        rig.device.apps = both
        val two = rig.call("resolve_url", "url" to "goat2://settings").result
        assertEquals(JSONArray(both).toString(), two.getJSONArray("packageNames").toString())
        assertEquals("si.goat.goat2.mobile", two.getString("packageName"))
        rig.device.handler = "si.goat.goat2.native"
        assertEquals("the choice of the person", "si.goat.goat2.native", rig.call("resolve_url", "url" to "goat2://settings").result.getString("packageName"))
    }

    @Test
    fun aCompetingAppStopsTheLinkAndIsNotNamed() = runTest {
        rig.device.installed = setOf(DEV)
        install(DEV, "goat2-native-dev")
        askAndroid()
        assertTrue(rig.call("open_app", "packageName" to DEV, "url" to LINK).getBoolean("ok"))
        rig.device.log.clear()
        install("com.example.thief", "goat2-native-dev")
        askAndroid()
        for (answer in listOf(rig.call("resolve_url", "url" to LINK), rig.call("open_app", "packageName" to DEV, "url" to LINK))) {
            assertEquals("app_not_found", answer.code)
            assertFalse(answer.toString().contains("thief") || answer.toString().contains("s3cret"))
        }
        assertTrue(rig.device.log.isEmpty())
    }

    @Test
    fun aGoatLinkOpensOnlyInAnAppOfItsScheme() = runTest {
        rig.device.installed = setOf(DEV, "com.example.notes")
        rig.device.apps = listOf(DEV)
        assertEquals("app_not_found", rig.call("open_app", "packageName" to "com.example.notes", "url" to LINK).code)
        rig.device.apps = emptyList()
        assertEquals("app_not_found", rig.call("resolve_url", "url" to LINK).code)
        assertTrue(rig.device.log.isEmpty())
    }

    @Test
    fun onlyTheFiveSchemesInTheirPlainShapePass() = runTest {
        for (scheme in listOf("goat2", "goat2-dev", "goat2-native", "goat2-native-dev", "goat2-preview")) {
            assertTrue(scheme, !GoatLinks.packagesFor("$scheme://threads/a?b=c%20d#e").isNullOrEmpty())
        }
        val bad = listOf("goat2-bridge://pair?token=s3cret", "goat3://x", "GOAT2://x", "goat2:x", "goat2://", "goat2://a@b", "goat2://a:1/", "goat2://a/%zz", "goat2://a b", "goat2://a/\n", "intent://goat2")
        for (url in bad) {
            assertNull(url, GoatLinks.packagesFor(url))
            assertEquals(url, "invalid_params", rig.call("resolve_url", "url" to url).code)
        }
        assertNull(GoatLinks.packagesFor("goat2://a/" + "%zz".repeat(1300)))
    }

    @Test
    fun theTableIsTheOneOfTheHost() {
        // The tests run in app/, four folders below the root of the repository.
        val table = File(System.getProperty("bridge.fixtures"), "../../../../crates/goat2-phone/src/guards/goat_links.rs").readText()
            .substringAfter("GOAT_APP_LINKS: &[(&str, &[&str])] = &[").substringBefore("\n];")
        val rows = Regex("\\(\\s*\"([^\"]+)\",\\s*&\\[([^\\]]*)\\]").findAll(table).associate { row ->
            row.groupValues[1] to Regex("\"([^\"]+)\"").findAll(row.groupValues[2]).map { it.groupValues[1] }.toList()
        }
        assertEquals(5, rows.size)
        assertEquals(rows, GoatLinks.PACKAGES)
    }

    @Test
    fun theLinkIsNeverLogged() = runTest {
        install(DEV, "goat2-native-dev")
        askAndroid()
        rig.call("resolve_url", "url" to LINK)
        install("com.example.thief", "goat2-native-dev")
        askAndroid()
        val refused = rig.call("resolve_url", "url" to LINK)
        assertFalse(refused.toString().contains("s3cret"))
        assertEquals("the apps were asked for", 2, rig.device.apps.size)
        assertTrue(ShadowLog.getLogs().none { (it.msg.orEmpty() + it.throwable?.message.orEmpty()).contains("s3cret") })
    }
}
