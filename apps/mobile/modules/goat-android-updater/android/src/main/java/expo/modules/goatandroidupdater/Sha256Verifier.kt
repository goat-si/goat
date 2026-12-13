package expo.modules.goatandroidupdater

import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.security.MessageDigest
import java.util.Locale

class UpdaterException(
  val code: String,
  override val message: String,
  cause: Throwable? = null,
) : Exception(message, cause)

object Sha256Verifier {
  private const val BUFFER_SIZE = 64 * 1024
  private const val HEX_LENGTH = 64
  private val HEX_PATTERN = Regex("^[0-9a-fA-F]{64}$")
  private val SIDECAR_LINE_PATTERN = Regex("^([0-9a-fA-F]{64})(?:\\s+\\*?(\\S+))?$")

  fun isValidHexDigest(value: String): Boolean = HEX_PATTERN.matches(value.trim())

  /**
   * Parses a `.sha256` sidecar file (GNU `sha256sum` `<hex>  <filename>`, `<hex> *<filename>`, or bare `<hex>`).
   * Rejects multi-line/ambiguous files, path separators or `..` in filenames, and filename mismatches.
   */
  fun parseSha256Sidecar(content: String, expectedFileName: String? = null): String? {
    val lines = content
      .lineSequence()
      .map { it.trim() }
      .filter { it.isNotEmpty() }
      .toList()
    if (lines.size != 1) return null

    val match = SIDECAR_LINE_PATTERN.matchEntire(lines[0]) ?: return null
    val digestHex = match.groupValues[1].lowercase(Locale.US)
    val rawName = match.groupValues[2]

    if (rawName.isNotEmpty()) {
      if (rawName.contains('/') || rawName.contains('\\') || rawName.contains("..")) {
        return null
      }
      if (expectedFileName != null && rawName != expectedFileName) {
        return null
      }
    }
    return digestHex
  }

  fun computeFileSha256(file: File): String {
    val digest = MessageDigest.getInstance("SHA-256")
    val buffer = ByteArray(BUFFER_SIZE)
    FileInputStream(file).use { input ->
      while (true) {
        val read = input.read(buffer)
        if (read <= 0) break
        digest.update(buffer, 0, read)
      }
    }
    return bytesToHex(digest.digest())
  }

  fun digestsEqual(actualHex: String, expectedHex: String): Boolean {
    val actualBytes = hexToBytes(actualHex) ?: return false
    val expectedBytes = hexToBytes(expectedHex) ?: return false
    return MessageDigest.isEqual(actualBytes, expectedBytes)
  }

  fun verifyFileSha256(file: File, expectedHex: String): Boolean {
    if (!file.isFile || !isValidHexDigest(expectedHex)) return false
    return try {
      val actualHex = computeFileSha256(file)
      digestsEqual(actualHex, expectedHex)
    } catch (_: IOException) {
      false
    }
  }

  fun bytesToHex(bytes: ByteArray): String {
    val chars = CharArray(bytes.size * 2)
    val hexChars = "0123456789abcdef"
    for (index in bytes.indices) {
      val value = bytes[index].toInt() and 0xFF
      chars[index * 2] = hexChars[value ushr 4]
      chars[index * 2 + 1] = hexChars[value and 0x0F]
    }
    return String(chars)
  }

  fun hexToBytes(hex: String): ByteArray? {
    val trimmed = hex.trim()
    if (trimmed.length != HEX_LENGTH || !HEX_PATTERN.matches(trimmed)) return null
    val out = ByteArray(HEX_LENGTH / 2)
    for (index in out.indices) {
      val hi = Character.digit(trimmed[index * 2], 16)
      val lo = Character.digit(trimmed[index * 2 + 1], 16)
      if (hi < 0 || lo < 0) return null
      out[index] = ((hi shl 4) or lo).toByte()
    }
    return out
  }
}
