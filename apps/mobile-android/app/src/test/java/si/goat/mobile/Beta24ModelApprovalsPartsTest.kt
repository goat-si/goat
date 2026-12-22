package si.goat.mobile

import android.app.Activity
import androidx.activity.compose.setContent
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.util.ReflectionHelpers
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ComposerModelBlock
import si.goat.mobile.features.threads.ComposerModelDetails
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerModelTrait
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerTraitChoice
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ComposerModelPickerSheet
import si.goat.mobile.features.threads.detail.ModelPickerListRow
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.ThreadControlCoordinator
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadMessageActionKind
import si.goat.mobile.features.threads.detail.ThreadMessageActionSheetHost
import si.goat.mobile.features.threads.detail.ThreadMessageActionTarget
import si.goat.mobile.features.threads.detail.ThreadMessageActionsResolver
import si.goat.mobile.features.threads.detail.ThreadReadAloud
import si.goat.mobile.features.threads.detail.ThreadSpeechEngine
import si.goat.mobile.features.threads.detail.ThreadSpokenText
import si.goat.mobile.features.threads.detail.resolveThreadParent
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.features.usage.ModelSwitchOptionsSanitizer
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Android Beta .24 lane A5: the parts the lane adds. [Beta24ModelApprovalsTest] has what a person sees. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta24modelparts"])
class Beta24ModelApprovalsPartsTest : Beta23BranchingHarness() {
    private val thinking = ComposerModelTrait("thinking", "Thinking", default = ComposerOptionValue.Flag(true))
    private val window = ComposerModelTrait(
        "contextWindow", "Context Window", listOf(ComposerTraitChoice("200k", "200k"), ComposerTraitChoice("1m", "1M")), ComposerOptionValue.Text("200k"),
    )
    private val model = ComposerModelOption("m", "M", "Claude", emptyList(), listOf("Standard", "Fast", "Code"), "claude", details = ComposerModelDetails(listOf(thinking, window)))

    // ---- The model picker ----

    @Test
    fun aTraitSetBackToItsDefaultSendsNothing() {
        val start = ModelPickerState.open(ComposerSelection("m", "M", mode = "Code", providerInstanceId = "claude"))
        val off = start.chooseTrait(thinking, ComposerOptionValue.Flag(false))
        assertEquals(mapOf("thinking" to ComposerOptionValue.Flag(false)), off.committedSelection()?.optionSelections)
        assertNull(off.chooseTrait(thinking, ComposerOptionValue.Flag(true)).committedSelection())
        val chosen = ModelPickerState.open(off.draft).chooseTrait(thinking, ComposerOptionValue.Flag(true))
        assertEquals("The thread has it off, so on is a change", ComposerOptionValue.Flag(true), chosen.committedSelection()?.optionSelections?.get("thinking"))
        assertEquals("A value of another model does not count", ComposerOptionValue.Text("200k"), window.valueIn(mapOf("contextWindow" to ComposerOptionValue.Text("2m"))))
    }

    @Test
    fun theMenusShowTheSpeedAThreadHas() {
        fun shown(options: Map<String, ComposerOptionValue>) =
            ModelPickerState.open(ComposerSelection("m", "M", mode = "Code", optionSelections = options)).forDisplay(model)
        assertEquals("Fast", shown(mapOf("fastMode" to ComposerOptionValue.Flag(true))).draft.mode)
        assertEquals("Standard", shown(mapOf("fastMode" to ComposerOptionValue.Flag(false))).draft.mode)
        assertEquals("Standard", shown(emptyMap()).draft.mode)
        assertEquals("Not known, so nothing is claimed", "Code", shown(mapOf("serviceTier" to ComposerOptionValue.Text("tier-9"))).draft.mode)
    }

    @Test
    fun anUnavailableModelCannotBeChosenAndSaysWhy() {
        val blocked = model.copy(id = "x", label = "Signed out model", provider = "Codex", isUnavailable = true, details = ComposerModelDetails(block = ComposerModelBlock.SIGNED_OUT))
        val open = ModelPickerState.open(ComposerSelection("m", "M", providerInstanceId = "claude")).openModelList()
        assertSame(open, open.chooseModel(blocked))
        shown({
            ModelPickerListRow(
                option = blocked, marking = ModelPickerState.rowMarking(blocked, open.draft), showProviderIcon = false, isFavorite = false, isHidden = false,
                manageHidden = false, onClick = { error("It was chosen") }, onToggleHidden = {}, onToggleFavorite = {},
            )
        }) {
            assertTrue("${texts()}", hasPart("Sign in to Codex on the computer"))
            assertFalse(isEnabled("Signed out model"))
        }
    }

