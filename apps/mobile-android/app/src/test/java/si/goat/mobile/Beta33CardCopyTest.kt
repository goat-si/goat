package si.goat.mobile

import android.app.Application
import androidx.compose.runtime.Composable
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.w3c.dom.Element
import javax.xml.parsers.DocumentBuilderFactory
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.detail.ComposerCompactModelTrigger
import si.goat.mobile.features.threads.detail.PickerEffortRail
import si.goat.mobile.features.threads.detail.ThreadHandoffHumanDetails
import si.goat.mobile.features.threads.detail.ThreadHandoffTargetKind
import si.goat.mobile.features.threads.detail.ThreadHumanHandoffCard
import si.goat.mobile.features.threads.detail.ThreadPendingApprovalCard
import si.goat.mobile.features.threads.detail.ThreadPendingHandoffRequest
import si.goat.mobile.features.threads.detail.ThreadPendingRequestPager
import si.goat.mobile.features.threads.detail.ThreadProposedPlanCard
import si.goat.mobile.features.threads.detail.ThreadUsageLimitRecoveryCard
import si.goat.mobile.features.threads.detail.ThreadUsageLimitRecoveryModel
import si.goat.mobile.features.threads.detail.usageLimitContext
import si.goat.mobile.features.threads.resolveApprovalPresentation

