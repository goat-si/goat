package si.goat.mobile.features.richcontent.math

/**
 * Hostile-input bounds for the native LaTeX math parser and layout engine.
 * Anything beyond these caps falls back to the code block RN shows when math is off.
 */
object MathLimits {
    const val MAX_TEX_LENGTH: Int = 4_096
    const val MAX_NESTING_DEPTH: Int = 16
    const val MAX_AST_NODES: Int = 512
    const val MAX_MATRIX_ROWS: Int = 12
    const val MAX_MATRIX_COLS: Int = 12
    const val MAX_MATRIX_CELLS: Int = 64
}

/** Font style applied to a rendered math run. */
enum class MathTextStyle {
    ITALIC,
    UPRIGHT,
    BOLD_UPRIGHT,
    BOLD_ITALIC,
    SANS,
    MONO,
}

/** Stretchy delimiter kinds for `\left` / `\right` and matrix brackets. */
enum class MathDelimiter {
    NONE,
    LPAREN,
    RPAREN,
    LBRACKET,
    RBRACKET,
    LBRACE,
    RBRACE,
    PIPE,
    DOUBLE_PIPE,
    LFLOOR,
    RFLOOR,
    LCEIL,
    RCEIL,
    LANGLE,
    RANGLE,
}

/** Supported LaTeX accents above a math body. */
enum class MathAccentKind(val glyph: String?) {
    OVERLINE(null),
    BAR("\u00AF"),
    HAT("\u02C6"),
    VEC("\u2192"),
    TILDE("\u02DC"),
    DOT("\u02D9"),
    DDOT("\u00A8"),
}

/** Supported LaTeX matrix and multi-line environments. */
enum class MathMatrixKind(
    val left: MathDelimiter,
    val right: MathDelimiter,
    val leftAlignColumns: Boolean = false,
) {
    PLAIN(MathDelimiter.NONE, MathDelimiter.NONE),
    PAREN(MathDelimiter.LPAREN, MathDelimiter.RPAREN),
    BRACKET(MathDelimiter.LBRACKET, MathDelimiter.RBRACKET),
    BRACE(MathDelimiter.LBRACE, MathDelimiter.RBRACE),
    VBAR(MathDelimiter.PIPE, MathDelimiter.PIPE),
    DOUBLE_VBAR(MathDelimiter.DOUBLE_PIPE, MathDelimiter.DOUBLE_PIPE),
    CASES(MathDelimiter.LBRACE, MathDelimiter.NONE, leftAlignColumns = true),
    ALIGNED(MathDelimiter.NONE, MathDelimiter.NONE, leftAlignColumns = true),
    GATHERED(MathDelimiter.NONE, MathDelimiter.NONE),
}

/** AST of the bounded LaTeX subset supported by the native Compose math renderer. */
sealed interface MathNode {
    data class Row(val items: List<MathNode>) : MathNode

    data class Run(
        val text: String,
        val style: MathTextStyle,
        val isOperator: Boolean = false,
        val isBigOperator: Boolean = false,
        /** Size against the surrounding text. Sums and integrals grow in display style only. */
        val glyphScale: Float = 1f,
    ) : MathNode

    data class Space(val emWidth: Float) : MathNode

    /** `\frac`, or without a [rule] the stacked pair of `\binom`. */
    data class Fraction(val numerator: MathNode, val denominator: MathNode, val rule: Boolean = true) : MathNode

    data class Root(val body: MathNode, val index: MathNode? = null) : MathNode

    data class Script(
        val base: MathNode,
        val subscript: MathNode? = null,
        val superscript: MathNode? = null,
        val stackLimits: Boolean = false,
    ) : MathNode

    data class Delimited(
        val left: MathDelimiter,
        val right: MathDelimiter,
        val body: MathNode,
    ) : MathNode

    data class Accent(val kind: MathAccentKind, val body: MathNode) : MathNode

    /** `\boxed`: a frame around [body]. */
    data class Boxed(val body: MathNode) : MathNode

    /** `\overbrace` ([over]) or `\underbrace`. Its label is the limit of an enclosing [Script]. */
    data class Brace(val body: MathNode, val over: Boolean) : MathNode

    data class Matrix(val kind: MathMatrixKind, val rows: List<List<MathNode>>) : MathNode
}

/** Result of parsing a LaTeX math expression against the bounded subset and hostile-input caps. */
sealed interface MathParseResult {
    data class Supported(val root: MathNode) : MathParseResult
    data class Unsupported(val reason: String) : MathParseResult
}
