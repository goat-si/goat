package si.goat.mobile.terminal

/**
 * Abstraction over the native libghostty-vt JNI bridge so `si.goat.mobile.terminal` stays free of
 * `expo.modules.*` imports while `expo.modules.goatterminal.GhosttyBridge` preserves exact JNI symbols.
 */
interface TerminalNativeBridge {
  fun nativeCreate(
    cols: Int,
    rows: Int,
    cellWidth: Int,
    cellHeight: Int,
    foreground: Int,
    background: Int,
    cursor: Int,
    palette: IntArray,
  ): Long

  fun nativeDestroy(handle: Long)

  fun nativeFeed(handle: Long, data: ByteArray): ByteArray

  fun nativeResize(
    handle: Long,
    cols: Int,
    rows: Int,
    cellWidth: Int,
    cellHeight: Int,
  ): ByteArray

  fun nativeScroll(handle: Long, rows: Int)

  fun nativeSetTheme(
    handle: Long,
    foreground: Int,
    background: Int,
    cursor: Int,
    palette: IntArray,
  )

  fun nativeSnapshot(handle: Long): ByteArray

  fun nativeSelectWordAt(handle: Long, col: Int, row: Int): Boolean

  fun nativeExtendSelection(
    handle: Long,
    anchorCol: Int,
    anchorRow: Int,
    col: Int,
    row: Int,
  )

  fun nativeSelectAll(handle: Long): Boolean

  fun nativeClearSelection(handle: Long)

  fun nativeGetSelectionText(handle: Long): ByteArray?
}

object TerminalNativeBridges {
  private val defaultBridge: TerminalNativeBridge by lazy {
    val clazz = Class.forName("expo.modules.goatterminal.GhosttyTerminalNativeBridge")
    clazz.getField("INSTANCE").get(null) as TerminalNativeBridge
  }

  fun ghostty(): TerminalNativeBridge = defaultBridge
}
