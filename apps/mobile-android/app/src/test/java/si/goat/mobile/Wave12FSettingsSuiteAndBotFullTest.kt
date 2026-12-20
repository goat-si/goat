package si.goat.mobile

import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/**
 * Wave 12F cross-feature guards for the native Android Settings suite and GOAT Bot full chat.
 *
 * Source scans enforce the lane floors that JVM logic tests cannot see: >= 12sp text (no 11.sp literal, no 11sp
 * labelSmall style, no GoatSemanticBadge which uses it), no forbidden glyphs, 28dp borderless inset sections,
 * a borderless 18dp user bubble, ViewModel subclasses on viewModelScope, the 600-line file cap from the
 * Native Port Charter, and the account-menu entry contract (Settings opens from AccountMenuPopover, never Library).
 */
class Wave12FSettingsSuiteAndBotFullTest {

    private val featureDirs = listOf("features/settingssuite", "features/goatbotfull")

    private fun mainRoot(): File = listOf(
        File("src/main/java/si/goat/mobile"),
        File("app/src/main/java/si/goat/mobile"),
        File("apps/mobile-android/app/src/main/java/si/goat/mobile"),
    ).firstOrNull { it.isDirectory } ?: error("Android sources not found from ${File(".").absolutePath}")

    private fun featureFiles(): List<File> = featureDirs.flatMap { dir ->
        File(mainRoot(), dir).walkTopDown().filter { it.isFile && it.extension == "kt" }.toList()
    }

    private fun file(relative: String): File = File(mainRoot(), relative).also {
        assertTrue("missing ${it.path}", it.isFile)
    }

    @Test
    fun bothFeaturesExistWithScreensAndViewModels() {
        val names = featureFiles().map { it.name }.toSet()
        listOf(
            "SettingsSuiteModels.kt", "SettingsSuiteViewModel.kt", "SettingsHubScreen.kt", "SettingsSubScreens.kt",
            "GoatBotFullModels.kt", "GoatBotFullViewModel.kt", "GoatBotChatScreen.kt", "GoatBotRoutinesScreen.kt",
        ).forEach { assertTrue("expected $it in $names", it in names) }
    }

    @Test
    fun typeFloorGlyphsAndColorsHoldAcrossNewSources() {
        val forbidden = listOf(
            "11.sp literal" to Regex("""\b11\.sp\b"""),
            "labelSmall (11sp) style" to Regex("""\blabelSmall\b"""),
            "GoatSemanticBadge (labelSmall)" to Regex("""\bGoatSemanticBadge\b"""),
            "sub-12 sp literal" to Regex("""\b(?:[0-9]|10|11)(?:\.\d+)?\.sp\b"""),
            "AutoAwesome" to Regex("""AutoAwesome"""),
            "Sparkle" to Regex("""Sparkle""", RegexOption.IGNORE_CASE),
            "MagicWand / AutoFix" to Regex("""MagicWand|\bAutoFix"""),
            "Rocket icon" to Regex("""Icons\.\w+\.Rocket"""),
            "#181818" to Regex("""181818"""),
            "AI-slop emoji" to Regex("\u2728|\uD83D\uDE80|\uD83E\uDDE0|\uD83D\uDC7B"),
        )
        val hits = featureFiles().flatMap { f ->
            f.readLines().mapIndexedNotNull { i, line ->
                forbidden.firstOrNull { (_, rx) -> rx.containsMatchIn(line) }?.let { "${f.name}:${i + 1} ${it.first}" }
            }
        }
        if (hits.isNotEmpty()) fail(hits.joinToString("\n"))
    }

    @Test
    fun filesStayUnderTheCharterCap() {
        val over = featureFiles().filter { it.readLines().size > 600 }.map { "${it.name}=${it.readLines().size}" }
        assertTrue("files over 600 lines: $over", over.isEmpty())
    }

