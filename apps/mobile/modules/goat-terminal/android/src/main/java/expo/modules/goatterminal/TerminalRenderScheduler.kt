package expo.modules.goatterminal

/**
 * Decides when the terminal view renders. Output is fed to the terminal as it arrives (so replies to device queries
 * and the byte order stay as they were), but the expensive part (a full-grid snapshot, its decode and the draw) runs
 * at most once per display frame, and not at all while the view is hidden: detached, scrolled or covered out of
 * sight, or its activity stopped. A view that comes back renders once with everything it missed. Free of Android
 * types so plain JVM tests cover it; GoatTerminalView drives it with Choreographer frame callbacks.
 */
internal class TerminalRenderScheduler(
  private val requestFrame: () -> Unit,
  private val cancelFrame: () -> Unit,
) {
  var visible = false
    private set
  private var dirty = false
  private var frameRequested = false

  /** The grid changed (new output): render in the next frame, or once the view shows again. */
  fun invalidate() {
    dirty = true
    requestIfNeeded()
  }

  /** A synchronous render (a gesture, a resize) just drew the latest grid. */
  fun rendered() {
    dirty = false
  }

  fun setVisible(value: Boolean) {
    if (visible == value) return
    visible = value
    if (!value && frameRequested) {
      frameRequested = false
      cancelFrame()
    }
    requestIfNeeded()
  }

  /** The requested frame arrived: true when it should render. */
  fun onFrame(): Boolean {
    frameRequested = false
    if (!visible || !dirty) return false
    dirty = false
    return true
  }

  private fun requestIfNeeded() {
    if (visible && dirty && !frameRequested) {
      frameRequested = true
      requestFrame()
    }
  }
}