    @Test
    fun aCallerThatSendsNoOptionsShowsNone() = shown({
        ComposerModelPickerSheet(
            models = listOf(model), selection = ComposerSelection("m", "M", providerInstanceId = "claude"), onSelect = {}, onDismiss = {},
            initialFavoriteModelIds = emptySet(), initialHiddenModelIds = emptySet(), offersModelOptions = false,
        )
    }) { assertFalse("${texts()}", has("Thinking")) }

    @Test
    fun planGoesOnlyToAProviderThatOffersIt() {
        val catalog = LiveGoatCoreClientUsageAndCatalog(clockMs = { 1L })
        fun mode(supported: Boolean): String {
            catalog.handleProvidersFrame(env, JSONObject("""{"providers":[{"instanceId":"p","driver":"codex","enabled":true,"planMode":{"supported":$supported},"probe":{"models":[{"slug":"m","name":"M"}]}}]}"""))
            val selection = ComposerSelection("m", "M", mode = "Plan", providerInstanceId = "p")
            return catalog.buildChangeThreadParams(env, rawThread, selection, selection.copy(mode = "Code"))!!.optString("interactionMode")
        }
        assertEquals("plan", mode(supported = true))
        assertEquals("", mode(supported = false))
        catalog.clearEnvironment(env)
    }

    @Test
    fun reasoningLevelsAreReadAsTheComputerMeansThem() {
        val claude = ModelSwitchOptionsSanitizer.parseModelDescriptors(JSONObject("""{"capabilities":{"optionDescriptors":[
            {"id":"effort","type":"select","label":"Reasoning","options":[{"id":"high","label":"High"},{"id":"medium","label":"Medium","isDefault":true},{"id":"ultrathink","label":"Ultrathink"}],"promptInjectedValues":["ultrathink"]},
            {"id":"thinking","type":"boolean","label":"Thinking"}]}}"""))
        assertEquals("A level that only changes the prompt is not offered", listOf("High", "Medium"), claude.uiEffortLabels())
        assertEquals("Medium", claude.defaultEffortLabel())
        assertEquals(listOf("thinking"), claude.traits().map { it.id })
        val options = org.json.JSONArray("""[{"id":"thinking","value":true}]""")
        assertEquals("A switch is not an effort", "", ModelSwitchOptionsSanitizer.extractReasoningEffortLabel(options))
        val kept = ModelSwitchOptionsSanitizer.buildSanitizedOptions("High", "", null, mapOf("variant" to ComposerOptionValue.Text("high")))
        assertEquals("Before the catalog is here", """[{"id":"variant","value":"high"}]""", kept.toString())
    }

    // ---- The parent thread ----

    @Test
    fun everyKindOfChildFindsItsParent() {
        val ref = GoatThreadRef(env, "child")
        val workspace: WorkspaceSnapshot = BranchClient(snapshot()).workspace.value.copy(threads = emptyList())
        fun parent(meta: ThreadListItemMetadata.() -> ThreadListItemMetadata) =
            resolveThreadParent(ref, ThreadListItemMetadata("$env::child", env).meta(), workspace)?.ref
        assertEquals(GoatThreadRef(env, "p"), parent { copy(directParentThreadId = "p") })
        assertEquals("Started from the other computer", GoatThreadRef(hub, "l"), parent { copy(launchedByThreadId = "l", launchedByEnvironmentId = hub) })
        assertNull("A computer this phone does not know", parent { copy(rawLaunchedByThreadId = "l", rawLaunchedByEnvironmentId = "node-x") })
        assertEquals("Moved under another thread in the list", GoatThreadRef(env, "g"), parent { copy(launchedByThreadId = "g") })
        assertNull("It has Back to main thread", parent { copy(sideChatOfThreadId = "p", directParentThreadId = "p") })
        assertNull(parent { copy(directParentThreadId = "child") })
        assertNull(parent { this })
    }

