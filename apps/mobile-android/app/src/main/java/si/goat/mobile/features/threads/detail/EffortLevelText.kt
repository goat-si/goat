package si.goat.mobile.features.threads.detail

import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

/** A reasoning level as a person reads it. [short] goes under a slider with many steps. */
private class EffortWords(@StringRes val full: Int, @StringRes val short: Int = full)

private val EFFORT_WORDS = mapOf(
    "none" to EffortWords(R.string.b33_effort_none),
    "minimal" to EffortWords(R.string.b33_effort_minimal, R.string.b33_effort_minimal_short),
    "low" to EffortWords(R.string.model_picker_effort_low),
    "medium" to EffortWords(R.string.model_picker_effort_medium, R.string.b33_effort_medium_short),
    "high" to EffortWords(R.string.model_picker_effort_high),
    "extra high" to EffortWords(R.string.b33_effort_extra_high, R.string.b33_effort_extra_high_short),
    "max" to EffortWords(R.string.b33_effort_max),
    "ultra" to EffortWords(R.string.b33_effort_ultra),
    "default" to EffortWords(R.string.b30_picker_default),
)

/**
 * The computer names a level in English, and the picker compares it in English. It is translated only where it is drawn. A level
 * this app does not know stays as it came.
 */
@Composable
internal fun effortLevelText(level: String, isShort: Boolean = false): String {
    val words = EFFORT_WORDS[level.trim().lowercase(java.util.Locale.ROOT)] ?: return pickerChoiceLabel(level)
    return stringResource(if (isShort) words.short else words.full)
}
