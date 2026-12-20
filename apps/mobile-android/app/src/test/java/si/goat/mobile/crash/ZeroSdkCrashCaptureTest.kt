package si.goat.mobile.crash

import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.nio.file.Files
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ZeroSdkCrashCaptureTest {

    private lateinit var tempRoot: File
    private lateinit var storeDir: File

    @Before
    fun setUp() {
        tempRoot = Files.createTempDirectory("goat-crash-capture-test").toFile()
        storeDir = File(tempRoot, "crash-reports")
    }

    @After
    fun tearDown() {
        tempRoot.deleteRecursively()
    }

    @Test
    fun chainsUncaughtExceptionHandlerAndAlwaysDelegatesInFinally() {
        val delegated = AtomicReference<Pair<String, Throwable>?>(null)
        val priorHandler = Thread.UncaughtExceptionHandler { thread, throwable ->
            delegated.set(thread.name to throwable)
        }
        val fakeSlot = FakeDefaultHandlerAccessor(priorHandler)
        val clock = AtomicLong(1_700_000_000_000L)
        val store = AtomicBoundedCrashStore(storeDirProvider = { storeDir })
        val optIn = InMemoryCrashOptInStore()
        val manager = CrashCaptureManager(
            store = store,
            optInStore = optIn,
            appVersion = "2.1.0",
            appBuild = "42",
            clock = { clock.get() },
            defaultHandlerAccessor = fakeSlot,
        )

        assertTrue(manager.install())
        val boom = IllegalStateException("Boom with Bearer secret_token_abc123 at /data/user/0/si.goat.goat2.native/db.sqlite")
        val installed = fakeSlot.get()
        assertNotNull(installed)

        installed!!.uncaughtException(Thread.currentThread(), boom)

        // Prior handler MUST always receive the uncaught exception.
        val received = delegated.get()
        assertNotNull("Previous UncaughtExceptionHandler must be delegated to", received)
        assertEquals(Thread.currentThread().name, received?.first)
        assertTrue(received?.second === boom)

        // Redacted report must be persisted atomically with zero .tmp residue.
        val summaries = manager.listPendingReports()
        assertEquals(1, summaries.size)
        assertEquals(CrashKind.UNCAUGHT_EXCEPTION, summaries.single().kind)
        assertEquals("java.lang.IllegalStateException", summaries.single().exceptionClass)
        val tmpFiles = storeDir.listFiles { f -> f.name.endsWith(".tmp") }.orEmpty()
        assertTrue("No temp files may remain after atomic rename", tmpFiles.isEmpty())

        // Opt-in is OFF by default; enabling opt-in allows inspecting redacted JSON.
        assertEquals(CrashExportResult.OptInRequired, manager.exportRedactedReport(summaries.single().id))
        manager.setOptIn(true)
        val exported = manager.exportRedactedReport(summaries.single().id)
        assertTrue(exported is CrashExportResult.Exported)
        val json = (exported as CrashExportResult.Exported).redactedJson
        assertFalse(json.contains("secret_token_abc123"))
        assertFalse(json.contains("/data/user/0/si.goat.goat2.native/db.sqlite"))

        manager.uninstall()
        assertTrue("Uninstall must restore prior handler when still active", fakeSlot.get() === priorHandler)
    }

    @Test
    fun delegatesToPreviousHandlerEvenWhenStoreThrowsDuringCrash() {
        val delegatedCount = AtomicInteger(0)
        val priorHandler = Thread.UncaughtExceptionHandler { _, _ -> delegatedCount.incrementAndGet() }
        val fakeSlot = FakeDefaultHandlerAccessor(priorHandler)
        val brokenStore = AtomicBoundedCrashStore(
            storeDirProvider = { throw IllegalStateException("disk unavailable") },
        )
        val manager = CrashCaptureManager(
            store = brokenStore,
            optInStore = InMemoryCrashOptInStore(),
            appVersion = "2.1.0",
            appBuild = "42",
            defaultHandlerAccessor = fakeSlot,
        )

        assertTrue(manager.install())
        fakeSlot.get()!!.uncaughtException(Thread.currentThread(), OutOfMemoryError("simulated"))
        assertEquals(1, delegatedCount.get())
    }

    @Test
    fun installIsZeroDiskIoAndIdempotentAndUnwrapsExistingGoatHandler() {
        val storeProviderCalls = AtomicInteger(0)
        val optInCalls = AtomicInteger(0)
        val priorHandler = Thread.UncaughtExceptionHandler { _, _ -> }
        val fakeSlot = FakeDefaultHandlerAccessor(priorHandler)

        val trackingOptIn = object : CrashOptInStore {
            override fun isOptedIn(): Boolean {
                optInCalls.incrementAndGet()
                return false
            }

            override fun setOptIn(enabled: Boolean) {
                optInCalls.incrementAndGet()
            }
        }
        val manager1 = CrashCaptureManager(
            store = AtomicBoundedCrashStore(storeDirProvider = {
                storeProviderCalls.incrementAndGet()
                storeDir
            }),
            optInStore = trackingOptIn,
            appVersion = "2.1.0",
            appBuild = "42",
            defaultHandlerAccessor = fakeSlot,
        )

        assertTrue(manager1.install())
        assertTrue(manager1.install()) // idempotent
        assertEquals("install() must not touch store directory on main thread", 0, storeProviderCalls.get())
        assertEquals("install() must not touch SharedPreferences on main thread", 0, optInCalls.get())

        // Installing a second manager (e.g. across Robolectric tests) must unwrap the first Goat handler
        // rather than nesting arbitrarily deep chains.
        val manager2 = CrashCaptureManager(
            store = AtomicBoundedCrashStore(storeDirProvider = { storeDir }),
            optInStore = InMemoryCrashOptInStore(),
            appVersion = "2.1.0",
            appBuild = "42",
            defaultHandlerAccessor = fakeSlot,
        )
        assertTrue(manager2.install())
        manager2.uninstall()
        assertTrue("Unwrapping must restore original non-Goat prior handler", fakeSlot.get() === priorHandler)
    }

    @Test
    fun enforcesAtomicBoundedFiveReportRingEvictionAnd64KiBSizeCap() {
        val store = AtomicBoundedCrashStore(
            storeDirProvider = { storeDir },
            config = CrashCaptureConfig(maxReports = 5, maxReportBytes = 64 * 1024),
        )
        val optIn = InMemoryCrashOptInStore(initialOptIn = true)
        val clock = AtomicLong(1_700_000_000_000L)
        val manager = CrashCaptureManager(
            store = store,
            optInStore = optIn,
            appVersion = "2.1.0",
            appBuild = "42",
            clock = { clock.get() },
            defaultHandlerAccessor = FakeDefaultHandlerAccessor(null),
        )

        // Write 8 reports; the oldest 3 must be evicted leaving exactly 5 newest reports.
        val hugePayload = "A".repeat(120_000)
        for (i in 1..8) {
            clock.set(1_700_000_000_000L + i * 1_000L)
            val err = RuntimeException("crash-$i $hugePayload")
            manager.recordThrowableForDiagnostics(Thread.currentThread(), err)
        }

        val jsonFiles = storeDir.listFiles { f -> f.isFile && f.name.endsWith(".json") }.orEmpty()
        assertEquals("Store must retain at most 5 report files", 5, jsonFiles.size)
        for (file in jsonFiles) {
            val size = file.length()
            assertTrue("Each report file must be <= 64 KiB, got $size", size <= 64L * 1024L)
            // Must remain valid JSON after truncation.
            val parsed = JSONObject(file.readText(Charsets.UTF_8))
            assertTrue("Oversized report must be marked truncated", parsed.getBoolean("truncated"))
        }

        val pending = manager.listPendingReports()
        assertEquals(5, pending.size)
        // Newest-first ordering: timestamps 8, 7, 6, 5, 4.
        assertEquals(
            listOf(8L, 7L, 6L, 5L, 4L).map { 1_700_000_000_000L + it * 1_000L },
            pending.map { it.timestampMs },
        )
    }

    @Test
    fun enforcesStrictOptInDefaultOffGateAndClearAllReverseState() {
        val store = AtomicBoundedCrashStore(storeDirProvider = { storeDir })
        val optIn = InMemoryCrashOptInStore()
        val manager = CrashCaptureManager(
            store = store,
            optInStore = optIn,
            appVersion = "2.1.0",
            appBuild = "42",
            clock = { 1_700_000_000_000L },
            defaultHandlerAccessor = FakeDefaultHandlerAccessor(null),
        )

        // Default opt-in MUST be false.
        assertFalse(manager.isOptedIn())
        manager.recordThrowableForDiagnostics(Thread.currentThread(), RuntimeException("boom"))
        val pending = manager.listPendingReports()
        assertEquals(1, pending.size)

        // Export refused while opted out.
        assertEquals(CrashExportResult.OptInRequired, manager.exportRedactedReport())
        assertEquals(CrashExportResult.OptInRequired, manager.exportRedactedReport(pending.single().id))

        // Opt-in enables export.
        manager.setOptIn(true)
        assertTrue(manager.isOptedIn())
        val exported = manager.exportRedactedReport()
        assertTrue(exported is CrashExportResult.Exported)

        // Turning opt-in back OFF immediately blocks export again even with reports still on disk.
        manager.setOptIn(false)
        assertFalse(manager.isOptedIn())
        assertEquals(CrashExportResult.OptInRequired, manager.exportRedactedReport())

        // Path traversal ID is rejected cleanly even when opted in.
        manager.setOptIn(true)
        assertEquals(CrashExportResult.NotFound, manager.exportRedactedReport("../secret"))
        assertEquals(CrashExportResult.NotFound, manager.exportRedactedReport("a/b"))

        // Reverse state: clearAllReports deletes all persisted files and leaves empty store.
        val deleted = manager.clearAllReports()
        assertTrue(deleted >= 1)
        assertTrue(manager.listPendingReports().isEmpty())
        assertEquals(CrashExportResult.NotFound, manager.exportRedactedReport())
        assertTrue(storeDir.listFiles().orEmpty().isEmpty())
    }

    @Test
    fun toleratesCorruptAndOversizedFilesWithoutCrashingAndCleansOnClearAll() {
        storeDir.mkdirs()
        // 1. Truncated/malformed JSON
        File(storeDir, "crash-corrupt-1.json").writeText("{not valid json", Charsets.UTF_8)
        // 2. Valid JSON missing required fields / wrong schema
        File(storeDir, "crash-corrupt-2.json").writeText("""{"schemaVersion":99,"id":"bad"}""", Charsets.UTF_8)
        // 3. Oversized file (> 64 KiB) that must be rejected before loading into memory
        File(storeDir, "crash-oversized.json").writeBytes(ByteArray(70 * 1024) { 'x'.code.toByte() })
        // 4. Stale temp file
        File(storeDir, "crash-stale.json.tmp").writeText("partial", Charsets.UTF_8)

        val store = AtomicBoundedCrashStore(storeDirProvider = { storeDir })
        val manager = CrashCaptureManager(
            store = store,
            optInStore = InMemoryCrashOptInStore(initialOptIn = true),
            appVersion = "2.1.0",
            appBuild = "42",
            clock = { 1_700_000_005_000L },
            defaultHandlerAccessor = FakeDefaultHandlerAccessor(null),
        )

        // Reading corrupt store must NOT crash and returns empty valid list.
        assertTrue(manager.listPendingReports().isEmpty())

        // Writing a valid report succeeds and proactively prunes corrupt files while keeping ring <= 5.
        manager.recordThrowableForDiagnostics(Thread.currentThread(), IllegalArgumentException("healthy write"))
        val pending = manager.listPendingReports()
        assertEquals(1, pending.size)
        assertEquals("java.lang.IllegalArgumentException", pending.single().exceptionClass)

        val exported = manager.exportRedactedReport(pending.single().id)
        assertTrue(exported is CrashExportResult.Exported)

        // clearAllReports wipes everything cleanly.
        manager.clearAllReports()
        assertTrue(storeDir.listFiles().orEmpty().isEmpty())
    }

    @Test
    fun collectsHistoricalProcessExitsWithRedactionBinaryGuardDedupeAndWatermark() {
        val exits = mutableListOf(
            // Benign exit -> ignored
            HistoricalProcessExit(
                timestampMs = 1_700_000_001_000L,
                reason = ProcessExitReasons.EXIT_SELF,
                pid = 100,
                importance = ProcessExitImportance.FOREGROUND,
                description = "normal exit",
                traceExcerpt = null,
            ),
            // Background LMK -> ignored so it does not evict real crashes
            HistoricalProcessExit(
                timestampMs = 1_700_000_002_000L,
                reason = ProcessExitReasons.LOW_MEMORY,
                pid = 101,
                importance = ProcessExitImportance.CACHED,
                description = "background lmk",
                traceExcerpt = null,
            ),
            // Foreground LMK -> captured
            HistoricalProcessExit(
                timestampMs = 1_700_000_003_000L,
                reason = ProcessExitReasons.LOW_MEMORY,
                pid = 102,
                importance = ProcessExitImportance.VISIBLE,
                description = "foreground lmk near /data/user/0/si.goat.goat2.native/cache",
                traceExcerpt = null,
            ),
            // ANR with secret in trace -> captured & redacted
            HistoricalProcessExit(
                timestampMs = 1_700_000_004_000L,
                reason = ProcessExitReasons.ANR,
                pid = 103,
                importance = ProcessExitImportance.FOREGROUND,
                description = "Input dispatching timed out user@example.com",
                traceExcerpt = "main tid=1 Blocked Authorization: Bearer top_secret_anr_tok",
            ),
            // Native crash with binary protobuf trace -> binary placeholder
            HistoricalProcessExit(
                timestampMs = 1_700_000_005_000L,
                reason = ProcessExitReasons.CRASH_NATIVE,
                pid = 104,
                importance = ProcessExitImportance.FOREGROUND,
                description = "SIGSEGV",
                traceExcerpt = null,
                binaryTraceBytes = 4096,
            ),
        )
        val watermarkStore = InMemoryExitWatermarkStore()
        val store = AtomicBoundedCrashStore(storeDirProvider = { storeDir })
        val manager = CrashCaptureManager(
            store = store,
            optInStore = InMemoryCrashOptInStore(initialOptIn = true),
            exitReasonProvider = ProcessExitReasonProvider { exits.toList() },
            exitWatermarkStore = watermarkStore,
            appVersion = "2.1.0",
            appBuild = "42",
            defaultHandlerAccessor = FakeDefaultHandlerAccessor(null),
        )

        val capturedFirst = manager.collectHistoricalProcessExits()
        assertEquals(3, capturedFirst)

        // Second run with same historical exits MUST deduplicate via watermark -> 0 new reports.
        val capturedSecond = manager.collectHistoricalProcessExits()
        assertEquals(0, capturedSecond)

        val pending = manager.listPendingReports()
        assertEquals(3, pending.size)
        assertEquals(
            listOf(CrashKind.NATIVE_CRASH, CrashKind.ANR, CrashKind.LOW_MEMORY_KILL),
            pending.map { it.kind },
        )

        val anrExport = manager.exportRedactedReport(pending[1].id) as CrashExportResult.Exported
        assertFalse(anrExport.redactedJson.contains("user@example.com"))
        assertFalse(anrExport.redactedJson.contains("top_secret_anr_tok"))

        val nativeExport = manager.exportRedactedReport(pending[0].id) as CrashExportResult.Exported
        assertTrue(nativeExport.redactedJson.contains("binary native trace omitted: 4096 bytes"))
    }

    @Test
    fun deduplicatesProcessExitCrashAgainstRecentUncaughtExceptionWithinTenSeconds() {
        val store = AtomicBoundedCrashStore(storeDirProvider = { storeDir })
        val watermarkStore = InMemoryExitWatermarkStore()
        val crashTs = 1_700_000_100_000L
        val exits = listOf(
            HistoricalProcessExit(
                timestampMs = crashTs + 2_000L,
                reason = ProcessExitReasons.CRASH,
                pid = 555,
                importance = ProcessExitImportance.FOREGROUND,
                description = "java.lang.RuntimeException: same crash",
                traceExcerpt = null,
            ),
        )
        val manager = CrashCaptureManager(
            store = store,
            optInStore = InMemoryCrashOptInStore(initialOptIn = true),
            exitReasonProvider = ProcessExitReasonProvider { exits },
            exitWatermarkStore = watermarkStore,
            appVersion = "2.1.0",
            appBuild = "42",
            clock = { crashTs },
            defaultHandlerAccessor = FakeDefaultHandlerAccessor(null),
        )

        manager.recordThrowableForDiagnostics(Thread.currentThread(), RuntimeException("same crash"))
        assertEquals(1, manager.listPendingReports().size)

        // REASON_CRASH within 10s of UNCAUGHT_EXCEPTION must NOT double-consume a ring slot.
        val added = manager.collectHistoricalProcessExits()
        assertEquals(0, added)
        assertEquals(1, manager.listPendingReports().size)
    }

    @Test
    fun uninstallDoesNotClobberDownstreamHandlerInstalledAfterUs() {
        val priorCalls = AtomicInteger(0)
        val downstreamCalls = AtomicInteger(0)
        val priorHandler = Thread.UncaughtExceptionHandler { _, _ -> priorCalls.incrementAndGet() }
        val fakeSlot = FakeDefaultHandlerAccessor(priorHandler)
        val manager = CrashCaptureManager(
            store = AtomicBoundedCrashStore(storeDirProvider = { storeDir }),
            optInStore = InMemoryCrashOptInStore(),
            appVersion = "2.1.0",
            appBuild = "42",
            defaultHandlerAccessor = fakeSlot,
        )

        assertTrue(manager.install())
        val ourHandler = fakeSlot.get()!!
        val downstream = Thread.UncaughtExceptionHandler { t, e ->
            downstreamCalls.incrementAndGet()
            ourHandler.uncaughtException(t, e)
        }
        fakeSlot.set(downstream)

        manager.uninstall()
        assertTrue("Downstream handler must remain installed", fakeSlot.get() === downstream)

        // Triggering downstream passes through our disabled handler to priorHandler without recording a report.
        downstream.uncaughtException(Thread.currentThread(), RuntimeException("after uninstall"))
        assertEquals(1, downstreamCalls.get())
        assertEquals(1, priorCalls.get())
        assertTrue("Disabled handler must not write new reports", manager.listPendingReports().isEmpty())
    }

    @Test
    fun rejectsSymlinkedStoreDirectoryAndBinaryTraceDetectionWorks() {
        val realTarget = File(tempRoot, "outside").apply { mkdirs() }
        val symlinkDir = File(tempRoot, "symlink-store")
        Files.createSymbolicLink(symlinkDir.toPath(), realTarget.toPath())

        val store = AtomicBoundedCrashStore(storeDirProvider = { symlinkDir })
        val saved = store.save(
            CrashReport(
                id = "uncaught-1-1",
                timestampMs = 1_700_000_000_000L,
                kind = CrashKind.UNCAUGHT_EXCEPTION,
                threadName = "main",
                exceptionClass = "java.lang.RuntimeException",
                message = "test",
                stackTrace = "trace",
                appVersion = "2.1.0",
                appBuild = "42",
            ),
        )
        assertEquals("Symlinked store dir must be rejected", null, saved)
        assertTrue("Nothing may be written into symlink target", realTarget.listFiles().orEmpty().isEmpty())

        // Verify binary protobuf trace detection vs plain UTF-8 ANR trace.
        val binary = byteArrayOf(0x0A, 0x00, 0x12, 0x04, 0x74, 0x65, 0x73, 0x74)
        val binaryResult = AndroidProcessExitReasonProvider.readBoundedTraceStream(binary.inputStream(), 1024)
        assertEquals(null, binaryResult.text)
        assertEquals(binary.size, binaryResult.binaryBytes)

        val plainText = "main tid=1 runnable\n\tat si.goat.mobile.MainActivity.onCreate(MainActivity.kt:12)\n"
        val plainResult = AndroidProcessExitReasonProvider.readBoundedTraceStream(
            plainText.toByteArray(Charsets.UTF_8).inputStream(),
            1024,
        )
        assertEquals(plainText, plainResult.text)
        assertEquals(null, plainResult.binaryBytes)

        // Read-only operations on a missing directory must not eagerly create it.
        val nonExistentDir = File(tempRoot, "never-created")
        val readOnlyStore = AtomicBoundedCrashStore(storeDirProvider = { nonExistentDir })
        assertTrue(readOnlyStore.listReports().isEmpty())
        assertFalse(nonExistentDir.exists())
    }

    private class FakeDefaultHandlerAccessor(
        initial: Thread.UncaughtExceptionHandler?,
    ) : DefaultUncaughtExceptionHandlerAccessor {
        private var current: Thread.UncaughtExceptionHandler? = initial
        override fun get(): Thread.UncaughtExceptionHandler? = current
        override fun set(handler: Thread.UncaughtExceptionHandler?) {
            current = handler
        }
    }
}
