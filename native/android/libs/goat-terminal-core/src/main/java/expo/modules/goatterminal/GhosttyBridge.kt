package expo.modules.goatterminal

import si.goat.mobile.terminal.TerminalNativeBridge

/**
 * JNI bridge for libghostty-vt.
 *
 * Package name `expo.modules.goatterminal` is intentionally preserved during RN coexistence
 * so `Java_expo_modules_goatterminal_GhosttyBridge_*` JNI symbols and ProGuard rules remain
 * 100% ABI-compatible across `apps/mobile` and `apps/mobile-android`.
 */
object GhosttyBridge {
  init {
    System.loadLibrary("ghostty-vt")
    System.loadLibrary("goatterminal")
  }

  @JvmStatic
  @Suppress("LongParameterList")
  external fun nativeCreate(
    cols: Int,
    rows: Int,
    cellWidth: Int,
    cellHeight: Int,
    foreground: Int,
    background: Int,
    cursor: Int,
    palette: IntArray,
  ): Long

  @JvmStatic
  external fun nativeDestroy(handle: Long)

  @JvmStatic
  external fun nativeFeed(handle: Long, data: ByteArray): ByteArray

  @JvmStatic
  external fun nativeResize(
    handle: Long,
    cols: Int,
    rows: Int,
    cellWidth: Int,
    cellHeight: Int,
  ): ByteArray

  @JvmStatic
  external fun nativeScroll(handle: Long, rows: Int)

  @JvmStatic
  external fun nativeSetTheme(
    handle: Long,
    foreground: Int,
    background: Int,
    cursor: Int,
    palette: IntArray,
  )

  @JvmStatic
  external fun nativeSnapshot(handle: Long): ByteArray

  @JvmStatic
  external fun nativeSelectWordAt(handle: Long, col: Int, row: Int): Boolean

  @JvmStatic
  external fun nativeExtendSelection(
    handle: Long,
    anchorCol: Int,
    anchorRow: Int,
    col: Int,
    row: Int,
  )

  @JvmStatic
  external fun nativeSelectAll(handle: Long): Boolean

  @JvmStatic
  external fun nativeClearSelection(handle: Long)

  @JvmStatic
  external fun nativeGetSelectionText(handle: Long): ByteArray?

  @JvmStatic
  external fun nativeModes(handle: Long): Int

  @JvmStatic
  external fun nativeTapTarget(handle: Long, col: Int, row: Int): ByteArray?
}

/**
 * Thin adapter exposing [GhosttyBridge] through [TerminalNativeBridge] without requiring
 * `si.goat.mobile.terminal` to import `expo.modules.*`.
 */
object GhosttyTerminalNativeBridge : TerminalNativeBridge {
  override fun nativeCreate(
    cols: Int,
    rows: Int,
    cellWidth: Int,
    cellHeight: Int,
    foreground: Int,
    background: Int,
    cursor: Int,
    palette: IntArray,
  ): Long = GhosttyBridge.nativeCreate(cols, rows, cellWidth, cellHeight, foreground, background, cursor, palette)

  override fun nativeDestroy(handle: Long) = GhosttyBridge.nativeDestroy(handle)

  override fun nativeFeed(handle: Long, data: ByteArray): ByteArray = GhosttyBridge.nativeFeed(handle, data)

  override fun nativeResize(
    handle: Long,
    cols: Int,
    rows: Int,
    cellWidth: Int,
    cellHeight: Int,
  ): ByteArray = GhosttyBridge.nativeResize(handle, cols, rows, cellWidth, cellHeight)

  override fun nativeScroll(handle: Long, rows: Int) = GhosttyBridge.nativeScroll(handle, rows)

  override fun nativeSetTheme(
    handle: Long,
    foreground: Int,
    background: Int,
    cursor: Int,
    palette: IntArray,
  ) = GhosttyBridge.nativeSetTheme(handle, foreground, background, cursor, palette)

  override fun nativeSnapshot(handle: Long): ByteArray = GhosttyBridge.nativeSnapshot(handle)

  override fun nativeSelectWordAt(handle: Long, col: Int, row: Int): Boolean =
    GhosttyBridge.nativeSelectWordAt(handle, col, row)

  override fun nativeExtendSelection(
    handle: Long,
    anchorCol: Int,
    anchorRow: Int,
    col: Int,
    row: Int,
  ) = GhosttyBridge.nativeExtendSelection(handle, anchorCol, anchorRow, col, row)

  override fun nativeSelectAll(handle: Long): Boolean = GhosttyBridge.nativeSelectAll(handle)

  override fun nativeClearSelection(handle: Long) = GhosttyBridge.nativeClearSelection(handle)

  override fun nativeGetSelectionText(handle: Long): ByteArray? = GhosttyBridge.nativeGetSelectionText(handle)

  override fun nativeModes(handle: Long): Int = GhosttyBridge.nativeModes(handle)

  override fun nativeTapTarget(handle: Long, col: Int, row: Int): ByteArray? = GhosttyBridge.nativeTapTarget(handle, col, row)
}
