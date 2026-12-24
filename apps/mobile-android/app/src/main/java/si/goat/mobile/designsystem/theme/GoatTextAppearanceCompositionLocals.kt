package si.goat.mobile.designsystem.theme

import android.content.Context
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.sp
import java.lang.ref.WeakReference
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.roundToInt
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.settings.readSavedTextAppearance

/**
 * The reader's text settings (Settings > Appearance), applied app-wide as RN does
 * (apps/mobile/src/lib/appearancePreferences.ts, resolveTextScaleVariables and resolveAppearance).
 *
 * [codeFontPt] is null until the person turns on a custom code size; code then follows [textSizePt].
 */
@Immutable
data class GoatTextAppearance(
    val textSizePt: Int = DEFAULT_TEXT_SIZE_PT,
    val codeFontPt: Int? = null,
    val codeWordBreak: Boolean = false,
    val renderMath: Boolean = true,
) {
    val textScale: Float get() = textSizePt.coerceIn(TEXT_SIZE_RANGE).toFloat() / DEFAULT_TEXT_SIZE_PT

    internal val typeScale: GoatTypeScale by lazy { GoatType.DefaultScale.resizedFor(this) }
    internal val monoStyle: TextStyle by lazy { code(GoatTokens.DefaultMonoStyle) }
    internal val tabularNumericStyle: TextStyle by lazy { text(GoatTokens.DefaultTabularNumericStyle) }

    /** [style] at the chosen text size. */
    fun text(style: TextStyle): TextStyle =
        if (!style.fontSize.isSp) style else style.resized(max(MIN_FONT_SP, (style.fontSize.value * textScale).roundToInt()))

    /** [style] at the custom code size, or at the text size while there is none. */
    fun code(style: TextStyle): TextStyle =
        if (codeFontPt == null) text(style) else style.resized(max(MIN_FONT_SP, codeFontPt.coerceIn(CODE_SIZE_RANGE)))

    /** Keeps the line height in proportion and never below the Hangul floor (INV-07). */
    private fun TextStyle.resized(size: Int): TextStyle {
        if (!fontSize.isSp || fontSize.value == size.toFloat()) return this
        if (!lineHeight.isSp) return copy(fontSize = size.sp)
        val floor = ceil(size * GoatTokens.MIN_HANGUL_LINE_HEIGHT_RATIO).toInt()
        val proportional = (lineHeight.value * size / fontSize.value).roundToInt()
        return copy(fontSize = size.sp, lineHeight = max(floor, proportional).sp)
    }

    companion object {
        const val DEFAULT_TEXT_SIZE_PT: Int = 16
        /** The hard floor for text on every surface (DESIGN.md INV-07). */
        private const val MIN_FONT_SP = 12
        /** The sizes Settings offers. An earlier version saved smaller ones; they read as the minimum. */
        val TEXT_SIZE_RANGE: IntRange = MIN_FONT_SP..22
        val CODE_SIZE_RANGE: IntRange = MIN_FONT_SP..18
    }
}

/**
 * Static like [LocalGoatColors]: a change redraws everything under the theme, so call sites that read
 * [GoatTokens.MonoStyle] or [GoatType] directly pick up the new sizes in the same pass.
 */
val LocalGoatTextAppearance = staticCompositionLocalOf { GoatTextAppearance() }

/** [style] at the reader's text size, for a style outside the type scale. Read it while composing, like [GoatTokens.MonoStyle]. */
internal fun readerTextStyle(style: TextStyle): TextStyle = GoatTextAppearanceStore.current.text(style)

/** [style] at the reader's code size, for a monospace style outside the type scale. */
internal fun readerCodeStyle(style: TextStyle): TextStyle = GoatTextAppearanceStore.current.code(style)

/** Process-wide holder behind [LocalGoatTextAppearance]: the settings write to it and the root theme reads it. */
internal object GoatTextAppearanceStore {
    private val state = MutableStateFlow(GoatTextAppearance())
    private var themedApp = WeakReference<Context>(null)

    val current: GoatTextAppearance get() = state.value

    /** Loads the saved settings on the first themed frame, so the app never starts at the default size and jumps. */
    @Synchronized
    fun attach(context: Context): StateFlow<GoatTextAppearance> {
        val app = context.applicationContext ?: context
        if (themedApp.get() !== app) {
            themedApp = WeakReference(app)
            state.value = readSavedTextAppearance(app)
        }
        return state.asStateFlow()
    }

    /**
     * Before [attach] there is no theme to update, and the first frame reads the saved value itself. [readSaved] runs
     * under the lock, so of two overlapping settings changes the newest one stays.
     */
    @Synchronized
    fun publish(context: Context?, readSaved: () -> GoatTextAppearance): GoatTextAppearance {
        val saved = readSaved()
        if (context != null && themedApp.get() === (context.applicationContext ?: context)) state.value = saved
        return saved
    }

    @Synchronized
    internal fun resetForTests() {
        themedApp = WeakReference(null)
        state.value = GoatTextAppearance()
    }
}
