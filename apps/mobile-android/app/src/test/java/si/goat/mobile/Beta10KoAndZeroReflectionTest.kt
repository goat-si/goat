package si.goat.mobile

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
 * Beta 10 focused behavioral regression suite covering:
 * 1. RPC error formatting cause unwrapping and Pen socket off-thread dispatcher without reflection proxies.
 * 2. ModelPickerState transitions and New Task runtime mode mapping.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta10KoAndZeroReflectionTest {

    // ---- 1. Zero-reflection RPC error formatting & Pen socket dispatcher ----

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

    // ---- 2. ModelPickerState transitions & NewTask runtime mode mapping ----

    @Test
    fun modelPickerState_transitionsAndRuntimeModeMapping() {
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
}
