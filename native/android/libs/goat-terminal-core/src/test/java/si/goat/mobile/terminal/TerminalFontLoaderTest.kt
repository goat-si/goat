package si.goat.mobile.terminal

import java.util.ArrayDeque
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class TerminalFontLoaderTest {
  /** Runs queued tasks only when the test says so, to step the background and main threads by hand. */
  private class QueueExecutor : Executor {
    val tasks = ArrayDeque<Runnable>()

    override fun execute(command: Runnable) {
      tasks.add(command)
    }

    fun runAll() {
      while (tasks.isNotEmpty()) tasks.removeFirst().run()
    }
  }

  private val background = QueueExecutor()
  private val main = QueueExecutor()
  private val loads = AtomicInteger()
  private val failures = mutableListOf<Exception>()

  private fun loader(load: () -> String = { "meslo" }) = TerminalFontLoaderCore(
    fallback = "monospace",
    background = background,
    main = main,
    load = {
      loads.incrementAndGet()
      load()
    },
    onFailure = { failures += it },
  )

  @Test
  fun returnsTheFallbackAtOnceAndLoadsOffTheCallingThread() {
    val loader = loader()
    val delivered = mutableListOf<String>()

    assertEquals("monospace", loader.request { delivered += it })

    assertEquals(0, loads.get())
    assertEquals(1, background.tasks.size)
    assertEquals(emptyList<String>(), delivered)
  }

  @Test
  fun deliversTheLoadedFacesOnTheMainExecutorOnly() {
    val loader = loader()
    val delivered = mutableListOf<String>()
    loader.request { delivered += it }

    background.runAll()
    assertEquals(1, loads.get())
    assertEquals(emptyList<String>(), delivered)
    assertEquals("monospace", loader.current())

    main.runAll()
    assertEquals(listOf("meslo"), delivered)
    assertEquals("meslo", loader.current())
  }

  @Test
  fun loadsOnceAndReusesTheLoadedFaces() {
    val loader = loader()
    val first = mutableListOf<String>()
    val second = mutableListOf<String>()
    loader.request { first += it }
    loader.request { second += it }
    assertEquals(1, background.tasks.size)

    background.runAll()
    main.runAll()
    assertEquals(listOf("meslo"), first)
    assertEquals(listOf("meslo"), second)

    val late = mutableListOf<String>()
    assertEquals("meslo", loader.request { late += it })
    assertEquals(0, background.tasks.size)
    assertEquals(0, main.tasks.size)
    assertEquals(emptyList<String>(), late)
    assertEquals(1, loads.get())
  }

  @Test
  fun aRemovedListenerIsNotCalled() {
    val loader = loader()
    val delivered = mutableListOf<String>()
    val listener: (String) -> Unit = { delivered += it }
    loader.request(listener)
    loader.request(listener)
    loader.removeListener(listener)

    background.runAll()
    main.runAll()

    assertEquals(emptyList<String>(), delivered)
    assertEquals("meslo", loader.current())
  }

  @Test
  fun aMissingAssetKeepsTheFallbackWithoutRetryingOrCallingBack() {
    val loader = loader { throw RuntimeException("Font asset not found fonts/MesloLGS-NF-Regular.ttf") }
    val delivered = mutableListOf<String>()
    assertEquals("monospace", loader.request { delivered += it })

    background.runAll()
    main.runAll()

    assertEquals(1, failures.size)
    assertTrue(failures.single().message!!.contains("Font asset not found"))
    assertEquals(emptyList<String>(), delivered)
    assertEquals("monospace", loader.request { delivered += it })
    assertEquals(0, background.tasks.size)
    assertEquals(1, loads.get())
  }

  @Test
  fun aSlowLoadOnARealThreadNeverBlocksTheCaller() {
    val release = CountDownLatch(1)
    val delivered = CountDownLatch(1)
    val worker = Executors.newSingleThreadExecutor()
    val mainThread = Executors.newSingleThreadExecutor()
    try {
      val loaded = Any()
      val fallback = Any()
      val loader = TerminalFontLoaderCore(
        fallback = fallback,
        background = worker,
        main = mainThread,
        load = {
          release.await(10, TimeUnit.SECONDS)
          loaded
        },
        onFailure = {},
      )
      var received: Any? = null
      val started = System.nanoTime()
      assertSame(fallback, loader.request {
        received = it
        delivered.countDown()
      })
      assertTrue("request waited for the load", System.nanoTime() - started < TimeUnit.SECONDS.toNanos(1))

      release.countDown()
      assertTrue(delivered.await(10, TimeUnit.SECONDS))
      assertSame(loaded, received)
      assertSame(loaded, loader.current())
    } finally {
      release.countDown()
      worker.shutdownNow()
      mainThread.shutdownNow()
    }
  }
}
