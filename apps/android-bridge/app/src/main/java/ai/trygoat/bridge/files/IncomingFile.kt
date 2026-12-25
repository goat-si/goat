package ai.trygoat.bridge.files

import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import java.io.File
import java.security.MessageDigest

/** Where a finished file goes, so the person finds it. Returns the name it got there. */
fun interface PhoneDownloads {
    fun save(name: String, content: File): String
}

class PutStep(val received: Long, val savedAs: String?)

/**
 * One file on its way from the computer. It waits in the private folder of this app until every byte is there and the hash is
 * right. Only then does it reach the downloads. A pause, a revoke, a lost connection or a new transfer drops it.
 */
class IncomingFile(
    private val folder: File,
    private val downloads: PhoneDownloads,
    /** Runs the work after so many milliseconds. A transfer the computer gave up is deleted by it. */
    private val later: (Long, () -> Unit) -> Unit = { _, _ -> },
    private val now: () -> Long = System::currentTimeMillis,
) {
    private class Transfer(val id: String, val name: String, val size: Long, val sha256: String, var received: Long, var touchedAtMs: Long)

    private var transfer: Transfer? = null
    private val staged = File(folder, "incoming")

    init {
        // What an app that ended left behind.
        folder.deleteRecursively()
    }

    @Synchronized
    fun begin(id: String, name: String, size: Long, sha256: String) {
        drop()
        if (size !in 0..ShareInbox.MAX_FILE_BYTES) throw BridgeException(ErrorCode.FILE_REJECTED, "The file is too large.")
        if (!ID.matches(id) || !HASH.matches(sha256)) throw BridgeException(ErrorCode.INVALID_PARAMS, "The transfer is not described well.")
        folder.mkdirs()
        staged.writeBytes(ByteArray(0))
        transfer = Transfer(id, SharedFileName.clean(name), size, sha256, 0, now())
        later(TIMEOUT_MS + 1) { expire(id) }
    }

    @Synchronized
    private fun expire(id: String) {
        val open = transfer?.takeIf { it.id == id } ?: return
        val left = TIMEOUT_MS - (now() - open.touchedAtMs)
        if (left < 0) drop() else later(left + 1) { expire(id) }
    }

    /** [beforeSave] runs right before the file becomes visible to the person and throws to stop it. */
    fun append(id: String, offset: Long, bytes: ByteArray, beforeSave: () -> Unit): PutStep {
        val (open, whole) = synchronized(this) { accept(id, offset, bytes) }
        if (whole == null) return PutStep(open.received, null)
        // Without the lock: Android can take its time, and a pause or a revoke must not wait for it.
        try {
            if (hashOf(whole) != open.sha256) throw BridgeException(ErrorCode.FILE_REJECTED, "The file did not arrive as it was sent.")
            beforeSave()
            val name = runCatching { downloads.save(open.name, whole) }.getOrElse {
                throw BridgeException(ErrorCode.FILE_SAVE_FAILED, "The phone could not save the file.")
            }
            return PutStep(open.received, name)
        } finally {
            whole.delete()
        }
    }

    /** The transfer after [bytes], and its file once that is whole. A whole file is no open transfer any more. */
    private fun accept(id: String, offset: Long, bytes: ByteArray): Pair<Transfer, File?> {
        val open = transfer?.takeIf { it.id == id && now() - it.touchedAtMs <= TIMEOUT_MS }
        if (open == null) {
            if (transfer?.id == id) drop()
            throw BridgeException(ErrorCode.FILE_NOT_FOUND, "This transfer is not open. Start it again.")
        }
        if (offset != open.received || open.received + bytes.size > open.size) {
            drop()
            throw BridgeException(ErrorCode.FILE_REJECTED, "The parts of the file do not fit together.")
        }
        staged.appendBytes(bytes)
        open.received += bytes.size
        open.touchedAtMs = now()
        if (open.received < open.size) return open to null
        val whole = File(folder, "whole-" + open.id)
        val moved = staged.renameTo(whole)
        drop()
        if (!moved) throw BridgeException(ErrorCode.FILE_SAVE_FAILED, "The phone could not save the file.")
        return open to whole
    }

    @Synchronized
    fun drop() {
        transfer = null
        staged.delete()
    }

    private fun hashOf(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buffer = ByteArray(64 * 1024)
            while (true) {
                val count = input.read(buffer)
                if (count < 0) break
                digest.update(buffer, 0, count)
            }
        }
        return digest.digest().hex()
    }

    companion object {
        const val TIMEOUT_MS = 60_000L
        private val ID = Regex("[0-9a-f]{32}")
        private val HASH = Regex("[0-9a-f]{64}")
    }
}
