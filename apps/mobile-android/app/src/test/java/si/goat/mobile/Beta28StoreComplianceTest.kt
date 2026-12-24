package si.goat.mobile

import android.content.Intent
import android.net.Uri
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import java.io.File
import java.time.ZoneOffset
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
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
import org.robolectric.shadows.ShadowToast
import org.xmlpull.v1.XmlPullParser
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotBotTone
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotProseRow
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.pairing.flow.MobileAccountSignInCard
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.about.LegalDocumentUrl
import si.goat.mobile.features.settings.account.SettingsAccountScreen
import si.goat.mobile.features.settings.rememberSettingsActions
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadControlCoordinator
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadMessageActionSheetHost
import si.goat.mobile.features.threads.detail.ThreadMessageActionTarget
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.title
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.SettingsSuiteFixtures

/** Android Beta .28, first slice: what Google Play asks of the app, its name, and the bot sheet below the status bar. */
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

    // ---- P0-5 and P1-4: no app from outside Google Play, nothing unfinished ----

    @Test
    fun aboutLinksToNoOtherAppDistribution() {
        val snapshot = (runBlocking { PreviewGoatCoreClient().settingsSuite.loadSnapshot() } as M4CResult.Success).value
        val controls = SettingsPages.build(SettingsRoute.ABOUT, snapshot, SettingsPageUi()).sections.flatMap { it.controls }
        assertTrue(controls.isNotEmpty())
        val effects = controls.filterIsInstance<SettingsControl.Action>().map { it.effect }.filterIsInstance<SettingsActionEffect.External>()
        assertEquals(emptyList<String>(), effects.map { it.key }.filter { it.startsWith("url:") })
    }

    @Test
    fun noShippedSourceNamesABetaDownloadOrUnfinishedWork() {
        val files = appFile("src").listFiles().orEmpty().filter { it.name in setOf("main", "release", "production") }
            .flatMap { root -> root.walkTopDown().filter { it.extension == "kt" || it.extension == "xml" } }
        assertTrue("${files.size}", files.size > 500)
        val texts = files.associate { it.path to it.readText() }
        for (words in listOf("appdistribution.firebase", "settings_about_beta_builds", "Check beta builds", "b23_mach_connect_soon", "Coming soon")) {
            assertEquals(words, emptySet<String>(), texts.filterValues { words in it }.keys)
        }
    }

    // ---- The name of the app ----

    @Test
    fun theAppAndItsAboutPageAreCalledGoat2() {
        val gradle = appFile("build.gradle.kts").readText()
        fun nameIn(flavor: String): String {
            val start = gradle.indexOf("create(\"$flavor\")")
            assertTrue(flavor, start > 0)
            return gradle.substring(start).substringAfter("appName\"] = \"").substringBefore("\"")
        }
        assertEquals(listOf("GOAT2", "GOAT2", "GOAT 2 Native Dev", "GOAT 2 Dev"), listOf("preview", "production", "dev", "devCutover").map(::nameIn))
        val app = RuntimeEnvironment.getApplication()
        assertEquals(nameIn(BuildConfig.FLAVOR), app.applicationInfo.loadLabel(app.packageManager).toString())

        assertEquals("About GOAT2", SettingsRoute.ABOUT.title)
        assertEquals("About GOAT2", GoatRouteName.SettingsAbout.title)
        val titles = LOCALES.associateWith { stringsOf(it).getValue("settings_suite_route_about") }
        assertTrue("$titles", titles.values.all { "GOAT2" in it && "GOAT 2" !in it })
        assertEquals("GOAT2 정보", titles["-ko"])
    }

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
    fun aPhoneWithoutABrowserSaysSo() {
        hasBrowser = false
        lateinit var actions: SettingsActions
        screen({ actions = rememberSettingsActions() }) {
            actions.open(SettingsTarget.Url(LegalDocumentUrl.ACCOUNT_DELETION_URL))
            assertEquals("이 링크를 열 수 있는 앱이 없어요.", ShadowToast.getTextOfLatestToast())
        }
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

    // ---- P1-7: reporting what an AI wrote ----

    @Test
    fun anAnswerInAThreadCanBeReported() {
        val scope = CoroutineScope(SupervisorJob())
        fun menu(isUser: Boolean, verify: Beta22TestScreen.() -> Unit) {
            val item = ThreadFeedItem("a", if (isUser) ThreadMessageKind.USER else ThreadMessageKind.ASSISTANT, "", "Hi", "now")
            val actions = ThreadFeedActions(
                onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
                onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null,
                controlCoordinator = ThreadControlCoordinator("env::one", "env", PreviewGoatCoreClient(), scope) {},
            )
            screen({ ThreadMessageActionSheetHost(ThreadMessageActionTarget("a", item, isUser, "Hi", null), actions, { _, _ -> }, {}) }, verify)
        }
        try {
            menu(isUser = true) {
                assertTrue("${texts()}", has("Copy"))
                assertFalse("One's own message", has(REPORT))
            }
            menu(isUser = false) {
                assertTrue("${texts()}", has(REPORT))
                click(REPORT)
                assertTrue("${texts()}", texts().any { NOTHING_SENT in it })
                assertEquals("Nothing opens before the person agrees", emptyList<String>(), opened)
                click(OPEN)
                assertFalse(texts().any { NOTHING_SENT in it })
            }
        } finally {
            scope.cancel()
        }
        assertEquals(listOf("https://trygoat.ai/legal/"), opened)
    }

    @Test
    fun anAnswerOfABotCanBeReported() {
        screen({
            GoatBotProseRow(
                text = "Hi", botName = "GOAT", tone = GoatBotBotTone.REPLY, proactive = false, position = GoatBotGroupPosition.SINGLE, entryId = "b1",
            )
        }) {
            accessibilityAction(REPORT)
            assertTrue("${texts()}", texts().any { NOTHING_SENT in it })
            click("취소")
            assertFalse(texts().any { NOTHING_SENT in it })
            assertEquals(emptyList<String>(), opened)
            accessibilityAction(REPORT)
            click(OPEN)
        }
        assertEquals(listOf("https://trygoat.ai/legal/"), opened)
    }

    @Test
    fun theReportIsInEveryLanguage() {
        val english = stringsOf("").filterKeys { it.startsWith("b28_report_") }
        assertTrue(english.isNotEmpty())
        for (locale in LOCALES - "") {
            val own = stringsOf(locale).filterKeys { it.startsWith("b28_report_") }
            assertEquals(locale, english.keys, own.keys)
            assertTrue(locale, own.none { (key, text) -> text == english[key] })
        }
    }

    // ---- The bot sheet and the status bar ----

    @Test
    @Config(qualifiers = "ko-rKR-w411dp-h480dp-420dpi")
    fun theFullBotSheetStaysBelowTheStatusBar() {
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(), clock = { 4_000L }, zone = ZoneOffset.UTC, locale = Locale.KOREA)
        vm.load()
        vm.openHomeSheet()
        screen({ GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null) }) {
            repeat(10) { settle() }
            val header = listOf("닫기", "홈", "라이브러리")
            val before = header.map { touchAreaOf(it) }
            showStatusBar(STATUS_BAR)
            repeat(10) { settle() }
            val after = header.map { touchAreaOf(it) }
            header.forEachIndexed { i, name ->
                assertTrue("The sheet fills this short screen, $name was at ${before[i]}", before[i].top < STATUS_BAR)
                assertTrue("$name is hit at ${after[i]}, below a bar of $STATUS_BAR", after[i].top >= STATUS_BAR)
                assertEquals("$name is lower by the bar and no more", before[i].top + STATUS_BAR, after[i].top, 1f)
                assertEquals("$name is not cut", before[i].height, after[i].height, 1f)
            }
            click("닫기")
            assertFalse("The sheet closes", vm.uiState.value.homeSheetOpen)
        }
    }

    private fun stringsOf(locale: String): Map<String, String> = appFile("src/main/res/values$locale").listFiles().orEmpty()
        .filter { it.extension == "xml" }
        .flatMap { file -> Regex("<string name=\"([^\"]+)\"[^>]*>(.*?)</string>", RegexOption.DOT_MATCHES_ALL).findAll(file.readText()) }
        .associate { it.groupValues[1] to it.groupValues[2] }

    private companion object {
        const val REPORT = "AI 응답 신고"
        const val NOTHING_SENT = "자동으로 전송되지 않"
        const val OPEN = "문의 페이지 열기"

        /** In pixels, as on the emulator (Android 15, 420 dpi). The system takes every touch above it. */
        const val STATUS_BAR = 136
        val LOCALES = listOf("", "-de", "-es", "-fr", "-ja", "-ko", "-pt-rBR", "-ru", "-zh")
    }
}
