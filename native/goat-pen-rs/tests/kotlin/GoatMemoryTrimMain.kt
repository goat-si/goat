package expo.modules.goatpenrs

import expo.modules.goatnativecontrols.NativeFrameIngress
import expo.modules.goatpenrs.core.CacheWriteClass
import expo.modules.goatpenrs.core.CacheWriteOp
import expo.modules.goatpenrs.core.ClientCoreEngine
import expo.modules.goatpenrs.core.ConversationCache
import expo.modules.goatpenrs.core.IngestFrame
import expo.modules.goatpenrs.core.StreamScope
import expo.modules.goatpenrs.core.TextAppendInput
import expo.modules.goatpenrs.core.ThreadKey
import expo.modules.goatpenrs.core.defaultConversationCacheConfig
import expo.modules.goatpenrs.core.defaultEngineConfig
import java.io.File
import java.lang.ref.WeakReference
import java.nio.file.Files
import kotlin.system.exitProcess

// JVM check of the Android memory work against the real library (scripts/test-kotlin-ffi.sh): the engine holds the
// bridge only through weak forwarding listeners, and the Rust memory trims run through the generated bindings.

private fun expect(ok: Boolean, what: String) {
  if (!ok) {
    System.err.println("kotlin memory trim: $what")
    exitProcess(1)
  }
}

/** Bounded GC poll (up to 10 s): a collection has no readiness signal to wait for. */
private fun collected(ref: WeakReference<*>): Boolean {
  val deadline = System.nanoTime() + 10_000_000_000L
  while (ref.get() != null && System.nanoTime() < deadline) {
    System.gc()
    Thread.yield()
  }
  return ref.get() == null
}

private val scope = StreamScope.Thread(ThreadKey(1uL, "env", null, "t"))

private fun append(offset: ULong, text: String) = IngestFrame.TextAppend(
  TextAppendInput("t", "item", offset, text, false, null),
)

private fun dropped(engine: ClientCoreEngine): WeakReference<GoatClientCoreBridge> {
  val bridge = GoatClientCoreBridge(engine = engine, onBatch = { }, onActivity = { }, onError = { })
  bridge.start()
  val stats = engine.stats()
  expect(stats.changeListener && stats.activityListeners == 1uL, "bridge subscribed: $stats")
  return WeakReference(bridge)
}

fun main() {
  val engine = ClientCoreEngine(defaultEngineConfig())
  val ref = dropped(engine)
  expect(collected(ref), "a bridge dropped without close() is collected: the engine holds no strong reference to it")
  // The first wake after the bridge is gone fails (counted) and unsubscribes the forwarding listener, so the engine
  // stops taking raw frames for a drainer that no longer exists.
  engine.openScope(scope)
  engine.ingestBatch(scope, listOf(append(0uL, "after the bridge")))
  expect(engine.stats().listenerFailures >= 1uL, "a wake for a collected bridge fails: ${engine.stats()}")
  expect(!engine.stats().changeListener, "the collected bridge's change listener unsubscribed itself: ${engine.stats()}")

  val report = engine.trimMemory()
  expect(report.scopes == 1uL, "engine trim: $report")

  val ingress = NativeFrameIngress()
  for (id in listOf("a", "b")) ingress.opened(id)
  val sockets = GoatClientCoreSockets(ingress = ingress, onActivity = { _, _ -> }, onError = { _, _ -> })
  expect(sockets.attach("a") && sockets.attach("b"), "two sockets attach")
  expect(sockets.trimMemory() == 2, "both engines trimmed")
  sockets.detachAll()
  expect(sockets.trimMemory() == 0, "nothing trimmed after detach")

  val dir = Files.createTempDirectory("goat-trim").toFile()
  try {
    val cache = ConversationCache(File(dir, "conversations.sqlite").path, defaultConversationCacheConfig())
    expect(!cache.trimMemory().ran, "a cache never opened is not opened by a trim")
    val generation = cache.generation()
    for (i in 0 until 20) {
      cache.write(generation, CacheWriteClass.ESSENTIAL, CacheWriteOp.ReplaceBaseline("s$i", i.toULong(), ByteArray(8192)))
    }
    val trim = cache.trimMemory()
    expect(trim.ran && trim.walBytesAfter == 0uL, "cache trim: $trim")
    expect(cache.stats().walBytes == 0uL, "stats report the emptied -wal")
    cache.shutdown()
  } finally {
    dir.deleteRecursively()
  }
  println("kotlin memory trim: ok")
}
