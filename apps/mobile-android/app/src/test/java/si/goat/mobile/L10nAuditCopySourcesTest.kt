package si.goat.mobile

import android.app.Application
import java.io.File
import java.util.Locale
import javax.xml.parsers.DocumentBuilderFactory
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.w3c.dom.Element
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.ffi.NativeRpcOutboundFrame
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.RpcUserCopy
import si.goat.mobile.core.storage.BiometricApprovalAuthorizer
import si.goat.mobile.core.storage.BiometricAuthorizationResult
import si.goat.mobile.core.rpc.LiveGoatCoreClientRpc
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.OutboxCopy
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * The 2026-12-26 copy audit: a person never reads the name of an RPC method, an error code or the name of a Rust handle,
 * the files of the audit keep no English sentence of their own, and Korean steer copy says 추가 지시.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class L10nAuditCopySourcesTest {
    private val main = listOf(File("src/main"), File("app/src/main"), File("apps/mobile-android/app/src/main")).first { it.isDirectory }
    private fun source(path: String) = File(main, "java/si/goat/mobile/$path").readText()
    private val hangul = Regex("[가-힣]")

    private fun <T> inLocale(locale: Locale, block: () -> T): T {
        val before = Locale.getDefault()
        Locale.setDefault(locale)
        return try { block() } finally { Locale.setDefault(before) }
    }

    @Test
    fun aRefusalWithoutWordsNamesNeitherTheMethodNorTheCode() {
        for (locale in listOf(Locale.US, Locale.KOREAN, Locale.JAPANESE, Locale.GERMAN)) {
            val text = LiveGoatCoreClientRpc.formatUserFacingHostRejection("git_push", "not_found", null, locale)
            assertFalse("$locale: $text", "git_push" in text || "not_found" in text || "Host rejected" in text || "code" in text)
        }
        assertTrue(hangul in LiveGoatCoreClientRpc.formatUserFacingHostRejection("git_push", "not_found", " ", Locale.KOREAN))
        // The words of the computer are shown as they came.
        assertEquals("Branch is protected", LiveGoatCoreClientRpc.formatUserFacingHostRejection("git_push", "denied", "Branch is protected", Locale.KOREAN))
    }

    @Test
    fun aFailedSendNamesNoMethod() {
        val text = LiveGoatCoreClientRpc.formatUserFacingRpcTransportError(IllegalStateException("socket closed"), "git_push", Locale.US)
        assertFalse(text, "git_push" in text || "socket closed" in text)
    }

    /** Review round 1, P1: the log keeps the method and the class of a native error, never its message. */
    @Test
    fun aFailedSendLogsNoWordOfTheRequest() {
        val bridge = object : FakeNativeClientBridge() {
            override fun sendRpcRequest(
                environmentId: String, method: String, paramsJson: String, socketId: String, attachmentEpoch: Long,
                clientRequestId: String?, timeoutMs: Long?, sendViaPen: Boolean, nowMs: Long,
            ): NativeRpcOutboundFrame = throw IllegalStateException("token=secret-123 in $paramsJson")
        }
        val attached = LiveGoatCoreClientRuntime.AttachedSocket("env-1", "sock-1", 1L)
        val rpc = LiveGoatCoreClientRpc(bridge, { attached }, { 1_000L })
        val logged = mutableListOf<String>()
        GoatCoreLog.testSink = { _, line -> logged += line }
        val failure = try {
            runBlocking { rpc.performCanonicalRpc("env-1", "git_push", JSONObject().put("note", "private words"), "crq-2") }
        } finally {
            GoatCoreLog.testSink = null
        }
        assertTrue(failure is CoreValueResult.Failure)
        assertTrue(logged.toString(), logged.any { "git_push" in it && "IllegalStateException" in it })
        assertFalse(logged.toString(), logged.any { "secret-123" in it || "private words" in it })
        assertFalse((failure as CoreValueResult.Failure).message, "secret-123" in failure.message)
    }

    @Test
    fun aRequestWithoutAnAnswerSaysSoInThePhonesLanguageAndKeepsItsCode() {
        val bridge = FakeNativeClientBridge()
        val attached = LiveGoatCoreClientRuntime.AttachedSocket("env-1", "sock-1", 1L)
        val rpc = LiveGoatCoreClientRpc(bridge, { attached }, { 1_000L })
        val failure = inLocale(Locale.KOREAN) {
            runBlocking { rpc.performCanonicalRpc("env-1", "git_push", JSONObject(), "crq-1", timeoutMs = 20L) }
        } as CoreValueResult.Failure
        assertEquals("outcome_unknown", failure.errorCode)
        assertTrue(failure.isUnavailable)
        assertFalse(failure.message, "git_push" in failure.message || "Request '" in failure.message)
        assertTrue(failure.message, hangul in failure.message)
    }

    @Test
    fun aRefusedAnswerDoesNotRepeatTheGenericRefusal() {
        for (locale in listOf(Locale.US, Locale.KOREAN)) {
            val generic = LiveGoatCoreClientRpc.formatUserFacingHostRejection("answer_question", "x", null, locale)
            assertEquals(OutboxCopy.answerRefused(null, locale), OutboxCopy.answerRefused(generic, locale))
        }
    }

    @Test
    fun theDraftStoreNeverShowsTheNameOfItsRustHandle() {
        val surfaces = source("core/rpc/LiveGoatCoreClientSurfaces.kt")
        assertFalse(Regex("""CoreActionResult\.(Unavailable|Rejected)\("Rust """).containsMatchIn(surfaces))
        assertFalse(Regex("""CoreActionResult\.Rejected\(err\.message""").containsMatchIn(surfaces))
    }

    @Test
    fun theGenericRefusalIsKnownInEveryLanguageAndInItsOlderEnglish() {
        for (locale in listOf(Locale.US, Locale.KOREAN, Locale.JAPANESE, Locale.CHINESE, Locale.GERMAN, Locale("es"), Locale.FRENCH, Locale("pt", "BR"), Locale("ru"))) {
            assertTrue("$locale", RpcUserCopy.isRefusedWithoutReason(RpcUserCopy.refused(locale)))
        }
        assertTrue(RpcUserCopy.isRefusedWithoutReason("Host rejected 'answer_question' (code x)."))
        assertFalse(RpcUserCopy.isRefusedWithoutReason("The thread is running."))
        assertFalse(RpcUserCopy.isRefusedWithoutReason(null))
    }

    @Test
    fun theBiometricPromptOfTheInboxUsesTheTextsItIsGiven() {
        var asked: Pair<String, String>? = null
        val authorizer = MainActivity.createInboxBiometricAuthorizer(
            object : BiometricApprovalAuthorizer {
                override suspend fun authorize(title: String, subtitle: String): BiometricAuthorizationResult {
                    asked = title to subtitle
                    return BiometricAuthorizationResult.Authorized
                }
            },
            title = { "요청 승인" },
            fallbackSubtitle = { "이 호스트 요청을 승인하려면 인증하세요." },
        )
        runBlocking { authorizer.authorizeApproval(" ") }
        assertEquals("요청 승인" to "이 호스트 요청을 승인하려면 인증하세요.", asked)
        runBlocking { authorizer.authorizeApproval("git push to main") }
        assertEquals("요청 승인" to "git push to main", asked)
        assertEquals("요청 승인", koreanTexts()["l10n_bio_approve_request"])
    }

    @Test
    fun theFilesOfTheAuditKeepNoEnglishOfTheirOwn() {
        val literals = mapOf(
            "features/threads/agents/SubagentFloatingCapsule.kt" to listOf("\"Opens this turn's agents\"", "\"Force stop\"", "\"Cancel\"", "FORCE_STOP_CONFIRM_TITLE", "FORCE_STOP_CONFIRM_MESSAGE"),
            "features/threads/agents/ComposerTriggerMenu.kt" to listOf("Text(\"OK\""),
            "features/threads/detail/ThreadWorktreeSetupCard.kt" to listOf("\"Setting up worktree…\"", "\"Worktree setup failed\"", "\"Details\"", "\"Background setup\"", "\"Cancel setup\"", "\"Work locally\"", "\"Setup script output\"", "\"skipped\""),
            "features/threads/detail/ThreadSheetDestinations.kt" to listOf("\"Thread settings\"", "\"Change model\"", "\"Fork thread\"", "\"Clear session\"", "\"Queued messages\"", "\"No queued messages for this thread.\"", "\"Background work\"", "\"No background work running in this thread.\"", "Text(\"Steer\")", "Text(\"Retry\")", "Text(\"Cancel\"", "Text(\"Stop\""),
            "features/threads/detail/ThreadChildApprovals.kt" to listOf("\"Approval from \"", "\"Waiting on you: \"", "\"Open worker\""),
            "features/bots/tab/BotsRosterContent.kt" to listOf("Text(\"Unread\""),
            "features/bots/chat/GoatBotDestinations.kt" to listOf("authorize(\"Approve action\""),
            "app/MainActivity.kt" to listOf("title = \"Approve request\"", "\"Authenticate to approve this host request.\""),
        )
        val left = literals.flatMap { (path, words) -> source(path).let { text -> words.filter { it in text }.map { "$path: $it" } } }
        assertEquals(emptyList<String>(), left)
    }

    private fun koreanTexts(): Map<String, String> {
        val texts = HashMap<String, String>()
        File(main, "res/values-ko").listFiles { file -> file.extension == "xml" }.orEmpty().forEach { file ->
            val items = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file).documentElement.childNodes
            for (index in 0 until items.length) {
                val item = items.item(index) as? Element ?: continue
                if (item.tagName == "string") texts[item.getAttribute("name")] = item.textContent
            }
        }
        return texts
    }

    @Test
    fun koreanSteerCopySaysAnAddedInstruction() {
        val ko = koreanTexts()
        assertEquals("추가 지시", ko["b23t_steer"])
        assertEquals("추가 지시 · 아직 안 읽음", ko["b23t_steer_unread"])
        assertEquals("지금 추가 지시", ko["b23t_steer_now"])
        assertEquals("추가 지시로 중단됨", ko["b22t_cut_off_by_steer"])
        val steerWords = Regex("끼어들기|방향 전환")
        assertEquals(emptyList<String>(), ko.filterKeys { "steer" in it }.filterValues { steerWords in it }.keys.toList())
        val threadText = File(main, "res/values-ko/strings_b31_l1.xml").readText()
        assertFalse(threadText, "방향 전환" in threadText)
        assertFalse("방향 전환" in source("features/threads/detail/ThreadComposerBeta19Support.kt"))
    }
}
