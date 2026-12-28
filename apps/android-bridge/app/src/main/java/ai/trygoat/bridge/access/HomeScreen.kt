package ai.trygoat.bridge.access

/** Tells whether the home screen is all that can be seen. */
object HomeScreen {
    /**
     * [read] holds every window with the top one first, also the overlays of accessibility services. [home] is the default launcher
     * and [own] is this app, whose bar and cover do not count. Whatever cannot be named counts as lying above the home screen.
     */
    fun isInFront(read: ScreenRead, home: String?, own: String): Boolean {
        val at = read.windows.indexOfFirst { it.kind == WindowKind.APPLICATION && !it.bounds.isEmpty }
        val launcher = read.windows.getOrNull(at) ?: return false
        if (home == null || launcher.packageName != home || !launcher.isActive || !fills(launcher, read.size)) return false
        return read.windows.take(at).all { above ->
            above.bounds.isEmpty || above.packageName == own ||
                // Tablets show a bar of the launcher.
                (above.kind == WindowKind.SYSTEM && above.packageName in setOf(ScreenPolicy.SYSTEM_UI, home) && ScreenPolicy.isThin(above, read.size))
        }
    }

    /** Android leaves the part below a system bar out of the bounds. */
    private fun fills(window: UiWindow, size: ScreenSize): Boolean {
        val bar = ScreenPolicy.barSize(size)
        val bounds = window.bounds
        return bounds.left <= bar && bounds.top <= bar && bounds.right >= size.width - bar && bounds.bottom >= size.height - bar
    }
}
