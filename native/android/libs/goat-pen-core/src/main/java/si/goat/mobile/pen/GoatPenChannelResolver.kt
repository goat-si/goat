package si.goat.mobile.pen

/**
 * Resolves the Pen relay channel for both RN (`si.goat.goat2.mobile[.dev]`) and Native
 * (`si.goat.goat2.native[.dev]`) application IDs, fixing the M0-A Section 1.1 `PenChannel` trap
 * where `startsWith("si.goat.goat2.mobile.dev")` failed to detect `si.goat.goat2.native.dev`.
 */
object GoatPenChannelResolver {
  /**
   * Returns true when the app should target the DEV relay channel, false for RELEASE.
   *
   * Precedence:
   * 1. Explicit [explicitChannel] ("dev" -> true, "release" -> false, case-insensitive)
   * 2. Package name suffix `.dev` (covers `si.goat.goat2.mobile.dev` and `si.goat.goat2.native.dev`)
   */
  fun isDevChannel(packageName: String, explicitChannel: String? = null): Boolean {
    when (explicitChannel?.trim()?.lowercase()) {
      "dev" -> return true
      "release" -> return false
    }
    return packageName.endsWith(".dev") || packageName.startsWith("si.goat.goat2.mobile.dev")
  }
}
