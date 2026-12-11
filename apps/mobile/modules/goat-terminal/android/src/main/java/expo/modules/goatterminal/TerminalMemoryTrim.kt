package expo.modules.goatterminal

internal enum class TerminalTrimAction { NONE, CACHES, RETAINED_OUTPUT }

/** ComponentCallbacks2 trim levels (kept here so plain JVM tests can use them). */
internal object TerminalTrimLevel {
  const val RUNNING_MODERATE = 5
  const val RUNNING_LOW = 10
  const val RUNNING_CRITICAL = 15
  const val UI_HIDDEN = 20
  const val BACKGROUND = 40
  const val MODERATE = 60
  const val COMPLETE = 80
}

/**
 * What a terminal view gives back at a trim level. Hidden UI drops what it can rebuild (the decoded frame); real
 * pressure, while running low or once the process is a kill candidate, also trims the replay history. The running
 * levels sit below UI_HIDDEN, so they are matched one by one.
 */
internal fun terminalTrimAction(level: Int): TerminalTrimAction = when {
  level >= TerminalTrimLevel.MODERATE -> TerminalTrimAction.RETAINED_OUTPUT
  level >= TerminalTrimLevel.UI_HIDDEN -> TerminalTrimAction.CACHES
  level >= TerminalTrimLevel.RUNNING_LOW -> TerminalTrimAction.RETAINED_OUTPUT
  else -> TerminalTrimAction.NONE
}
