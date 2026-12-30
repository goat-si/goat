package si.goat.mobile

import android.content.Intent
import android.net.Uri
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import java.io.File
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import org.xmlpull.v1.XmlPullParser
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.pairing.flow.MobileAccountSignInCard
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.about.LegalDocumentUrl
import si.goat.mobile.features.settings.account.SettingsAccountScreen
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.SettingsSuiteFixtures

/** Account deletion without a computer, certificates a person installed, and web pages the app must not claim. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h891dp-xhdpi")
class Beta28StoreComplianceTest {
    private val opened = mutableListOf<String>()
    private var hasBrowser = true
    private lateinit var originalLocale: Locale

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.KOREA)
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ShadowChoreographer.setPaused(false)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
        Locale.setDefault(originalLocale)
    }

    private fun screen(content: @Composable () -> Unit, verify: Beta22TestScreen.() -> Unit) {
        val browser = object : UriHandler {
            override fun openUri(uri: String) {
                // What Compose does when no app takes the address.
                require(hasBrowser) { "Can't open $uri." }
                opened += uri
            }
        }
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val shown = Beta22TestScreen {
            CompositionLocalProvider(LocalUriHandler provides browser, LocalGoatNavigator provides navigator) { GoatNativeTheme { content() } }
        }
        try {
            shown.settle()
            shown.verify()
        } finally {
            shown.close()
        }
    }

    private fun appFile(path: String): File =
        listOf(File(path), File("app/$path"), File("apps/mobile-android/app/$path")).firstOrNull { it.exists() } ?: error("Missing $path")

    // ---- P1-10: certificates ----

    @Test
    fun onlyTheStoreAppIgnoresCertificatesAPersonInstalled() {
        // What is built into this flavor.
        val parser = RuntimeEnvironment.getApplication().resources.getXml(R.xml.network_security_config)
        val trusted = mutableListOf<String>()
        while (parser.next() != XmlPullParser.END_DOCUMENT) {
            if (parser.eventType != XmlPullParser.START_TAG) continue
            if (parser.name == "base-config") {
                assertEquals("A computer on the local network has no TLS", "true", parser.getAttributeValue(null, "cleartextTrafficPermitted"))
            }
            if (parser.name == "certificates") trusted += parser.getAttributeValue(null, "src")
        }
        assertTrue("system" in trusted)
        assertEquals(BuildConfig.FLAVOR != "production", "user" in trusted)

        val shared = appFile("src/main/res/xml/network_security_config.xml").readText()
        val store = appFile("src/production/res/xml/network_security_config.xml").readText()
        fun rules(xml: String) = xml.substringAfter("<network-security-config>").trim()
        val userLine = Regex("\\s*<certificates src=\"user\" />")
        assertFalse(userLine.containsMatchIn(store))
        assertEquals("The two files differ in nothing else", rules(shared).replace(userLine, ""), rules(store))
        assertTrue("<domain includeSubdomains=\"true\">trygoat.ai</domain>" in store)
    }

    // ---- P0-2: deleting an account without a computer ----

    @Composable
    private fun SignInCard(session: AccountSessionSnapshot) = MobileAccountSignInCard(
        session, disabled = false, onContinueWithGoogle = {}, onContinueSignIn = {}, onCancelSignIn = {}, onConnectMachine = {}, onSignOut = {},
    )

    @Test
    fun aPersonWithoutAComputerCanDeleteTheAccount() {
        screen({ SignInCard(AccountSessionSnapshot(accountId = "acc-1", email = "a@example.com")) }) {
            assertTrue("${texts()}", has("계정 삭제"))
            assertTrue("A finger can hit it", touchSizeAround("mobile-account-delete").second >= 48f)
            click("계정 삭제")
        }
        assertEquals(listOf("https://trygoat.ai/account/delete/"), opened)
        screen({ SignInCard(AccountSessionSnapshot()) }) { assertFalse("Nobody is signed in", has("계정 삭제")) }
    }

    @Test
    fun accountSettingsWithoutAComputerDeleteTheAccountToo() {
        val targets = mutableListOf<SettingsTarget>()
        val service = object : SettingsSuiteService by PreviewGoatCoreClient().settingsSuite {
            override suspend fun loadSnapshot() = M4CResult.Success(SettingsSuiteFixtures.snapshot().copy(environments = emptyList()))
        }
        val viewModel = SettingsSuiteViewModel(service).apply { load() }
        screen({ SettingsAccountScreen(viewModel, SettingsActions({ true }, targets::add, {})) }) {
            settleUntil { texts().isNotEmpty() }
            assertTrue("${texts()}", has("계정 삭제"))
            assertTrue("${texts()}", texts().any { "컴퓨터 없이도" in it })
            click("계정 삭제")
        }
        assertEquals(listOf<SettingsTarget>(SettingsTarget.Url("https://trygoat.ai/account/delete/")), targets)
    }

    @Test
    fun theAppDoesNotOpenItsOwnWebPagesItself() {
        val app = RuntimeEnvironment.getApplication()
        fun opensHere(url: String) = app.packageManager.queryIntentActivities(
            Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE).setPackage(app.packageName), 0,
        ).isNotEmpty()
        assertTrue("A link to a thread does", opensHere("https://trygoat.ai/threads/a"))
        for (url in LegalDocumentUrl.ALLOWED_LEGAL_DOCUMENT_URLS + LegalDocumentUrl.ACCOUNT_DELETION_URL) assertFalse(url, opensHere(url))
    }

    private companion object {
        const val REPORT = "AI 응답 신고"
        const val INTRO = "이 응답에 어떤 문제가 있나요?"

        /** In pixels, as on the emulator (Android 15, 420 dpi). The system takes every touch above it. */
        const val STATUS_BAR = 136
        val LOCALES = listOf("", "-de", "-es", "-fr", "-ja", "-ko", "-pt-rBR", "-ru", "-zh")
    }
}
