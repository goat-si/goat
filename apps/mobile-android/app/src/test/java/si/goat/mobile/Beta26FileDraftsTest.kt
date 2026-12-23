package si.goat.mobile

import si.goat.mobile.features.devtools.files.FileLineComment
import si.goat.mobile.features.devtools.FileLineItem
import org.junit.Assert.assertFalse
import si.goat.mobile.core.models.GoatCoreLog
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientMachineCleanup
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.files.FileEditDrafts
import si.goat.mobile.features.devtools.files.FileEditor
import si.goat.mobile.features.devtools.files.FileSaveConflict
import si.goat.mobile.features.devtools.files.LiveFilesTarget
import si.goat.mobile.features.devtools.files.WorkspaceFileRevision
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** Android Beta .26, P3-B1: unsaved text of a file is still there after Android ended the app. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], instrumentedPackages = ["si.goat.mobile.beta26drafts"])
class Beta26FileDraftsTest {
    private val app get() = RuntimeEnvironment.getApplication()
    private val opened = WorkspaceFileRevision("src/Main.kt", "one\ntwo", version = "v1", encoding = "utf-8", bom = true, lineEnding = "crlf")

    /** The file on the computer. A write that names another version than [version] is refused. */
    private inner class Computer : LiveViewHostRpc {
        var version = "v1"
        val writes = mutableListOf<JSONObject>()
        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            if (method == "workspace_write_file") {
                writes += params
                return if (params.optString("expectedVersion") == version) CoreValueResult.Success("{}")
                else CoreValueResult.Failure("changed on disk", errorCode = "changed_on_disk")
            }
            return CoreValueResult.Success(
                """{"workspaceFile":{"contents":"theirs","version":"$version","exists":true,"textFormat":{"encoding":"utf-8","bom":true,"lineEnding":"crlf"}}}""",
            )
        }
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private val computer = Computer()

    private fun editor(machine: String = "env-hub", thread: String = "t1") = FileEditor(
        scope = { CoroutineScope(Dispatchers.Unconfined) }, rpc = { computer },
        target = { LiveFilesTarget(environmentId = machine, transportEnvId = machine, machineRef = null, cwd = "/work", rawThreadId = thread) }, onSaved = {},
    )

    private fun restart() {
        FileEditDrafts.restartForTests()
        FileEditDrafts.attach(app)
    }

    @Before
    fun openStorage() = FileEditDrafts.attach(app)

    @After
    fun clear() {
        for (machine in listOf("env-hub", "env-other")) FileEditDrafts.forgetMachine(machine)
        FileEditDrafts.restartForTests()
    }

    @Test
    fun unsavedTextSurvivesARestart() {
        editor().apply { open(opened); update("one\ntwo\nthree") }
        restart()
        val again = editor().apply { resume(opened.copy(text = "theirs", version = "v2")) }.state.value
        assertEquals("one\ntwo\nthree", again?.draft)
        assertEquals("With the version it was written on", opened, again?.original)
    }

    @Test
    fun theOldVersionStillGuardsTheFileAfterARestart() {
        editor().apply { open(opened); update("mine") }
        restart()
        computer.version = "v2"
        val editor = editor().apply { resume(opened.copy(version = "v2")); save() }
        assertEquals("v1", computer.writes.single().getString("expectedVersion"))
        assertTrue("${editor.state.value}", editor.state.value?.conflict is FileSaveConflict.Changed)
        assertEquals("mine", editor.state.value?.draft)
    }

    @Test
    fun aSavedOrDiscardedDraftDoesNotComeBack() {
        editor().apply { open(opened); update("saved"); save() }
        restart()
        assertNull(editor().apply { resume(opened) }.state.value)
        editor().apply { open(opened); update("dropped"); discard() }
        restart()
        assertNull(editor().apply { resume(opened) }.state.value)
        editor().apply { open(opened); update("typed"); update(opened.text) }
        restart()
        assertNull("Nothing is unsaved", editor().apply { resume(opened) }.state.value)
    }

    @Test
    fun theLastLettersAreTheOnesKept() {
        val editor = editor().apply { open(opened) }
        for (length in 1..200) editor.update("x".repeat(length))
        restart()
        assertEquals(200, editor().apply { resume(opened) }.state.value?.draft?.length)
    }

    @Test
    fun aDraftBelongsToItsThreadAndGoesWithItsComputer() {
        editor().apply { open(opened); update("hub") }
        editor(machine = "env-other").apply { open(opened); update("other") }
        restart()
        assertNull("Another thread", editor(thread = "t2").apply { resume(opened) }.state.value)
        FileEditDrafts.forgetMachine("env-hub")
        restart()
        assertNull(editor().apply { resume(opened) }.state.value)
        assertNotNull(editor(machine = "env-other").apply { resume(opened) }.state.value)
    }

