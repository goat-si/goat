package ai.trygoat.bridge.ui

enum class SetupStep { APP_INFO, SCREEN_CONTROL, NOTIFICATIONS, BATTERY, PAIRING }

data class SetupState(
    val restrictionCleared: Boolean,
    val screenControl: Boolean,
    val notifications: Boolean,
    val batteryExempt: Boolean,
    val paired: Boolean,
) {
    /** Android only lets screen control be turned on once the restriction is gone, so that also proves the first step. */
    fun isDone(step: SetupStep): Boolean = when (step) {
        SetupStep.APP_INFO -> restrictionCleared || screenControl
        SetupStep.SCREEN_CONTROL -> screenControl
        SetupStep.NOTIFICATIONS -> notifications
        SetupStep.BATTERY -> batteryExempt
        SetupStep.PAIRING -> paired
    }

    /** The first open step. It moves on by itself when the person comes back from Android settings. */
    val current: SetupStep? get() = SetupStep.entries.firstOrNull { !isDone(it) }
}

