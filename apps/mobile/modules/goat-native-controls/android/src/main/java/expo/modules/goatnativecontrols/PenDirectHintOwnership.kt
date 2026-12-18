package expo.modules.goatnativecontrols

import android.content.Context
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import java.io.File
import java.io.IOException

/** The shared provider accepts calls from arbitrary dial worker threads. */
interface PenDirectHintProvider {
  fun dialToken(nodeId: String): String
  fun sharedHints(token: String, nodeId: String, noisePubB64: String): String
  fun observeShared(token: String, nodeId: String, noisePubB64: String, phonePubB64: String, winner: String, raced: String, refused: Boolean): String
  fun completeShared(reservation: String, token: String, nodeId: String, noisePubB64: String, phonePubB64: String, answered: Boolean, direct: String, relays: String)
  fun forget(nodeId: String)
  fun forgetStoredBefore(nodeId: String, atMs: Long)
  fun clear()
  fun noteNetworkChanged()
}

/** The file calls a discard makes. JVM tests replace them (android.system.Os exists only on Android). */
internal interface PenHintFiles {
  /** The names in [dir], or null when [dir] does not exist; throws when it cannot be read. */
  fun list(dir: String): List<String>?
  /** Removes [path]; nothing when it does not exist; throws when it cannot be checked or removed. */
  fun removeIfPresent(path: String)
}

/** errno decides: only ENOENT means missing; every other failure throws (API 21+, minSdk 24 has no java.nio.file). */
internal object AndroidPenHintFiles : PenHintFiles {
  override fun list(dir: String): List<String>? {
    try {
      Os.lstat(dir)
    } catch (error: ErrnoException) {
      if (error.errno == OsConstants.ENOENT) return null
      throw IOException("could not read the direct hint directory", error)
    }
    return File(dir).list()?.toList() ?: throw IOException("could not list the direct hint directory")
  }

  override fun removeIfPresent(path: String) {
    try {
      Os.remove(path)
    } catch (error: ErrnoException) {
      if (error.errno != OsConstants.ENOENT) throw IOException("could not delete a direct hint file", error)
    }
  }
}

/** A process has exactly one writer, including across Expo module recreation. */
class PenDirectHintOwnership internal constructor(private val files: PenHintFiles = AndroidPenHintFiles) {
  companion object { val shared = PenDirectHintOwnership() }
  enum class Owner { UNDECIDED, GO, RUST }

  private var state = Owner.UNDECIDED
  private var provider: PenDirectHintProvider? = null
  val owner: Owner get() = synchronized(this) { state }
  val rustProvider: PenDirectHintProvider? get() = synchronized(this) { provider }

  fun cacheFilePath(context: Context): String = File(context.noBackupFilesDir, "goat-pen-direct-addrs.json").path

  @Synchronized
  fun claimRust(make: () -> PenDirectHintProvider): PenDirectHintProvider? {
    if (state != Owner.UNDECIDED) return provider
    val created = runCatching(make).getOrNull() ?: return null
    provider = created
    state = Owner.RUST
    return created
  }

  @Synchronized
  fun resolveForGo(): PenDirectHintProvider? {
    if (state == Owner.UNDECIDED) state = Owner.GO
    return provider
  }

  /**
   * The direct addresses and relays a node told this phone on earlier sessions under this noise key (identity-bound),
   * both from one snapshot of the Rust provider, read without claiming anything (it waits at most 300 ms for the file
   * load a claim started): a pairing dial adds them, as GoatPen's did (NodeFromSharedHints; mobile Pen L3-A). The store
   * keeps only relays on this build's allowlist. Hints only, so no provider or an unreadable answer gives none.
   */
  fun cachedHints(nodeId: String, noisePubB64: String): Map<String, List<String>> {
    val none = mapOf("direct" to emptyList<String>(), "relays" to emptyList())
    val current = rustProvider ?: return none
    val json = current.sharedHints(current.dialToken(nodeId), nodeId, noisePubB64)
    val parsed = runCatching { org.json.JSONObject(json) }.getOrNull() ?: return none
    fun list(key: String): List<String> {
      val array = parsed.optJSONArray(key) ?: return emptyList()
      return (0 until array.length()).mapNotNull { (array.opt(it) as? String)?.takeIf(String::isNotEmpty) }
    }
    return mapOf("direct" to list("direct"), "relays" to list("relays"))
  }

  /**
   * Deletes the hint file at [path] and its `.direct-addrs-*` temporary siblings without loading them, only while no
   * transport owns the file (mobile Pen L3-A: a JS runtime that did not claim it forgets this way). The monitor keeps a
   * claim from interleaving. False, with nothing deleted, once a provider (or Go) owns the file. Only a file or directory
   * confirmed missing counts as deleted: a listing, check or delete that fails throws, so a sign-out never reports a
   * forget it could not verify.
   */
  @Synchronized
  fun discardUnclaimed(path: String): Boolean {
    if (state != Owner.UNDECIDED) return false
    val file = File(path)
    val dir = file.parent ?: throw IOException("the direct hint file has no directory")
    val siblings = files.list(dir).orEmpty().filter { it.startsWith(".direct-addrs-") }.map { File(dir, it).path }
    for (target in listOf(file.path) + siblings) files.removeIfPresent(target)
    return true
  }
}