    @Test
    fun viewModelsSubclassAndroidxViewModelAndUseViewModelScope() {
        listOf("features/settingssuite/SettingsSuiteViewModel.kt", "features/goatbotfull/GoatBotFullViewModel.kt").forEach { path ->
            val text = file(path).readText()
            assertTrue("$path must import androidx.lifecycle.ViewModel", text.contains("import androidx.lifecycle.ViewModel"))
            assertTrue("$path must subclass ViewModel()", Regex(""":\s*ViewModel\(\)""").containsMatchIn(text))
            assertTrue("$path must launch on viewModelScope", text.contains("viewModelScope.launch"))
            assertTrue("$path must not take an external CoroutineScope", !text.contains("scope: CoroutineScope"))
        }
    }

    @Test
    fun settingsHubUsesBorderless28dpInsetSectionsAndAccountMenuEntry() {
        val hub = file("features/settingssuite/SettingsHubScreen.kt").readText()
        assertTrue("inset sections use GoatTokens.SheetRadius (28dp)", hub.contains("GoatTokens.SheetRadius"))
        assertTrue("entry contract names the account menu", hub.contains("AccountMenuPopover"))
        featureFiles().filter { it.path.contains("settingssuite") }.forEach { f ->
            assertTrue("${f.name}: inset sections are borderless", !f.readText().contains("BorderStroke("))
        }
    }

    @Test
    fun chatUsesFlatBotProseAndBorderless18dpUserBubble() {
        val chat = featureFiles().filter { it.path.contains("goatbotfull") && it.name.startsWith("GoatBotChat") }
            .joinToString("\n") { it.readText() }
        assertTrue("user bubble radius 18dp", Regex("""RoundedCornerShape\(\s*18\.dp\s*\)""").containsMatchIn(chat))
        assertTrue("artifact row composable present", chat.contains("fun GoatBotArtifactRow("))
        assertTrue("user bubble is borderless", !chat.contains("BorderStroke("))
    }

    @Test
    fun accountDeletionPageCarriesTheRnBlocksAndActiveRunWarning() {
        val snapshot = si.goat.mobile.features.settingssuite.SettingsSuiteFixtures.snapshot()
        val ui = si.goat.mobile.features.settingssuite.SettingsSuiteUiState().pageUi()
        val route = si.goat.mobile.features.settingssuite.SettingsRoute.ACCOUNT_DELETE
        val titles = si.goat.mobile.features.settingssuite.SettingsPages.build(route, snapshot, ui).sections.map { it.title }
        org.junit.Assert.assertEquals(listOf("Before you delete", "Permanently deleted", "Stays on your computer"), titles)
        val busy = snapshot.copy(account = snapshot.account.copy(activeRunsCount = 2))
        val busyPage = si.goat.mobile.features.settingssuite.SettingsPages.build(route, busy, ui)
        org.junit.Assert.assertEquals("2 active agent run(s) on this computer", busyPage.sections.last().title)
        org.junit.Assert.assertEquals(
            "Active runs will keep working locally, but cloud relay and remote sync will disconnect immediately.",
            busyPage.sections.last().footer,
        )
    }

    @Test
    fun interactiveIconsCarryTalkBackLabels() {
        val hits = featureFiles().flatMap { f ->
            val lines = f.readLines()
            lines.mapIndexedNotNull { i, line ->
                if (line.contains("IconButton(")) {
                    val window = lines.subList(i, minOf(lines.size, i + 14)).joinToString("\n")
                    val labelled = Regex("""contentDescription\s*=\s*(?!null)""").containsMatchIn(window) ||
                        window.contains("semantics")
                    if (labelled) null else "${f.name}:${i + 1}"
                } else {
                    null
                }
            }
        }
        assertTrue("IconButtons without a TalkBack label: $hits", hits.isEmpty())
    }
}


/**
 * Headless Light and Dark renders of every Wave 12F screen with preview data, written to
 * app/build/wave12f-evidence/ for PR evidence (Robolectric native graphics, labelled headless; the screens
 * are not reachable in the app until the trunk keeper wires them).
 */
