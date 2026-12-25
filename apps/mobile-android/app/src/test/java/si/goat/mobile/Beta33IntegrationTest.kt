package si.goat.mobile

import android.app.Application
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import androidx.compose.foundation.clickable
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.util.Locale
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotLink
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.demo.LocalDemoModeEntry
import si.goat.mobile.features.pairing.flow.FirstConnectionOptions
import si.goat.mobile.features.pairing.flow.PairingRouteUiState
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.AI_REPORT_EMAIL
import si.goat.mobile.features.threads.AiOutputReport
import si.goat.mobile.features.threads.AiReportReason
import si.goat.mobile.features.threads.AiReportSender
import si.goat.mobile.features.threads.AiReportServer
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.LocalAiReportOpener
import si.goat.mobile.features.threads.MAX_AI_REPORT_DETAILS
import si.goat.mobile.features.threads.ReportAiOutputHost
import si.goat.mobile.features.threads.ReportAiOutputSheet
import si.goat.mobile.features.threads.aiReportProvider

/** Android Beta .33: what the slices need from each other, and reports of AI output that reach GOAT. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w411dp-h891dp-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta33IntegrationTest {
    private val resources get() = RuntimeEnvironment.getApplication().resources
    private val key = "sk-ant-api03-" + "aB3".repeat(31) + "AA"

    // ---- What a report carries ----

    @Test
    fun aReportHasOnlyTheFieldsTheServerTakes() {
        val json = JSONObject(AiOutputReport.of(AiReportReason.HATEFUL, "  Rude $key", "Claude", resources, "id-1").toJson())
        assertEquals(setOf("category", "platform", "reason", "appVersion", "locale", "provider", "clientReportId"), json.keys().asSequence().toSet())
        assertEquals("hate_or_harassment", json.getString("category"))
        assertEquals("android", json.getString("platform"))
        assertEquals("Rude ••••", json.getString("reason"))
        assertEquals("${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})", json.getString("appVersion"))
        assertEquals("en-US", json.getString("locale"))
        assertEquals("Claude", json.getString("provider"))
        // REPORT_CATEGORIES in goat-cloud apps/goat-cloud/src/reports.ts.
        assertEquals(
            setOf("harmful_or_dangerous", "hate_or_harassment", "sexual_content", "illegal_or_csam", "privacy_or_pii", "misinformation", "other"),
            AiReportReason.entries.map { it.wire }.toSet(),
        )
        val long = AiOutputReport.of(AiReportReason.OTHER, "😀".repeat(1_200), null, resources, "id-2")
        assertEquals("The server counts code points", MAX_AI_REPORT_DETAILS, long.note.codePointCount(0, long.note.length))
        assertTrue("The server takes 8 KB", long.toJson().toByteArray().size < 8 * 1_024)
        assertEquals("", long.provider)
    }

    @Test
    fun aReportNamesTheProviderAndNeverTheAccount() {
        val model = ComposerModelOption(
            id = "m", label = "Model", provider = "Kim's work", efforts = emptyList(), modes = emptyList(), providerInstanceId = "kim-work", providerDriver = "claudeAgent",
        )
        assertEquals("Claude", aiReportProvider(listOf(model), ComposerSelection(modelId = "m", providerInstanceId = "kim-work")))
        assertNull("Not known", aiReportProvider(listOf(model.copy(providerDriver = null)), ComposerSelection(modelId = "m", providerInstanceId = "kim-work")))
        assertNull(aiReportProvider(emptyList(), null))
    }

    // ---- The server's answer ----

    private class Connection(private val status: Int, private val answer: String) : HttpURLConnection(URL(AiReportServer.ENDPOINT)) {
        val sent = ByteArrayOutputStream()
        val headers = mutableMapOf<String, String>()
        var isClosed = false
        override fun connect() = Unit
        override fun disconnect() { isClosed = true }
        override fun usingProxy() = false
        override fun setRequestProperty(key: String, value: String) { headers[key] = value }
        override fun getOutputStream() = sent
        override fun getResponseCode(): Int = if (status > 0) status else throw IOException("offline")
        override fun getInputStream() = ByteArrayInputStream(answer.toByteArray())
    }

    @Test
    fun onlyTheServersOwnAnswerCounts() = runBlocking {
        val report = AiOutputReport.of(AiReportReason.OTHER, "가", "Claude", resources, "id-1")
        fun answered(status: Int, answer: String): Boolean = runBlocking {
            val connection = Connection(status, answer)
            AiReportServer { connection }.send(report).also {
                assertEquals("POST", connection.requestMethod)
                assertFalse("A redirect goes to somebody else", connection.instanceFollowRedirects)
                assertEquals("application/json", connection.headers["Content-Type"])
                assertEquals(report.toJson(), connection.sent.toString("UTF-8"))
                assertTrue(connection.isClosed)
            }
        }
        assertEquals("https://auth.trygoat.ai/v1/reports", AiReportServer.ENDPOINT)
        assertTrue(answered(201, """{"reportId":"rpt_1","receivedAt":"2026-12-25T00:00:00.000Z"}"""))
        assertTrue("A retry", answered(200, """{"reportId":"rpt_1"}"""))
        assertFalse(answered(200, "<html>Sign in to the hotel network</html>"))
        assertFalse(answered(200, "x".repeat(100_000)))
        assertFalse(answered(302, """{"reportId":"rpt_1"}"""))
        assertFalse(answered(400, """{"error":"invalid_category"}"""))
        assertFalse(answered(429, """{"error":"rate_limited"}"""))
        assertFalse("Without a connection", answered(0, ""))
    }

    // ---- The sheet ----

    private class Inbox(var works: Boolean) : AiReportSender {
        val reports = mutableListOf<AiOutputReport>()
        override suspend fun send(report: AiOutputReport): Boolean { reports += report; return works }
    }

    private fun sheet(sender: AiReportSender, openMail: (String) -> Unit, body: Beta25TestScreen.() -> Unit) {
        val browser = object : UriHandler { override fun openUri(uri: String) = openMail(uri) }
        val screen = Beta25TestScreen {
            CompositionLocalProvider(LocalUriHandler provides browser) { GoatNativeTheme { ReportAiOutputSheet("Claude", onDismiss = {}, sender = sender) } }
        }
        try { screen.body() } finally { screen.close() }
    }

    @Test
    fun aReportThatWasNotSentKeepsItsWordsAndARetryIsTheSameReport() {
        val inbox = Inbox(works = false)
        val mails = mutableListOf<String>()
        sheet(inbox, { mails += it }) {
            assertFalse("A reason and consent come first", isEnabled("Send report"))
            click("Something else")
            type("My words $key")
            assertFalse("Consent comes first", isEnabled("Send report"))
            click("I agree to share this report with the GOAT team.")
            click("Send report")
            assertTrue("${texts()}", has("The report was not sent. Try again, or send it by email."))
            click("Something else")
            click("Send report")
            assertEquals("A retry counts once", inbox.reports[0], inbox.reports[1])

            click("Send by email")
            val mail = Uri.decode(mails.single())
            assertTrue(mail, mail.startsWith("mailto:jun@lidgeai.com?subject=Report AI output&body="))
            assertTrue(mail, "Reason: Something else" in mail && "Details: My words ••••" in mail && "AI provider: Claude" in mail)
            assertFalse(mail, key in mail)

            click("False or misleading")
            assertFalse("Changed words are a new report", has("The report was not sent. Try again, or send it by email."))
            inbox.works = true
            click("Send report")
            assertTrue("${texts()}", has("Thank you. GOAT received your report.") && !has("Send report"))
            assertNotEquals(inbox.reports[1].clientReportId, inbox.reports[2].clientReportId)
            assertEquals(AiReportReason.MISLEADING, inbox.reports[2].reason)
        }
    }

    @Test
    fun withoutAMailAppTheReportCanBeCopied() = sheet(Inbox(works = false), { error("no mail app") }) {
        click("Something else")
        click("I agree to share this report with the GOAT team.")
        click("Send report")
        click("Send by email")
        assertTrue("${texts()}", texts().any { AI_REPORT_EMAIL in it })
        click("Copy report")
        assertTrue(has("Report copied"))
        val clipboard = RuntimeEnvironment.getApplication().getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        assertEquals(
            "Report AI output\nReason: Something else\nAI provider: Claude\nGOAT for Android ${BuildConfig.VERSION_NAME}",
            clipboard.primaryClip!!.getItemAt(0).text.toString(),
        )
    }

    /** New messages push a reply out of the list while somebody writes about it. */
    @Test
    fun aReportOutlivesTheRowItWasOpenedFrom() {
        var isRowThere by mutableStateOf(true)
        val screen = Beta25TestScreen {
            GoatNativeTheme { ReportAiOutputHost { if (isRowThere) Text("Reply", Modifier.clickable(onClick = LocalAiReportOpener.current)) } }
        }
        try {
            screen.click("Reply")
            screen.click("Something else")
            screen.type("My words")
            isRowThere = false
            screen.settle()
            assertFalse(screen.has("Reply"))
            assertTrue("${screen.texts()}", "Something else" in screen.chosenRows())
            assertFalse("The words are still there", screen.has("Optional. Describe the problem."))
        } finally {
            screen.close()
        }
    }

    @Test
    fun nothingClaimsToBeSentWhileItIsOnTheWay() {
        val answer = CompletableDeferred<Boolean>()
        sheet({ answer.await() }, {}) {
            click("Something else")
            click("I agree to share this report with the GOAT team.")
            click("Send report")
            assertTrue("${texts()}", has("Sending report…") && !isEnabled("Sending report…") && !has("Thank you. GOAT received your report."))
            answer.complete(true)
            settle()
            assertTrue(has("Thank you. GOAT received your report."))
        }
    }

    @Test
    fun rendersTheReportInLightAndDark() {
        assumeTrue("set AND_B31_RENDER_DIR to write the renders", !System.getenv("AND_B31_RENDER_DIR").isNullOrBlank())
        for (look in listOf("notnight", "night")) {
            RuntimeEnvironment.setQualifiers("+$look")
            sheet(Inbox(works = false), {}) {
                click("False or misleading")
                type("It names a file that does not exist.")
                click("I agree to share this report with the GOAT team.")
                save("report-form-$look")
                click("Send report")
                save("report-failed-$look")
            }
            sheet(Inbox(works = true), {}) {
                click("False or misleading")
                click("I agree to share this report with the GOAT team.")
                click("Send report")
                save("report-sent-$look")
            }
        }
    }

    @Test
    fun everyReasonHasItsOwnWordsInEveryLanguage() {
        val language = Locale.getDefault()
        try {
            for (tag in listOf("en", "de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh")) {
                RuntimeEnvironment.setQualifiers("+$tag")
                val words = AiReportReason.entries.map { RuntimeEnvironment.getApplication().getString(it.label) }
                assertEquals("$tag $words", AiReportReason.entries.size, words.toSet().size)
            }
        } finally {
            Locale.setDefault(language)
        }
    }

    // ---- The first connection ----

    @Test
    fun aPhoneWithoutAComputerIsShownWhereToGetGoat() {
        for (hasDemo in listOf(true, false)) {
            val opened = mutableListOf<String>()
            val browser = object : UriHandler { override fun openUri(uri: String) { opened += uri } }
            val screen = Beta25TestScreen {
                CompositionLocalProvider(LocalUriHandler provides browser, LocalDemoModeEntry provides if (hasDemo) ({}) else null) {
                    GoatNativeTheme { Text("page"); FirstConnectionOptions(PairingRouteUiState(isFirstConnection = true)) }
                }
            }
            try {
                screen.click("Get GOAT for your computer")
                assertEquals(listOf("https://trygoat.ai/download/desktop/"), opened)
                assertEquals(hasDemo, screen.has("Explore demo"))
                assertEquals(hasDemo, screen.has("Look around with sample data. No computer needed."))
            } finally {
                screen.close()
            }
        }
    }

    // ---- Lanes L3 and L8: older messages that failed, and a chat that is loaded again by itself ----

    private class Chat : GoatBotFullService by PreviewGoatBotFullService() {
        val link = MutableStateFlow(GoatBotLink(isForeground = true, connection = 1L))
        var answer = CompletableDeferred(Unit)
        override fun observeUpdates(): Flow<Unit> = emptyFlow()
        override fun observeLink(): Flow<GoatBotLink> = link
        override suspend fun loadSavedSnapshot(): GoatBotFullSnapshot? = null
        override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> {
            answer.await()
            return M4CResult.Success(GoatBotFullFixtures.snapshot().copy(hasMoreHistory = true))
        }
        override suspend fun loadOlderHistory(): M4CResult<GoatBotFullSnapshot> = M4CResult.Failure(M4CServiceError.Offline("offline"))
    }

    @Test
    fun aLoadNobodyAskedForKeepsTheRetryOfOlderMessagesUntilItHelped() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        try {
            val service = Chat()
            val chat = GoatBotFullViewModel(service)
            // The first connection is known before the chat loads over it.
            runCurrent()
            chat.load()
            runCurrent()
            chat.loadOlderHistory()
            runCurrent()
            assertTrue(chat.uiState.value.olderHistoryFailed)
            service.answer = CompletableDeferred()
            service.link.value = service.link.value.copy(connection = 2L)
            advanceTimeBy(250)
            assertTrue("Nothing is better yet", chat.uiState.value.olderHistoryFailed)
            service.answer.complete(Unit)
            runCurrent()
            assertFalse("The connection is back", chat.uiState.value.olderHistoryFailed)
        } finally {
            Dispatchers.resetMain()
        }
    }
}
