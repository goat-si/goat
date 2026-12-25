package ai.trygoat.bridge.files

import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import org.json.JSONObject
import java.io.File
import java.io.InputStream
import java.io.RandomAccessFile
import java.security.MessageDigest
import java.util.UUID

class SharedFile(val id: String, val name: String, val size: Long, val sha256: String, val sharedAtMs: Long)

enum class ShareRefusal { TOO_LARGE, FULL, UNREADABLE, OTHER_COMPUTER }

class ShareRefused(val reason: ShareRefusal) : Exception(reason.name)

/**
 * Files the person shared with the paired computer, in the private folder of this app. They belong to one pairing: a revoke or
 * another computer wipes them. A host names a file by its id only, so no path ever comes from outside.
 */
class ShareInbox(private val folder: File, private val now: () -> Long = System::currentTimeMillis) {
    /** Changes with every wipe, so a share the person confirmed for one computer never reaches the next one. */
    @Volatile
    var pairing = 0
        private set

    init {
        // Copies without a description come from an app that ended in the middle of a share.
        folder.listFiles().orEmpty().filter { !it.name.endsWith(DESCRIPTION) && !describe(it.name).exists() }.forEach { it.delete() }
    }

    /** Reads [source] without the lock: it belongs to another app and can take long, and a revoke must not wait for it. */
    fun add(rawName: String?, source: InputStream, confirmedFor: Int = pairing): SharedFile {
        val room = synchronized(this) { roomFor(0, confirmedFor).also { folder.mkdirs() } }
        val id = UUID.randomUUID().toString().replace("-", "")
        val data = File(folder, id)
        var kept = false
        try {
            val (size, hash) = copy(source, data, room)
            return synchronized(this) {
                // Asked again: meanwhile the phone may have another computer, or other files.
                roomFor(size, confirmedFor)
                val file = SharedFile(id, SharedFileName.clean(rawName), size, hash, now())
                // The description is written last. Data without one is a share that did not finish.
                describe(id).writeText(
                    JSONObject().put("name", file.name).put("size", size).put("sha256", hash).put("sharedAtMs", file.sharedAtMs).toString(),
                )
                kept = true
                file
            }
        } finally {
            if (!kept) data.delete()
        }
    }

    /** The bytes left beside [size] more. Throws when a file of this size has no place, or belongs to an earlier pairing. */
    private fun roomFor(size: Long, confirmedFor: Int): Long {
        if (confirmedFor != pairing) throw ShareRefused(ShareRefusal.OTHER_COMPUTER)
        val held = list()
        val room = MAX_TOTAL_BYTES - held.sumOf { it.size } - size
        if (held.size >= MAX_FILES || room < 0) throw ShareRefused(ShareRefusal.FULL)
        return room
    }

    private fun copy(source: InputStream, target: File, room: Long): Pair<Long, String> {
        val digest = MessageDigest.getInstance("SHA-256")
        var size = 0L
        try {
            target.outputStream().use { out ->
                val buffer = ByteArray(64 * 1024)
                while (true) {
                    val count = source.read(buffer)
                    if (count < 0) break
                    size += count
                    // Counted while copying: the size another app names can be wrong.
                    if (size > MAX_FILE_BYTES) throw ShareRefused(ShareRefusal.TOO_LARGE)
                    if (size > room) throw ShareRefused(ShareRefusal.FULL)
                    digest.update(buffer, 0, count)
                    out.write(buffer, 0, count)
                }
            }
        } catch (error: java.io.IOException) {
            throw ShareRefused(ShareRefusal.UNREADABLE)
        }
        return size to digest.digest().hex()
    }

    @Synchronized
    fun list(): List<SharedFile> = folder.listFiles().orEmpty()
        .filter { it.name.endsWith(DESCRIPTION) }
        .mapNotNull { read(it.name.removeSuffix(DESCRIPTION)) }
        .sortedWith(compareBy({ it.sharedAtMs }, { it.id }))

    private fun read(id: String): SharedFile? {
        if (!ID.matches(id)) return null
        val text = runCatching { JSONObject(describe(id).readText()) }.getOrNull() ?: return null
        val size = text.optLong("size", -1)
        if (File(folder, id).length() != size) return null
        return SharedFile(id, SharedFileName.clean(text.optString("name")), size, text.optString("sha256"), text.optLong("sharedAtMs"))
    }

    @Synchronized
    fun chunk(id: String, offset: Long, maxBytes: Int): Pair<SharedFile, ByteArray> {
        val file = find(id)
        if (offset < 0 || offset > file.size) throw BridgeException(ErrorCode.INVALID_PARAMS, "offset is out of range.")
        val bytes = ByteArray(minOf(maxBytes.toLong(), file.size - offset).toInt())
        RandomAccessFile(File(folder, id), "r").use {
            it.seek(offset)
            it.readFully(bytes)
        }
        return file to bytes
    }

    @Synchronized
    fun remove(id: String) {
        find(id)
        describe(id).delete()
        File(folder, id).delete()
    }

    private fun find(id: String): SharedFile =
        read(id) ?: throw BridgeException(ErrorCode.FILE_NOT_FOUND, "No shared file has this id.")

    @Synchronized
    fun wipe() {
        pairing++
        folder.deleteRecursively()
    }

    private fun describe(id: String) = File(folder, id + DESCRIPTION)

    companion object {
        const val MAX_FILE_BYTES = 16L * 1024 * 1024
        const val MAX_FILES = 50
        const val MAX_TOTAL_BYTES = 200L * 1024 * 1024
        private const val DESCRIPTION = ".json"
        private val ID = Regex("[0-9a-f]{32}")
    }
}

fun ByteArray.hex(): String = joinToString("") { "%02x".format(it) }