    private fun relayed(name: String) = FileEditor(
        scope = { CoroutineScope(Dispatchers.Unconfined) }, rpc = { computer },
        target = { LiveFilesTarget("node-1", "env-hub", JSONObject().put("nodeId", "node-1").put("name", name), "/work", "t1") }, onSaved = {},
    )

    @Test
    fun aDraftStaysWithItsComputerWhenItsNameOrTheWayToItChanges() {
        relayed("Mac").apply { open(opened); update("typed") }
        restart()
        assertEquals("typed", relayed("Studio").apply { resume(opened) }.state.value?.draft)
        assertEquals("Connected directly", "typed", editor(machine = "node-1").apply { resume(opened) }.state.value?.draft)
        FileEditDrafts.forgetMachine("env-direct", mapOf("node-2" to "env-direct"))
        restart()
        assertNotNull("Another computer was removed", relayed("Mac").apply { resume(opened) }.state.value)
        FileEditDrafts.forgetMachine("env-direct", mapOf("node-1" to "env-direct"))
        restart()
        assertNull("Known here by its node id only", relayed("Mac").apply { resume(opened) }.state.value)
    }

    @Test
    fun aFileWithKeysIsNeverWrittenToThePhone() {
        val key = "sk-" + "a1B2".repeat(10)
        editor().apply { open(opened); update("harmless"); update("KEY=$key") }
        val env = opened.copy(path = "config/.env.local", text = "NAME=x")
        editor(thread = "t2").apply { open(env); update("NAME=y") }
        assertEquals("Still there while the app runs", "KEY=$key", editor().apply { resume(opened) }.state.value?.draft)
        FileEditDrafts.restartForTests()
        assertEquals(emptyList<String>(), java.io.File(app.noBackupFilesDir, "file-edits").listFiles().orEmpty().map { it.name })
    }

    @Test
    fun aCommentOnALineCarriesNoKey() {
        val key = "sk-" + "a1B2".repeat(10)
        fun comment(path: String, words: String, vararg lines: String) =
            FileLineComment.format(path, lines.mapIndexed { i, text -> FileLineItem(lineNumber = i + 1, text = text) }, words)
        val env = comment(".env", "Why $key?", "# Login", "PASSWORD=hunter2", "loose words")
        assertTrue(env, "PASSWORD=••••" in env && "# Login" in env)
        for (hidden in listOf("hunter2", key, "loose words")) assertFalse(env, hidden in env)
        assertFalse(key in comment("src/a.kt", "Look", "val token = \"$key\""))
        val plain = comment("src/a.kt", "Look", "val a = b")
        assertTrue(plain, "val a = b" in plain && "Look" in plain)
    }

    @Test
    fun aDamagedDraftIsNotRepeatedInTheLog() {
        editor().apply { open(opened); update("private words") }
        FileEditDrafts.restartForTests()
        java.io.File(app.noBackupFilesDir, "file-edits").listFiles().orEmpty().forEach { it.writeText("private words {") }
        val logged = mutableListOf<String>()
        GoatCoreLog.testSink = { _, message -> logged += message }
        try {
            FileEditDrafts.attach(app)
            assertNull(editor().apply { resume(opened) }.state.value)
        } finally {
            GoatCoreLog.testSink = null
        }
        assertEquals(1, logged.size)
        assertTrue("$logged", logged.none { "private words" in it })
    }

    /** The app started again, and nobody opened Files before the computer was removed. */
    @Test
    fun aRemovedComputerTakesItsDraftsAlongWithoutFilesBeingOpened() {
        editor().apply { open(opened); update("hub") }
        FileEditDrafts.restartForTests()
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV, onAlertFrame = null, bridge = FakeNativeClientBridge(),
            workspaceFlow = MutableStateFlow(WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "", 0, emptyList(), emptyList(), emptyList(), emptyList())),
            pairingFlow = MutableStateFlow(PairingState.Ready), threadFlows = ConcurrentHashMap(), streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { null }, allHostsProvider = { emptyList() }, ioDispatcher = Dispatchers.Unconfined, clockMs = { 1L },
        )
        LiveGoatCoreClientMachineCleanup(runtime, { app }, newTasks = { null }).clear("env-hub", emptyMap())
        restart()
        assertNull(editor().apply { resume(opened) }.state.value)
        runtime.scope.cancel()
    }
}
