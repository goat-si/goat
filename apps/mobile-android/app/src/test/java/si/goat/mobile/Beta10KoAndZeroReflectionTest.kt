package si.goat.mobile

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.lang.reflect.InvocationTargetException
import java.nio.charset.StandardCharsets
import java.util.Locale
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectNativeClientListenersUniFfi
import si.goat.mobile.core.ffi.DirectPenHttpMediaUniFfi
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.ffi.Wave2DirectCorePlatformUniFfi
import si.goat.mobile.core.models.NewTaskRuntimeMode
import si.goat.mobile.core.rpc.LiveGoatCoreClientRpc
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.newtask.pickerRuntimeModeToNewTaskRuntimeMode

/**
 * Beta 10 focused regression suite covering:
 * 1. Zero reflection in owned FFI/RPC production files + dual-mode `uniffiDirect`/`uniffiStub` adapters.
 * 2. Elimination of dead `{}` callbacks in `ModelPickerStageViews.kt` and full New Task picker wiring.
 * 3. High-visibility Korean localization wiring via `stringResource(R.string.*)` across
 *    `features/threads/newtask`, `features/bots/chat`, and `features/devtools`.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko")
class Beta10KoAndZeroReflectionTest {

    private fun locateAppSrcDir(): File {
        val candidates = listOf(
            File("src"),
            File("app/src"),
            File("apps/mobile-android/app/src"),
        )
        return candidates.firstOrNull { File(it, "main/java/si/goat/mobile").isDirectory }
            ?: error("Could not locate apps/mobile-android/app/src from ${File(".").absolutePath}")
    }

    private fun mainFile(relativeUnderMobile: String): File =
        File(locateAppSrcDir(), "main/java/si/goat/mobile/$relativeUnderMobile")

    private fun stripCommentsAndStrings(src: String): String {
        val out = StringBuilder(src.length)
        var i = 0
        val n = src.length
        while (i < n) {
            val c = src[i]
            val next = if (i + 1 < n) src[i + 1] else '\u0000'
            when {
                c == '/' && next == '/' -> {
                    i += 2
                    while (i < n && src[i] != '\n') i++
                }
                c == '/' && next == '*' -> {
                    i += 2
                    var depth = 1
                    while (i < n && depth > 0) {
                        if (src[i] == '/' && i + 1 < n && src[i + 1] == '*') {
                            depth++
                            i += 2
                        } else if (src[i] == '*' && i + 1 < n && src[i + 1] == '/') {
                            depth--
                            i += 2
                        } else {
                            if (src[i] == '\n') out.append('\n')
                            i++
                        }
                    }
                }
                c == '"' && i + 2 < n && src[i + 1] == '"' && src[i + 2] == '"' -> {
                    i += 3
                    while (i < n) {
                        if (src[i] == '"' && i + 2 < n && src[i + 1] == '"' && src[i + 2] == '"') {
                            i += 3
                            break
                        }
                        if (src[i] == '\n') out.append('\n')
                        i++
                    }
                    out.append("\"\"")
                }
                c == '"' -> {
                    i++
                    while (i < n && src[i] != '\n') {
                        if (src[i] == '\\') {
                            i += 2
                            continue
                        }
                        if (src[i] == '"') {
                            i++
                            break
                        }
                        i++
                    }
                    out.append("\"\"")
                }
                else -> {
                    out.append(c)
                    i++
                }
            }
        }
        return out.toString()
    }

    // ---- 1. Zero-reflection & dual-mode uniffiDirect/uniffiStub adapters ----

    @Test
    fun zeroReflection_ownedFfiAndRpcFilesContainNoReflectionAndHaveDualModeAdapters() {
        val ownedFiles = listOf(
            "core/ffi/LivePenHttp.kt",
            "core/ffi/UniFFINativeClientBridge.kt",
            "core/rpc/LiveGoatCoreClientRpc.kt",
        )
        val reflectionPattern = Regex("""\bjava\s*\.\s*lang\s*\.\s*reflect\b|\bClass\s*(?:\.|::)\s*forName\b""")
        for (rel in ownedFiles) {
            val code = stripCommentsAndStrings(mainFile(rel).readText())
            assertFalse(
                "$rel must contain zero java.lang.reflect or Class.forName references",
                reflectionPattern.containsMatchIn(code),
            )
        }

        val appSrc = locateAppSrcDir()
        val adapterPairs = listOf(
            "core/ffi/DirectPenHttpMediaUniFfi.kt",
            "core/ffi/DirectNativeClientListenersUniFfi.kt",
        )
        for (rel in adapterPairs) {
            val directFile = File(appSrc, "uniffiDirect/java/si/goat/mobile/$rel")
            val stubFile = File(appSrc, "uniffiStub/java/si/goat/mobile/$rel")
            assertTrue("Missing uniffiDirect adapter: $rel", directFile.isFile)
            assertTrue("Missing uniffiStub adapter: $rel", stubFile.isFile)
            val directCode = stripCommentsAndStrings(directFile.readText())
            val stubCode = stripCommentsAndStrings(stubFile.readText())
            assertFalse("uniffiDirect/$rel must have zero reflection", reflectionPattern.containsMatchIn(directCode))
            assertFalse("uniffiStub/$rel must have zero reflection", reflectionPattern.containsMatchIn(stubCode))
            assertTrue(
                "uniffiDirect/$rel must declare IS_DIRECT_COMPILED = true",
                directFile.readText().contains("const val IS_DIRECT_COMPILED: Boolean = true"),
            )
            assertTrue(
                "uniffiStub/$rel must declare IS_DIRECT_COMPILED = false",
                stubFile.readText().contains("const val IS_DIRECT_COMPILED: Boolean = false"),
            )
        }
    }

    @Test
    fun zeroReflection_rpcErrorFormatterUnwrapsInvocationTargetExceptionViaCause() {
        val wrapped = InvocationTargetException(IllegalStateException("outbound queue full"))
        assertEquals(
            "연결이 잠시 혼잡해요. 잠시 후 다시 시도해 주세요.",
            LiveGoatCoreClientRpc.formatUserFacingRpcTransportError(wrapped, "send_message", Locale.KOREAN),
        )
        assertEquals(
            "Connection is busy right now. Please try again in a moment.",
            LiveGoatCoreClientRpc.formatUserFacingRpcTransportError(wrapped, "send_message", Locale.US),
        )
    }

    @Test
    fun zeroReflection_penSocketDispatcherAndStubAdaptersWorkWithoutProxy() {
        assertEquals(
            "DirectPenHttpMediaUniFfi must match the active uniffiDirect/uniffiStub source set",
            Wave2DirectCorePlatformUniFfi.IS_DIRECT_COMPILED,
            DirectPenHttpMediaUniFfi.IS_DIRECT_COMPILED,
        )
        assertEquals(
            "DirectNativeClientListenersUniFfi must match the active uniffiDirect/uniffiStub source set",
            Wave2DirectCorePlatformUniFfi.IS_DIRECT_COMPILED,
            DirectNativeClientListenersUniFfi.IS_DIRECT_COMPILED,
        )
        val executor = Executors.newSingleThreadExecutor { r -> Thread(r, "beta10-dispatcher-worker") }
        try {
            val events = CopyOnWriteArrayList<String>()
            val threads = CopyOnWriteArrayList<String>()
            val binaryLatch = CountDownLatch(1)
            val closeLatch = CountDownLatch(1)
            val ranSyncOnCaller = AtomicBoolean(false)

            val dispatcher = UniFFIPenSocketProxy.Dispatcher(
                environmentId = "env-b10",
                callbackExecutor = executor,
                onAttach = { socketId, _ ->
                    threads.add(Thread.currentThread().name)
                    events.add("attach:$socketId")
                    11L
                },
                onIngest = { socketId, epoch, text, _ ->
                    threads.add(Thread.currentThread().name)
                    events.add("ingest:$socketId:$epoch:$text")
                },
                onSendRaw = { socketId, payload ->
                    threads.add(Thread.currentThread().name)
                    events.add("send:$socketId:$payload")
                },
                onClosed = { socketId, epoch, code, reason, _, _ ->
                    threads.add(Thread.currentThread().name)
                    events.add("close:$socketId:$epoch:$code:$reason")
                    closeLatch.countDown()
                },
                onInboundFrame = { socketId, text ->
                    threads.add(Thread.currentThread().name)
                    events.add("inbound:$socketId:$text")
                    binaryLatch.countDown()
                },
            )

            val framesCallerDone = CountDownLatch(1)
            Thread({
                dispatcher.onOpen("sock-b10", "Direct")
                dispatcher.onTextFrame("sock-b10", """{"type":"ping","at":"2026-12-21T00:00:00Z"}""")
                dispatcher.onBinaryFrame("sock-b10", """{"type":"cards_caught_up"}""".toByteArray(StandardCharsets.UTF_8))
                if (threads.any { it == "rust-tokio-b10" }) ranSyncOnCaller.set(true)
                framesCallerDone.countDown()
            }, "rust-tokio-b10").start()

            assertTrue(framesCallerDone.await(5, TimeUnit.SECONDS))
            assertTrue(binaryLatch.await(5, TimeUnit.SECONDS))

            val closeCallerDone = CountDownLatch(1)
            Thread({
                dispatcher.onClose("sock-b10", 1000, "done", true, null, null)
                dispatcher.onTextFrame("sock-b10", """{"type":"after_close_dropped"}""")
                if (threads.any { it == "rust-tokio-b10-close" }) ranSyncOnCaller.set(true)
                closeCallerDone.countDown()
            }, "rust-tokio-b10-close").start()

            assertTrue(closeCallerDone.await(5, TimeUnit.SECONDS))
            assertTrue(closeLatch.await(5, TimeUnit.SECONDS))
            assertFalse(ranSyncOnCaller.get())
            assertTrue(threads.isNotEmpty() && threads.all { it == "beta10-dispatcher-worker" })
            assertEquals("attach:sock-b10", events.first())
            assertTrue(events.any { it.startsWith("send:sock-b10:") && it.contains("\"pong\"") })
            assertTrue(events.any { it.startsWith("inbound:sock-b10:") && it.contains("cards_caught_up") })
            assertFalse(events.any { it.contains("after_close_dropped") })
            assertEquals("close:sock-b10:11:1000:done", events.last())
        } finally {
            executor.shutdownNow()
        }
    }

    // ---- 2. ModelPickerStageViews dead lambdas + NewTask picker wiring ----

    @Test
    fun modelPickerStageViews_noDeadEmptyLambdasAndNewTaskWiresAllCallbacks() {
        val stageViews = mainFile("features/threads/detail/ModelPickerStageViews.kt").readText()
        val forbiddenDeadLambdas = listOf(
            "onRuntimeMode = {}",
            "onEffort = {}",
            "onMode = {}",
            "onTogglePersistent = {}",
            "onToggleShowLegacy = {}",
            "onToggleManageHidden = {}",
            "onToggleHidden = {}",
        )
        for (dead in forbiddenDeadLambdas) {
            assertFalse(
                "ModelPickerStageViews.kt must not contain dead lambda `$dead`",
                stageViews.contains(dead),
            )
        }

        val newTaskSettings = mainFile("features/threads/newtask/NewTaskThreadSettingsScreen.kt").readText()
        for (requiredWiring in listOf(
            "onRuntimeMode =",
            "onEffort =",
            "onMode =",
            "onTogglePersistent =",
            "onToggleShowLegacy =",
            "onToggleManageHidden =",
            "onToggleHidden =",
            "saveHidden(",
            "loadHidden(",
        )) {
            assertTrue(
                "NewTaskThreadSettingsScreen.kt must wire `$requiredWiring`",
                newTaskSettings.contains(requiredWiring),
            )
        }

        // Behavioral verification of ModelPickerState transitions used by NewTask screens
        val option = ComposerModelOption(
            id = "gpt-5.4",
            label = "GPT-5.4",
            provider = "OpenAI",
            efforts = listOf("Low", "Medium", "High"),
            modes = listOf("Standard", "Fast", "Persistent"),
            isLegacy = false,
            isHidden = false,
        )
        val initial = ModelPickerState.open(
            ComposerSelection(
                modelId = option.id,
                modelLabel = option.label,
                effort = "Medium",
                mode = "Standard",
                runtimeMode = "Full access",
            ),
        ).openModelList()
        val updated = initial
            .chooseEffort("High", option)
            .chooseMode("Fast")
            .chooseRuntimeMode("Supervised")
            .toggleShowLegacy()
            .toggleManageHidden()
            .toggleHidden(option)
        assertEquals("High", updated.draft.effort)
        assertEquals("Fast", updated.draft.mode)
        assertEquals("Supervised", updated.draft.runtimeMode)
        assertTrue(updated.showLegacy)
        assertTrue(updated.manageHidden)
        assertTrue(updated.isHidden(option))
        assertEquals(NewTaskRuntimeMode.FULL_ACCESS, pickerRuntimeModeToNewTaskRuntimeMode("Full access"))
        assertEquals(NewTaskRuntimeMode.APPROVAL_REQUIRED, pickerRuntimeModeToNewTaskRuntimeMode("Supervised"))
        assertEquals(NewTaskRuntimeMode.AUTO_ACCEPT_EDITS, pickerRuntimeModeToNewTaskRuntimeMode("Auto-accept edits"))
        assertEquals(NewTaskRuntimeMode.AUTO, pickerRuntimeModeToNewTaskRuntimeMode("Auto"))
        assertEquals(NewTaskRuntimeMode.APPROVAL_REQUIRED, pickerRuntimeModeToNewTaskRuntimeMode("Read only"))
    }

    // ---- 3. High-visibility Korean stringResource wiring ----

    @Test
    fun koreanL10n_newtaskBotsAndDevtoolsWireExistingKoreanStringResources() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val hangulRegex = Regex("[가-힣]")

        // Verify all target existing keys resolve to Korean Hangul under ko qualifiers.
        val expectedKoreanKeys = listOf(
            // New Task
            R.string.action_new_thread,
            R.string.terminal_title,
            R.string.library_rn_cba3e832ece50257, // Files -> 파일
            R.string.palette_hint_environment,
            R.string.threads_no_project,
            R.string.a8_git_loading_branches,
            R.string.palette_add_project,
            R.string.library_rn_165511761be2855c, // Search projects -> 프로젝트 검색
            R.string.threads_no_matching_projects,
            R.string.a8_git_base_branch,
            R.string.gitwrite_branch,
            R.string.library_connected,
            R.string.fleet_connecting,
            R.string.fleet_offline,
            R.string.threads_empty_unsupported_title,
            R.string.bot_roster_retry,
            R.string.bot_roster_cancel,
            R.string.bot_roster_create,
            R.string.fleet_close,
            R.string.a8_composer_ok,
            R.string.w11f_remote_selected,
            R.string.genui_hide,
            R.string.genui_show,
            R.string.pr_status_draft,
            R.string.library_rn_bf5602410d695db3, // Discard -> 삭제
            // Bots chat
            R.string.action_dismiss,
            R.string.w11f_find_in_chat,
            R.string.w11f_find_previous_match,
            R.string.w11f_find_next_match,
            R.string.w11f_find_close,
            R.string.library_rn_1c79d42e902ff431, // Retry -> 다시 시도
            R.string.action_edit,
            R.string.library_rn_d894f6cb29f7a3ea, // Back -> 뒤로
            R.string.library_bot_65e18832d84eaf2e, // No files yet
            R.string.library_bot_2ace85ed1f3c5564, // Files every bot saved...
            R.string.library_rn_2f890e1e55af5ae5, // Memory -> 메모리
            R.string.library_rn_825e89138d612163, // Notes need a newer GOAT server.
            R.string.library_rn_540a4e91346c1781, // No notes yet
            R.string.bot_roster_show_less,
            R.string.w11f_remote_stopping_ellipsis,
            R.string.fleet_clear,
            R.string.palette_searching,
            R.string.library_rn_da49b8271b9dffa0, // Delete -> 삭제
            R.string.library_rn_762fcce45b65eea9, // Save -> 저장
            R.string.fleet_run_now,
            R.string.decisions_route_thread,
            R.string.library_rn_6d9bf91f0d4b7ba3, // Threads -> 스레드
            // DevTools
            R.string.review_inline_add_comment,
            R.string.review_inline_no_selection,
            R.string.review_inline_select_line_first,
            R.string.review_inline_comment,
            R.string.action_open,
            R.string.diff_no_changes,
            R.string.gitwrite_working_tree,
            R.string.gitwrite_commit,
            R.string.palette_review_changes,
            R.string.bot_roster_more,
            R.string.library_bot_67e51fb7f3d0c0c0, // Search files -> 파일 검색
            R.string.library_rn_eaa6c91a05d95ce7, // Refresh -> 새로고침
            R.string.rich_details_expand,
            R.string.rich_details_collapse,
            R.string.library_rn_4d9a7f5bf6e64c38, // Copy -> 복사
            R.string.terminal_new_session,
            R.string.common_active,
            R.string.terminal_kill_session,
            R.string.threads_terminals_open_new,
            R.string.rich_code_disable_line_wrap,
            R.string.terminal_clear_scrollback,
            R.string.threads_status_reconnecting,
            R.string.machines_reconnect,
        )
        for (resId in expectedKoreanKeys) {
            val resolved = context.getString(resId)
            assertTrue(
                "Expected Korean Hangul string for resId=$resId, got '$resolved'",
                hangulRegex.containsMatchIn(resolved),
            )
        }

        // Verify key high-visibility UI files wire stringResource(R.string.*)
        val expectedWiredFiles = listOf(
            "features/threads/newtask/NewTaskDraftScreen.kt" to "R.string.action_new_thread",
            "features/threads/newtask/NewTaskProjectScreen.kt" to "R.string.palette_add_project",
            "features/threads/newtask/NewTaskContextPickers.kt" to "R.string.a8_git_base_branch",
            "features/threads/newtask/NewTaskComponents.kt" to "R.string.bot_roster_cancel",
            "features/threads/newtask/NewTaskEnvironmentPicker.kt" to "R.string.palette_hint_environment",
            "features/threads/newtask/NewTaskPendingDrafts.kt" to "R.string.pr_status_draft",
            "features/bots/chat/GoatBotChatChrome.kt" to "R.string.w11f_find_in_chat",
            "features/bots/chat/GoatBotChatRows.kt" to "R.string.action_edit",
            "features/bots/chat/GoatBotChatScreen.kt" to "R.string.w11f_find_in_chat",
            "features/bots/chat/GoatBotHomeSheet.kt" to "R.string.library_bot_65e18832d84eaf2e",
            "features/bots/chat/GoatBotHomeWork.kt" to "R.string.palette_searching",
            "features/bots/chat/GoatBotRoutineControls.kt" to "R.string.library_rn_762fcce45b65eea9",
            "features/bots/chat/GoatBotRoutineRows.kt" to "R.string.fleet_run_now",
            "features/devtools/diff/DiffReviewCommentSheet.kt" to "R.string.review_inline_add_comment",
            "features/devtools/diff/DiffViewerScreen.kt" to "R.string.palette_review_changes",
            "features/devtools/diff/DiffViewerComponents.kt" to "R.string.diff_no_changes",
            "features/devtools/files/FilesBrowserScreen.kt" to "R.string.fleet_clear",
            "features/devtools/files/FilesBrowserComponents.kt" to "R.string.library_bot_67e51fb7f3d0c0c0",
            "features/devtools/terminal/TerminalScreen.kt" to "R.string.terminal_kill_session",
            "features/devtools/terminal/TerminalComponents.kt" to "R.string.terminal_new_session",
        )
        for ((rel, token) in expectedWiredFiles) {
            val text = mainFile(rel).readText()
            assertTrue("$rel must wire $token via stringResource", text.contains(token))
        }
    }
}