    /** What the host writes on a card (core/fork/coordinator.rs): a plain fork has neither a parent nor a launch source. */
    @Test
    fun aForkLeadsBackToItsSource() {
        fun meta(card: String) = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = env, scopedId = "$env::child", cardEnvId = env, projectNames = emptyMap(), projectRootsById = emptyMap(),
            obj = JSONObject(card), nowMs = 1L,
        )
        fun parent(card: String) = resolveThreadParent(GoatThreadRef(env, "child"), meta(card), BranchClient(snapshot()).workspace.value)?.ref?.threadId
        assertEquals("src", parent("""{"id":"child","kind":"user","forkedFrom":{"threadId":"src","seq":4,"runId":"r1"}}"""))
        assertEquals("The parent comes first", "p", parent("""{"id":"child","kind":"user","forkedFrom":{"threadId":"src","seq":4},"parent":{"threadId":"p"}}"""))
        assertEquals("Then who started it", "l", parent("""{"id":"child","kind":"user","forkedFrom":{"threadId":"src","seq":4},"launchedBy":{"kind":"launch","threadId":"l"}}"""))
        assertNull(parent("""{"id":"child","kind":"user","forkedFrom":null}"""))
    }

    // ---- Reading aloud ----

    private class FakeEngine : ThreadSpeechEngine {
        val log = mutableListOf<String>()
        var onEnd: () -> Unit = {}
        var onError: () -> Unit = {}
        override fun speak(chunks: List<String>, locale: Locale, onEnd: () -> Unit, onError: () -> Unit) {
            log += "${locale.toLanguageTag()}: ${chunks.joinToString("|")}"
            this.onEnd = onEnd
            this.onError = onError
        }
        override fun stop() { log += "stop" }
        override fun release() { log += "release" }
    }

    @Test
    fun oneMessageIsReadAtATime() {
        val engine = FakeEngine()
        val reader = ThreadReadAloud(engine)
        val here = Any()
        reader.read(here, "a", "Hello.", Locale.US, "Code.")
        val endOfA = engine.onEnd
        assertEquals("a", reader.state.value.readingKey)
        reader.read(here, "b", "안녕하세요", Locale.US, "Code.")
        endOfA()
        assertEquals("The end of the first one does not end the second", "b", reader.state.value.readingKey)
        reader.stop()
        assertNull(reader.state.value.readingKey)
        engine.onError()
        assertNull("Stopped is not failed", reader.state.value.failedKey)
        reader.read(here, "c", "Again.", Locale.US, "Code.")
        engine.onError()
        assertEquals("c", reader.state.value.failedKey)
        reader.failureShown()
        assertNull(reader.state.value.failedKey)
        reader.read(here, "d", "More.", Locale.US, "Code.")
        reader.leave(Any())
        assertEquals("Another thread that closes does not stop this one", "d", reader.state.value.readingKey)
        reader.leave(here)
        assertNull("Leaving the thread stops it", reader.state.value.readingKey)
        assertEquals(listOf("stop", "release"), engine.log.takeLast(2))
        assertEquals(listOf("en-US: Hello.", "ko-KR: 안녕하세요", "en-US: Again.", "en-US: More."), engine.log.filter { ':' in it })
    }

    @Test
    fun aReadingOutlivesARebuiltScreenAndEndsWithTheThread() {
        val reader = ThreadReadAloud(FakeEngine())
        val scope = CoroutineScope(SupervisorJob())
        val item = ThreadFeedItem("a", ThreadMessageKind.ASSISTANT, "", "Hi", "now")
        var root: RootForTest? = null
        fun MainActivity.showThread(thread: String) = setContent {
            root = LocalView.current as RootForTest
            // Built anew with the activity, as in the workspace pane.
            val actions = ThreadFeedActions(
                onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
                onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null,
                controlCoordinator = ThreadControlCoordinator(thread, env, PreviewGoatCoreClient(), scope) {},
            )
            GoatNativeTheme { ThreadMessageActionSheetHost(ThreadMessageActionTarget("a", item, isUser = false, "Hi", null), actions, { _, _ -> }, {}, reader) }
        }
        fun ui() = Ui(requireNotNull(root)).apply { settle() }
        fun close(activity: ActivityController<MainActivity>) { activity.pause().stop().destroy(); settle() }
        var activity = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            activity.get().showThread("$env::one")
            settle()
            ui().press("Read aloud")
            assertEquals("a", reader.state.value.readingKey)
            ReflectionHelpers.setField(Activity::class.java, activity.get(), "mChangingConfigurations", true)
            close(activity)
            activity = Robolectric.buildActivity(MainActivity::class.java).setup()
            activity.get().showThread("$env::one")
            settle()
            assertTrue("${ui().texts()}", ui().has("Stop reading"))
            assertEquals("Turning the phone does not stop it", "a", reader.state.value.readingKey)
        } finally {
            close(activity)
            scope.cancel()
        }
        assertNull("Leaving the thread does", reader.state.value.readingKey)
    }

    @Test
    fun theMenuStopsAReading() {
        val item = ThreadFeedItem("a", ThreadMessageKind.ASSISTANT, "", "Hi", "now")
        fun menu(isReadingThis: Boolean) = ThreadMessageActionsResolver.actionsForAssistantMessage(
            item, "Hi", canOperate = false, canFork = false, canPreCompactFork = false, canSwitchBranch = false, canQuote = false,
            canReadAloud = !isReadingThis, isReadingAny = true,
        )
        assertEquals(ThreadMessageActionKind.STOP_READING, menu(isReadingThis = true).first())
        assertFalse(ThreadMessageActionKind.READ_ALOUD in menu(isReadingThis = true))
        assertTrue(ThreadMessageActionKind.READ_ALOUD in menu(isReadingThis = false))
    }

    @Test
    fun aVoiceSaysTheTextAndNotTheMarkdown() {
        fun said(markdown: String) = ThreadSpokenText.of(markdown, "Code omitted.")
        assertEquals("Result It works.", said("## Result\n\n- [x] It **works**."))
        assertEquals("Run Array<string> now", said("Run `Array<string>` now"))
        assertEquals("Before Code omitted. After", said("Before\n```kotlin\nval a = 1\n```\nAfter"))
        assertEquals("A nested fence stays inside", "Code omitted. End", said("````\n```\ncode\n```\n````\nEnd"))
        assertEquals("See the docs and", said("See [the docs](https://a.b/c) and https://x.y/z?q=1"))
        assertEquals("Name, Size a, 1", said("| Name | Size |\n|---|---|\n| a | 1 |"))
        assertEquals("snake_case_name stays", said("snake_case_name stays"))
        assertEquals("", said("---\n\n"))
        assertEquals("Build status", said("[![Build status](https://ci/x.svg)](https://ci)"))
    }

    @Test
    fun hostileTextDoesNotHoldUpTheScreen() {
        val lines = listOf("|" + "-".repeat(60_000) + "x", "[".repeat(60_000), "[a](".repeat(15_000), "[^".repeat(30_000), "`a".repeat(30_000), "<a".repeat(30_000), "*a".repeat(30_000), "- ".repeat(30_000) + "x", "> ".repeat(30_000) + "x", "_".repeat(60_000), "`".repeat(60_000), "a" + "`".repeat(60_000))
        val start = System.nanoTime()
        lines.forEach { ThreadSpokenText.chunks(ThreadSpokenText.of(it, "Code.")) }
        val seconds = (System.nanoTime() - start) / 1e9
        assertTrue("It took $seconds s", seconds < 10)
    }

    @Test
    fun longTextsAreReadInPieces() {
        val text = (1..80).joinToString(" ") { "Sentence number $it is here." }
        val pieces = ThreadSpokenText.chunks(text, limit = 200)
        assertTrue(pieces.all { it.length <= 200 && it.endsWith(".") })
        assertEquals(text, pieces.joinToString(" "))
        val emoji = "😀".repeat(150)
        val split = ThreadSpokenText.chunks(emoji, limit = 101)
        assertEquals(emoji, split.joinToString(""))
        assertTrue("No emoji is cut in half", split.none { it.first().isLowSurrogate() })
    }

    @Test
    fun theVoiceFollowsTheScriptOfTheText() {
        assertEquals("ko-KR", ThreadSpokenText.locale("빌드가 통과했습니다 (build)", Locale.US).toLanguageTag())
        assertEquals("ja-JP", ThreadSpokenText.locale("ビルドが通りました", Locale.US).toLanguageTag())
        assertEquals("zh-CN", ThreadSpokenText.locale("构建已经通过", Locale.US).toLanguageTag())
        assertEquals("en-US", ThreadSpokenText.locale("The build passed", Locale.KOREA).toLanguageTag())
        assertEquals("de-DE", ThreadSpokenText.locale("Der Build ist fertig", Locale.GERMANY).toLanguageTag())
    }
}