@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [34], qualifiers = "w390dp-h844dp-xxhdpi")
@org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
class Wave12FHeadlessEvidenceRenderTest {

    private val outDir = File("build/wave12f-evidence").apply { mkdirs() }

    private fun capture(name: String, dark: Boolean, content: @androidx.compose.runtime.Composable () -> Unit) {
        val controller = org.robolectric.Robolectric.buildActivity(androidx.activity.ComponentActivity::class.java).create()
        val activity = controller.get()
        activity.setContentCompat {
            si.goat.mobile.ui.theme.GoatNativeTheme(darkTheme = dark) {
                androidx.compose.material3.Surface(
                    color = si.goat.mobile.ui.theme.GoatTheme.colors.screen,
                    modifier = androidx.compose.ui.Modifier.fillMaxSizeCompat(),
                ) { content() }
            }
        }
        controller.start().resume().visible()
        repeat(3) {
            // Advance Robolectric's virtual clock; a real sleep does not move it.
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(30))
        }
        val view = activity.window.decorView
        assertTrue("render $name has a size", view.width > 0 && view.height > 0)
        val bitmap = android.graphics.Bitmap.createBitmap(view.width, view.height, android.graphics.Bitmap.Config.ARGB_8888)
        view.draw(android.graphics.Canvas(bitmap))
        val suffix = if (dark) "dark" else "light"
        File(outDir, "headless-$name-$suffix.png").outputStream().use {
            bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it)
        }
        controller.pause().stop().destroy()
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(100))
    }

    @Test
    fun settingsHubAndEveryRouteRenderInLightAndDark() {
        val routes = listOf<si.goat.mobile.features.settingssuite.SettingsRoute?>(null) +
            si.goat.mobile.features.settingssuite.SettingsRoute.entries
        routes.forEach { route ->
            listOf(false, true).forEach { dark ->
                val vm = si.goat.mobile.features.settingssuite.SettingsSuiteViewModel(
                    si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService(),
                )
                vm.load()
                val actions = si.goat.mobile.features.settingssuite.SettingsActions(canOpen = { true }, open = {}, back = {})
                val name = "settings-" + (route?.name?.lowercase()?.replace('_', '-') ?: "hub")
                capture(name, dark) {
                    if (route == null) {
                        si.goat.mobile.features.settingssuite.SettingsHubScreen(viewModel = vm, actions = actions)
                    } else {
                        si.goat.mobile.features.settingssuite.SettingsSubScreen(viewModel = vm, route = route, actions = actions)
                    }
                }
            }
        }
    }

    @Test
    fun goatBotChatAndRoutinesRenderInLightAndDark() {
        val now = 1_766_102_400_000L
        listOf(false, true).forEach { dark ->
            val chatVm = botViewModel(now)
            capture("goatbot-chat", dark) {
                si.goat.mobile.features.goatbotfull.GoatBotChatScreen(viewModel = chatVm, onBack = {}, onOpenArtifact = { _, _ -> })
            }
            val routinesVm = botViewModel(now)
            capture("goatbot-routines", dark) { si.goat.mobile.features.goatbotfull.GoatBotRoutinesScreen(viewModel = routinesVm) }
        }
    }

    private fun botViewModel(now: Long): si.goat.mobile.features.goatbotfull.GoatBotFullViewModel {
        val vm = si.goat.mobile.features.goatbotfull.GoatBotFullViewModel(
            service = si.goat.mobile.features.goatbotfull.PreviewGoatBotFullService(
                initial = demoBotSnapshot(now),
                clock = { now },
            ),
            clock = { now },
            zone = java.time.ZoneId.of("UTC"),
            locale = java.util.Locale.US,
        )
        vm.load()
        return vm
    }

    private fun demoBotSnapshot(now: Long): si.goat.mobile.features.goatbotfull.GoatBotFullSnapshot {
        val minute = 60_000L
        return si.goat.mobile.features.goatbotfull.GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio (Office)",
            isOnline = true,
            entries = listOf(
                si.goat.mobile.features.goatbotfull.GoatBotEntry.User(
                    id = "u1", text = "Summarize what changed in the Android settings work today.",
                    createdAtMillis = now - 12 * minute,
                    delivery = si.goat.mobile.features.goatbotfull.GoatBotDelivery.READ, readTimeLabel = "9:48 AM",
                ),
                si.goat.mobile.features.goatbotfull.GoatBotEntry.Bot(
                    id = "b1",
                    text = "Three branches landed: the settings hub, the bot chat logic, and the routine list. I wrote a summary you can share.",
                    createdAtMillis = now - 11 * minute,
                ),
                si.goat.mobile.features.goatbotfull.GoatBotEntry.Artifact(
                    id = "a1", createdAtMillis = now - 11 * minute + 10_000L,
                    artifactId = "art_settings_summary", title = "Settings work summary", version = 2,
                ),
                si.goat.mobile.features.goatbotfull.GoatBotEntry.Bot(
                    id = "q1", text = "Should I open a pull request for it now?",
                    createdAtMillis = now - 10 * minute,
                    tone = si.goat.mobile.features.goatbotfull.GoatBotBotTone.QUESTION,
                    options = listOf("Open it now", "Wait for review"),
                ),
                si.goat.mobile.features.goatbotfull.GoatBotEntry.Approval(
                    id = "ap1", createdAtMillis = now - 2 * minute,
                    request = si.goat.mobile.features.goatbotfull.GoatBotApprovalRequest(
                        requestId = "req-1",
                        kind = si.goat.mobile.features.goatbotfull.GoatBotApprovalKind.COMMAND,
                        detail = "./gradlew :app:testDebugUnitTest",
                        reason = "Run the Android unit tests before opening the pull request.",
                    ),
                ),
            ),
            routines = listOf(
                si.goat.mobile.features.goatbotfull.GoatBotRoutine(
                    id = "r1", title = "Morning digest", prompt = "Summarize overnight changes.", enabled = true,
                    schedule = si.goat.mobile.features.goatbotfull.GoatBotRoutineSchedule.Calendar(
                        setOf(java.time.DayOfWeek.MONDAY, java.time.DayOfWeek.TUESDAY, java.time.DayOfWeek.WEDNESDAY,
                            java.time.DayOfWeek.THURSDAY, java.time.DayOfWeek.FRIDAY), 9, 0,
                    ),
                    nextRunAtMillis = now + 3 * 60 * minute, lastRunAtMillis = now - 24 * 60 * minute,
                    lastRunLabel = "Completed", lastFailed = false, lastError = null,
                ),
                si.goat.mobile.features.goatbotfull.GoatBotRoutine(
                    id = "r2", title = "Dependency check", prompt = "Check for outdated packages.", enabled = false,
                    schedule = si.goat.mobile.features.goatbotfull.GoatBotRoutineSchedule.Interval(30 * minute),
                    nextRunAtMillis = null, lastRunAtMillis = now - 3 * 60 * minute,
                    lastRunLabel = "Failed", lastFailed = true, lastError = "Network unavailable",
                ),
                si.goat.mobile.features.goatbotfull.GoatBotRoutine(
                    id = "r3", title = "Release webhook", prompt = "Prepare release notes.", enabled = true,
                    schedule = si.goat.mobile.features.goatbotfull.GoatBotRoutineSchedule.Webhook,
                    nextRunAtMillis = null, lastRunAtMillis = null, lastRunLabel = null, lastFailed = false, lastError = null,
                ),
            ),
        )
    }
}

private fun androidx.activity.ComponentActivity.setContentCompat(content: @androidx.compose.runtime.Composable () -> Unit) {
    setContent(content = content)
}

private fun androidx.compose.ui.Modifier.fillMaxSizeCompat(): androidx.compose.ui.Modifier =
    this.fillMaxSize()
