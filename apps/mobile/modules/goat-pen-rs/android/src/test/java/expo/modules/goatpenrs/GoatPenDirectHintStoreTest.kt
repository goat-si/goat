package expo.modules.goatpenrs

import android.app.Activity
import android.app.Application
import expo.modules.goatpen.GoatPenDirectHints
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import penbridge.Penbridge

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE, application = GoatPenDirectHintStoreTest.TestApp::class)
class GoatPenDirectHintStoreTest {
  class TestApp : Application() {
    val reads = mutableListOf<Thread>()
    override fun getNoBackupFilesDir(): File {
      reads.add(Thread.currentThread())
      return super.getNoBackupFilesDir()
    }
  }

  @Test
  fun rustDialBeforeGoOnCreateNamesTheSharedFileOnTheCallingWorkerOnce() {
    val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
    val app = activity.application as TestApp
    val expected = File(app.noBackupFilesDir, "goat-pen-direct-addrs.json")
    app.reads.clear()
    val store = GoatPenDirectHintStore(activity)
    assertTrue(app.reads.isEmpty())
    assertTrue(Penbridge.calls.isEmpty())

    val worker = Executors.newSingleThreadExecutor()
    try {
      worker.submit {
        val first = store.dialToken("first")
        assertEquals(listOf("file", "token"), Penbridge.calls)
        assertTrue(Penbridge.file == expected.path)
        assertEquals("generation-for-first", first)
        // The Go module's lifecycle worker catches up, then Rust asks again for a fresh generation.
        GoatPenDirectHints.useCacheFile(app)
        assertEquals("generation-for-next", store.dialToken("next"))
        assertEquals(listOf("file", "token", "token"), Penbridge.calls)
        assertEquals(listOf(Thread.currentThread()), app.reads)
        assertTrue(Penbridge.threads.all { it === Thread.currentThread() })
      }.get(10, TimeUnit.SECONDS)
    } finally {
      worker.shutdownNow()
    }
  }
}
