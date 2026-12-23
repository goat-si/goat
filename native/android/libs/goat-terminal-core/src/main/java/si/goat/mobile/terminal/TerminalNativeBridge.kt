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

  /** Bits of [TerminalModes]. */
  fun nativeModes(handle: Long): Int

  /** The line and link at a cell of the viewport, as [TerminalTap.decode] reads it, or null outside the screen. */
  fun nativeTapTarget(handle: Long, col: Int, row: Int): ByteArray?
}

object TerminalNativeBridges {
  private val defaultBridge: TerminalNativeBridge by lazy {
    val clazz = Class.forName("expo.modules.goatterminal.GhosttyTerminalNativeBridge")
    clazz.getField("INSTANCE").get(null) as TerminalNativeBridge
  }

  fun ghostty(): TerminalNativeBridge = defaultBridge

  /** Why libghostty-vt did not load in this process, or null when it did. */
  val nativeLoadError: LinkageError? by lazy {
    try {
      // A null session is a no-op in the native code, so this only loads the two libraries.
      defaultBridge.nativeClearSelection(0L)
      null
    } catch (error: LinkageError) {
      error
    }
  }

  /** libghostty-vt, or the Kotlin terminal where the native libraries are absent (JVM unit tests). */
  fun available(): TerminalNativeBridge = if (nativeLoadError == null) defaultBridge else TerminalKotlinBridge
}