/** AND-B33-L5: the cards, the model picker and the TalkBack labels speak the phone's language. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class Beta33CardCopyTest {
    private val languages = listOf("ko", "ja", "zh", "de", "es", "fr", "pt-BR", "ru")

    private fun shown(language: String, content: @Composable () -> Unit, check: Beta25TestScreen.(Beta33Words) -> Unit) {
        // The language of the whole phone, so a dialog has it too.
        RuntimeEnvironment.setQualifiers("+" + if (language == "pt-BR") "pt-rBR" else language)
        val screen = Beta25TestScreen { GoatNativeTheme { content() } }
        try { screen.check(Beta33Words(screen.activity.resources)) } finally { screen.close() }
    }

    /** Words with Latin letters that the content under test may show in any language. */
    private fun Beta25TestScreen.assertNoEnglish(language: String, vararg allowed: String) {
        if (language !in listOf("ko", "ja", "zh", "ru")) return
        val left = texts().filterNot { text -> allowed.any { it == text } }
            .filter { Regex("[A-Za-z]{2,}").containsMatchIn(it.replace(Regex("GOAT|ChatGPT|chatgpt\\.com|Slack|plan\\.md"), "")) }
        assertEquals("English in $language", emptyList<String>(), left)
    }

    private fun handoff(kind: ThreadHandoffTargetKind, opened: Boolean = false, details: ThreadHandoffHumanDetails? = null) =
        ThreadPendingHandoffRequest("r", "t", "env", title = "1", targetKind = kind, opened = opened, humanDetails = details, allowsDecline = true)

    @Test fun theHandoffCard() {
        for (language in languages) for (kind in ThreadHandoffTargetKind.entries) {
            shown(language, { ThreadHumanHandoffCard(handoff(kind), true, isOffline = true, responding = false, {}, {}, {}, {}) }) { words ->
                assertNoEnglish(language, "1")
                assertTrue("${texts()}", has(words[R.string.inbox_handoff_review]) && has(words[R.string.inbox_queue_decline]))
            }
        }
        val human = ThreadHandoffHumanDetails("The agent's workspace", "SHA256", "https://example.com", "482913", "ssh")
        for (language in languages) {
            val app = handoff(ThreadHandoffTargetKind.OTHER, opened = true, details = human).copy(isAppRequest = true, apps = listOf("Slack"), responseCapability = RequestResponseCapability.entries.first { it != RequestResponseCapability.LIVE })
            shown(language, { ThreadHumanHandoffCard(app, false, false, false, {}, {}, {}, {}, onAllowAlways = {}) }) { words ->
                assertNoEnglish(language, "1", "SHA256", "ssh")
                assertTrue("TalkBack: ${texts()}", has(words[R.string.b33_code_hidden]))
            }
        }
    }

    @Test fun aHandoffWithoutATitleHasOneInThePhonesLanguage() {
        for (language in languages) for (title in listOf("Finish a step", "Handoff requested", "Sign in required")) shown(language, {
            ThreadHumanHandoffCard(handoff(ThreadHandoffTargetKind.OTHER).copy(title = title), true, false, false, {}, {}, {}, {})
        }) { assertFalse("$language $title", has(title)) }
    }

    @Test fun theApprovalCard() {
        val kinds = ProviderRequestKind.entries.map { PendingApproval("r", it) } +
            listOf("Sign in", "Computer use paused", "Computer use permission", "Computer use").map { PendingApproval("r", ProviderRequestKind.COMMAND, appName = it) }
        for (language in languages) for (request in kinds) for (closed in listOf(false, true)) {
            val gone = request.copy(responseCapability = if (closed) RequestResponseCapability.entries.first { it != RequestResponseCapability.LIVE } else RequestResponseCapability.LIVE)
            shown(language, { ThreadPendingApprovalCard(gone, resolveApprovalPresentation(gone), false, responding = true, closed = closed, onRespond = {}) }) { assertNoEnglish(language) }
        }
        shown("ko", { ThreadPendingApprovalCard(kinds.first().copy(computerUseApp = "Cancel"), resolveApprovalPresentation(kinds.first().copy(computerUseApp = "Cancel")), true, false, false, {}) }) {
            assertTrue("the name of an app stays: ${texts()}", has("Cancel"))
        }
        shown("ko", { ThreadPendingRequestPager(0, 3, "x", {}, {}) }) { assertTrue(has("이전 요청") && has("다음 요청")) }
    }

    @Test fun thePlanCard() {
        for (language in languages) {
            shown(language, {
                ThreadProposedPlanCard("1\n".repeat(30), true, "/w", false, { CoreActionResult.Accepted }, { CoreActionResult.Accepted }, { CoreActionResult.Rejected("Workspace path is unavailable.") }, {})
            }) { words ->
                assertNoEnglish(language)
                assertTrue(has(words[R.string.b33_plan_copy]) && has(words[R.string.b33_plan_proposed]))
                click(words[R.string.b33_plan_expand])
                click(words[R.string.b33_plan_revise])
                assertNoEnglish(language)
                click(words[R.string.b33_plan_reject])
                assertTrue("${texts()}", has(words[R.string.b24f_plan_rejected]))
                click(words[R.string.b33_plan_save_workspace])
                assertNoEnglish(language)
                click(words[R.string.action_save])
                assertTrue("${texts()}", has(words[R.string.b33_plan_no_workspace]))
            }
        }
    }

    @Test fun aLimitWithoutResetNamesNoTimeThatIsNotShown() {
        assertEquals("The provider did not say when this limit resets.", usageLimitContext(HOST_UNSAID))
        assertEquals("Codex: limit until Monday", usageLimitContext("Codex: limit until Monday"))
    }

    @Test fun theUsageLimitCard() {
        val limit = ThreadUsageLimitRecoveryModel("r", "run", "t", "env", "Usage limit reached.", canSchedule = true)
        val shapes = listOf(
            limit, limit.copy(resetUnknown = true, snoozed = true), limit.copy(resetAt = "10:00", isChatGptLimit = true),
            limit.copy(isChatGptLimit = true, isWorkspaceLimit = true),
            limit.copy(summary = usageLimitContext(HOST_UNSAID), resetUnknown = true),
        )
        for (language in languages) for (shape in shapes) shown(language, { ThreadUsageLimitRecoveryCard(shape, true, false, {}, {}, onToggleSnooze = {}) }) { words ->
            assertNoEnglish(language)
            if (shape.isWorkspaceLimit) {
                click(words[R.string.b33_limit_copy])
                assertTrue(has(words[R.string.b33_limit_copied]))
                val clip = activity.getSystemService(android.content.ClipboardManager::class.java).primaryClip!!.getItemAt(0).text.toString()
                assertEquals(words[R.string.b33_limit_request], clip)
            }
        }
    }

    @Test fun theReasoningLevels() {
        val steps = listOf("Minimal", "Low", "Medium", "High", "Extra High", "Max", "Ultra")
        for (language in languages) shown(language, { PickerEffortRail(steps, "High") {} }) { assertNoEnglish(language) }
        shown("en", { PickerEffortRail(steps, "High") {} }) { assertEquals(listOf("Min", "Low", "Med", "High", "Extra", "Max", "Ultra"), texts()) }
        shown("en", { PickerEffortRail(listOf("Low", "Medium", "High"), "High") {} }) { assertEquals(listOf("Low", "Medium", "High"), texts()) }
        shown("ko", { PickerEffortRail(listOf("Low", "Turbo"), "Low") {} }) { assertEquals("a level this app does not know stays", listOf("낮음", "Turbo"), texts()) }
        // The composer says the same word as the picker.
        val model = ComposerModelOption(id = "m", label = "1", provider = "OpenAI", efforts = steps, modes = emptyList())
        shown("ko", { ComposerCompactModelTrigger(ComposerSelection("m", "1", effort = "High"), model, true, {}, expanded = true) }) {
            assertTrue("${texts()}", texts().any { "높음" in it } && texts().none { "High" in it })
        }
    }

    @Test fun theSharedControls() = shown("ko", { GoatSearchField("a", "b", {}) }) { assertTrue(has("검색어 지우기")) }

    /** Nothing in these files may be drawn or read out in English on every phone. */
    @Test fun noControlOfTheseFilesHasAFixedEnglishWord() {
        val fixed = Regex("""(?:Text\(|\btext = |contentDescription = |stateDescription = |placeholder = |\blabel = |paneTitle = |\?: |, )(?:if \([^)]*\) )?"[A-Z][a-z]+""")
        val files = listOf(
            "features/threads/detail/ThreadHumanHandoffCard.kt", "features/threads/detail/ThreadPendingApprovalCard.kt", "features/threads/detail/ThreadProposedPlanCard.kt",
            "features/threads/detail/ThreadUsageLimitRecoveryCard.kt", "features/threads/detail/ThreadPendingRequestSlot.kt", "features/threads/detail/ModelPickerState.kt",
            "features/threads/detail/ThreadComposerSheets.kt", "designsystem/components/GoatMenu.kt", "designsystem/components/GoatCommonComponents.kt",
            "navigation/GoatDetentSheet.kt", "features/bots/chat/GoatBotChatScreen.kt", "features/demo/DemoModeScreen.kt", "features/demo/DemoModePages.kt",
        )
        val left = files.flatMap { name ->
            File("src/main/java/si/goat/mobile/$name").readLines().filterNot { it.trim().startsWith("*") || it.trim().startsWith("//") || it.trim().startsWith("/*") }
                .filter { fixed.containsMatchIn(it) }.map { "$name: ${it.trim()}" }
        }
        assertEquals(emptyList<String>(), left)
    }

    @Test fun everyNewWordIsTranslatedNineTimes() {
        fun read(folder: String) = File("src/main/res/$folder/strings_b33_l5.xml").let { file ->
            val nodes = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file).getElementsByTagName("string")
            (0 until nodes.length).map { nodes.item(it) as Element }.associate { it.getAttribute("name") to it.textContent }
        }
        val english = read("values")
        assertTrue(english.size > 90)
        for (folder in listOf("values-ko", "values-ja", "values-zh", "values-de", "values-es", "values-fr", "values-pt-rBR", "values-ru")) {
            val words = read(folder)
            assertEquals(folder, english.keys, words.keys)
            for ((key, text) in words) {
                assertTrue("$folder $key", text.isNotBlank())
                val slot = Regex("""%\d\$[sd]|\{\w+\}""")
                assertEquals("$folder $key has other placeholders", slot.findAll(english.getValue(key)).map { it.value }.sorted().toList(), slot.findAll(text).map { it.value }.sorted().toList())
                assertEquals("$folder $key has other lines", english.getValue(key).split("\\n").size, text.split("\\n").size)
                if (folder in listOf("values-ko", "values-ja", "values-zh", "values-ru")) assertFalse("$folder $key is English", text == english.getValue(key))
            }
        }
    }
}

internal class Beta33Words(private val resources: android.content.res.Resources) {
    operator fun get(id: Int): String = resources.getString(id)
}

/** USAGE_LIMIT_RESET_UNKNOWN_CONTEXT of goat2-host-ports. */
private const val HOST_UNSAID = "The provider did not say when this limit resets; GOAT checks again at the time shown."
