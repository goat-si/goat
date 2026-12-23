package si.goat.mobile.terminal

import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException

/**
 * Finds the text a program puts on the clipboard (OSC 52), with the limits of the web terminal (apps/web/src/terminal/osc52.ts):
 * at most 100 KiB of valid UTF-8. A request to read the clipboard, or to empty it, is never answered.
 */
internal class TerminalOsc52Scanner {
  private enum class State { GROUND, ESCAPE, OSC, OTHER_OSC, ESCAPE_IN_OSC, ESCAPE_IN_OTHER_OSC }

  private var state = State.GROUND
  private val body = StringBuilder()

  /** The clipboard texts completed in [output]. A sequence can span several calls. */
  fun scan(output: String): List<String> {
    if (state == State.GROUND && output.indexOf(ESC) < 0) return emptyList()
    val writes = ArrayList<String>(0)
    for (char in output) step(char, writes)
    return writes
  }

  fun reset() {
    state = State.GROUND
    body.setLength(0)
  }

  private fun step(char: Char, writes: MutableList<String>) {
    if (char == CAN || char == SUB) return reset()
    when (state) {
      State.GROUND -> if (char == ESC) state = State.ESCAPE
      State.ESCAPE -> afterEscape(char)
      State.OSC -> when (char) {
        BEL -> finish(writes)
        ESC -> state = State.ESCAPE_IN_OSC
        else -> append(char)
      }
      State.OTHER_OSC -> if (char == BEL) reset() else if (char == ESC) state = State.ESCAPE_IN_OTHER_OSC
      State.ESCAPE_IN_OSC -> if (char == '\\') finish(writes) else afterEscape(char)
      State.ESCAPE_IN_OTHER_OSC -> if (char == '\\') reset() else afterEscape(char)
    }
  }

  private fun afterEscape(char: Char) {
    reset()
    if (char == ']') state = State.OSC else if (char == ESC) state = State.ESCAPE
  }

  private fun append(char: Char) {
    body.append(char)
    val stillPossible = if (body.length <= PREFIX.length) PREFIX.startsWith(body) else body.length <= MAX_BODY_CHARS && char.code < 0x80
    if (stillPossible) return
    reset()
    state = State.OTHER_OSC
  }

  private fun finish(writes: MutableList<String>) {
    val command = body.toString()
    reset()
    if (command.startsWith(PREFIX)) decode(command.removePrefix(PREFIX))?.let(writes::add)
  }

  private fun decode(command: String): String? {
    val separator = command.indexOf(';')
    if (separator !in 0..MAX_TARGET_CHARS || command.take(separator).any { it !in TARGETS }) return null
    val data = command.substring(separator + 1)
    // "?" asks for the clipboard and is not valid base64 either.
    if (data.isEmpty() || data.length % 4 != 0 || data.length > MAX_BASE64_CHARS) return null
    val bytes = decodeBase64(data) ?: return null
    if (bytes.size > MAX_BYTES) return null
    return try {
      Charsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(bytes)).toString()
    } catch (_: CharacterCodingException) {
      null
    }
  }

  /**
   * Null unless [data] is exactly what an encoder writes: full groups of four and no stray bits in the last one. Written
   * out because java.util.Base64 is missing before Android 8.
   */
  private fun decodeBase64(data: String): ByteArray? {
    val padding = data.length - data.trimEnd('=').length
    if (padding > 2) return null
    val out = ByteArray(data.length / 4 * 3 - padding)
    var bits = 0
    var held = 0
    var size = 0
    for (index in 0 until data.length - padding) {
      val value = ALPHABET.indexOf(data[index])
      if (value < 0) return null
      bits = (bits shl 6 or value) and 0xFFFF
      held += 6
      if (held >= 8) {
        held -= 8
        out[size++] = (bits shr held).toByte()
      }
    }
    return out.takeIf { bits and ((1 shl held) - 1) == 0 }
  }

  companion object {
    const val MAX_BYTES = 100 * 1024
    private const val MAX_BASE64_CHARS = (MAX_BYTES + 2) / 3 * 4
    private const val MAX_TARGET_CHARS = 16
    private const val PREFIX = "52;"
    private const val MAX_BODY_CHARS = PREFIX.length + MAX_TARGET_CHARS + 1 + MAX_BASE64_CHARS
    private const val TARGETS = "cps01234567"
    private const val ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
    private const val ESC = '\u001B'
    private const val BEL = '\u0007'
    private const val CAN = '\u0018'
    private const val SUB = '\u001A'
  }
}
