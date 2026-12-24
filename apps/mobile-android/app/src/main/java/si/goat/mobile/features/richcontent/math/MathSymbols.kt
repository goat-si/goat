package si.goat.mobile.features.richcontent.math

/**
 * Symbol and operator lookup tables for the bounded native LaTeX math subset.
 */
internal object MathSymbols {

    /** Lowercase Greek letters (rendered italic in standard math typography). */
    val LOWERCASE_GREEK: Map<String, String> = mapOf(
        "alpha" to "\u03B1",
        "beta" to "\u03B2",
        "gamma" to "\u03B3",
        "delta" to "\u03B4",
        "epsilon" to "\u03F5",
        "varepsilon" to "\u03B5",
        "zeta" to "\u03B6",
        "eta" to "\u03B7",
        "theta" to "\u03B8",
        "vartheta" to "\u03D1",
        "iota" to "\u03B9",
        "kappa" to "\u03BA",
        "varkappa" to "\u03F0",
        "lambda" to "\u03BB",
        "mu" to "\u03BC",
        "nu" to "\u03BD",
        "xi" to "\u03BE",
        "omicron" to "\u03BF",
        "pi" to "\u03C0",
        "varpi" to "\u03D6",
        "rho" to "\u03C1",
        "varrho" to "\u03F1",
        "sigma" to "\u03C3",
        "varsigma" to "\u03C2",
        "tau" to "\u03C4",
        "upsilon" to "\u03C5",
        "phi" to "\u03D5",
        "varphi" to "\u03C6",
        "chi" to "\u03C7",
        "psi" to "\u03C8",
        "omega" to "\u03C9",
    )

    /** Uppercase Greek letters (rendered upright in standard math typography). */
    val UPPERCASE_GREEK: Map<String, String> = mapOf(
        "Gamma" to "\u0393",
        "Delta" to "\u0394",
        "Theta" to "\u0398",
        "Lambda" to "\u039B",
        "Xi" to "\u039E",
        "Pi" to "\u03A0",
        "Sigma" to "\u03A3",
        "Upsilon" to "\u03A5",
        "Phi" to "\u03A6",
        "Psi" to "\u03A8",
        "Omega" to "\u03A9",
    )

    /** Binary operators, relations, and arrows (spaced as operators in layout). */
    val OPERATORS_AND_RELATIONS: Map<String, String> = mapOf(
        // Binary operators
        "pm" to "\u00B1",
        "mp" to "\u2213",
        "times" to "\u00D7",
        "cdot" to "\u00B7",
        "div" to "\u00F7",
        "ast" to "\u2217",
        "star" to "\u22C6",
        "circ" to "\u2218",
        "bullet" to "\u2022",
        "oplus" to "\u2295",
        "ominus" to "\u2296",
        "otimes" to "\u2297",
        "cup" to "\u222A",
        "cap" to "\u2229",
        "setminus" to "\u2216",
        "wedge" to "\u2227",
        "land" to "\u2227",
        "vee" to "\u2228",
        "lor" to "\u2228",
        // Relations
        "approx" to "\u2248",
        "neq" to "\u2260",
        "ne" to "\u2260",
        "leq" to "\u2264",
        "le" to "\u2264",
        "geq" to "\u2265",
        "ge" to "\u2265",
        "equiv" to "\u2261",
        "sim" to "\u223C",
        "simeq" to "\u2243",
        "cong" to "\u2245",
        "propto" to "\u221D",
        "ll" to "\u226A",
        "gg" to "\u226B",
        "in" to "\u2208",
        "notin" to "\u2209",
        "ni" to "\u220B",
        "subset" to "\u2282",
        "supset" to "\u2283",
        "subseteq" to "\u2286",
        "supseteq" to "\u2287",
        "perp" to "\u22A5",
        "parallel" to "\u2225",
        "mid" to "\u2223",
        "models" to "\u22A8",
        "vdash" to "\u22A2",
        "colon" to ":",
        // Arrows
        "to" to "\u2192",
        "rightarrow" to "\u2192",
        "leftarrow" to "\u2190",
        "gets" to "\u2190",
        "leftrightarrow" to "\u2194",
        "Rightarrow" to "\u21D2",
        "implies" to "\u21D2",
        "Leftarrow" to "\u21D0",
        "Leftrightarrow" to "\u21D4",
        "iff" to "\u21D4",
        "mapsto" to "\u21A6",
        "uparrow" to "\u2191",
        "downarrow" to "\u2193",
    )

    /** Big display operators that stack limits above and below when subscripted/superscripted. */
    val BIG_OPERATORS: Map<String, String> = mapOf(
        "sum" to "\u2211",
        "prod" to "\u220F",
        "coprod" to "\u2210",
        "bigcup" to "\u22C3",
        "bigcap" to "\u22C2",
        "bigoplus" to "\u2A01",
        "bigotimes" to "\u2A02",
        "lim" to "lim",
        "max" to "max",
        "min" to "min",
        "sup" to "sup",
        "inf" to "inf",
        "limsup" to "lim sup",
        "liminf" to "lim inf",
        "argmax" to "arg max",
        "argmin" to "arg min",
    )

    /** Integral operators (drawn tall; limits attach to the side). */
    val INTEGRAL_OPERATORS: Map<String, String> = mapOf(
        "int" to "\u222B",
        "iint" to "\u222C",
        "iiint" to "\u222D",
        "oint" to "\u222E",
    )

    val INTEGRAL_GLYPHS: Set<String> = INTEGRAL_OPERATORS.values.toSet()

    /** Named upright mathematical functions (sin, log, det, etc.). */
    val NAMED_FUNCTIONS: Set<String> = setOf(
        "sin", "cos", "tan", "sec", "csc", "cot",
        "arcsin", "arccos", "arctan",
        "sinh", "cosh", "tanh", "coth",
        "log", "ln", "exp", "det", "dim", "gcd", "hom", "ker", "deg", "arg", "Pr", "mod",
    )

    /** Miscellaneous upright mathematical symbols. */
    val MISC_SYMBOLS: Map<String, String> = mapOf(
        "infty" to "\u221E",
        "partial" to "\u2202",
        "nabla" to "\u2207",
        "forall" to "\u2200",
        "exists" to "\u2203",
        "nexists" to "\u2204",
        "neg" to "\u00AC",
        "lnot" to "\u00AC",
        "emptyset" to "\u2205",
        "varnothing" to "\u2205",
        "dots" to "\u2026",
        "ldots" to "\u2026",
        "cdots" to "\u22EF",
        "vdots" to "\u22EE",
        "ddots" to "\u22F1",
        "angle" to "\u2220",
        "triangle" to "\u25B3",
        "therefore" to "\u2234",
        "because" to "\u2235",
        "hbar" to "\u210F",
        "ell" to "\u2113",
        "Re" to "\u211C",
        "Im" to "\u2111",
        "aleph" to "\u2135",
        "degree" to "\u00B0",
        "prime" to "\u2032",
        "lfloor" to "\u230A",
        "rfloor" to "\u230B",
        "lceil" to "\u2308",
        "rceil" to "\u2309",
        "langle" to "\u27E8",
        "rangle" to "\u27E9",
        "lvert" to "|",
        "rvert" to "|",
        "lVert" to "\u2016",
        "rVert" to "\u2016",
    )

    /** Horizontal spacing commands measured in ems. */
    val SPACING_COMMANDS: Map<String, Float> = mapOf(
        "quad" to 1.0f,
        "qquad" to 2.0f,
        "enspace" to 0.5f,
        "thinspace" to 0.17f,
        "medspace" to 0.22f,
        "thickspace" to 0.28f,
    )

    /** Letters of `\mathbb`, `\mathcal`, `\mathscr` and `\mathfrak`, which Unicode encodes as characters of their own. */
    enum class LetterAlphabet(private val upper: Int, private val lower: Int, private val exceptions: Map<Char, String>) {
        BLACKBOARD(0x1D538, 0x1D552, BLACKBOARD_BOLD),
        SCRIPT(
            0x1D49C,
            0x1D4B6,
            mapOf(
                'B' to "\u212C", 'E' to "\u2130", 'F' to "\u2131", 'H' to "\u210B", 'I' to "\u2110", 'L' to "\u2112",
                'M' to "\u2133", 'R' to "\u211B", 'e' to "\u212F", 'g' to "\u210A", 'o' to "\u2134",
            ),
        ),
        FRAKTUR(
            0x1D504,
            0x1D51E,
            mapOf('C' to "\u212D", 'H' to "\u210C", 'I' to "\u2111", 'R' to "\u211C", 'Z' to "\u2128"),
        ),
        ;

        fun map(char: Char): String = exceptions[char] ?: when (char) {
            in 'A'..'Z' -> String(Character.toChars(upper + (char - 'A')))
            in 'a'..'z' -> String(Character.toChars(lower + (char - 'a')))
            else -> char.toString()
        }
    }

    val ALPHABET_COMMANDS: Map<String, LetterAlphabet>
        get() = ALPHABETS

    private val ALPHABETS: Map<String, LetterAlphabet> by lazy {
        mapOf(
            "mathbb" to LetterAlphabet.BLACKBOARD,
            "mathcal" to LetterAlphabet.SCRIPT,
            "mathscr" to LetterAlphabet.SCRIPT,
            "mathfrak" to LetterAlphabet.FRAKTUR,
        )
    }

    /** Operator and symbol characters typed directly (`×`, `≤`, `∞`) instead of as a command. */
    val DIRECT_OPERATORS: Set<String> by lazy { OPERATORS_AND_RELATIONS.values.toSet() }
    val DIRECT_SYMBOLS: Set<String> by lazy { MISC_SYMBOLS.values.toSet() }

    /** Blackboard bold uppercase letters (`\mathbb{R}` -> `ℝ`). */
    val BLACKBOARD_BOLD: Map<Char, String> = mapOf(
        'C' to "\u2102",
        'E' to "\uD835\uDD3C",
        'F' to "\uD835\uDD3D",
        'H' to "\u210D",
        'N' to "\u2115",
        'P' to "\u2119",
        'Q' to "\u211A",
        'R' to "\u211D",
        'Z' to "\u2124",
    )

    /** Matrix environments supported by `\begin{name}...\end{name}`. */
    val MATRIX_ENVIRONMENTS: Map<String, MathMatrixKind> = mapOf(
        "matrix" to MathMatrixKind.PLAIN,
        "pmatrix" to MathMatrixKind.PAREN,
        "bmatrix" to MathMatrixKind.BRACKET,
        "Bmatrix" to MathMatrixKind.BRACE,
        "vmatrix" to MathMatrixKind.VBAR,
        "Vmatrix" to MathMatrixKind.DOUBLE_VBAR,
        "cases" to MathMatrixKind.CASES,
        "aligned" to MathMatrixKind.ALIGNED,
        "align" to MathMatrixKind.ALIGNED,
        "align*" to MathMatrixKind.ALIGNED,
        "split" to MathMatrixKind.ALIGNED,
        "gathered" to MathMatrixKind.GATHERED,
        "gather" to MathMatrixKind.GATHERED,
        "gather*" to MathMatrixKind.GATHERED,
    )

    /** Accent commands mapping control word name -> [MathAccentKind]. */
    val ACCENT_COMMANDS: Map<String, MathAccentKind> = mapOf(
        "overline" to MathAccentKind.OVERLINE,
        "bar" to MathAccentKind.BAR,
        "hat" to MathAccentKind.HAT,
        "widehat" to MathAccentKind.HAT,
        "vec" to MathAccentKind.VEC,
        "tilde" to MathAccentKind.TILDE,
        "widetilde" to MathAccentKind.TILDE,
        "dot" to MathAccentKind.DOT,
        "ddot" to MathAccentKind.DDOT,
    )

    /** Font-style group commands (`\mathbf{...}`, `\mathrm{...}`, etc.). */
    val FONT_STYLE_COMMANDS: Map<String, MathTextStyle> = mapOf(
        "mathrm" to MathTextStyle.UPRIGHT,
        "operatorname" to MathTextStyle.UPRIGHT,
        "mathbf" to MathTextStyle.BOLD_UPRIGHT,
        "boldsymbol" to MathTextStyle.BOLD_UPRIGHT,
        "mathit" to MathTextStyle.ITALIC,
        "mathsf" to MathTextStyle.SANS,
        "mathtt" to MathTextStyle.MONO,
    )

    /** Named delimiter commands used after `\left` / `\right`. */
    val DELIMITER_COMMANDS: Map<String, MathDelimiter> = mapOf(
        "lfloor" to MathDelimiter.LFLOOR,
        "rfloor" to MathDelimiter.RFLOOR,
        "lceil" to MathDelimiter.LCEIL,
        "rceil" to MathDelimiter.RCEIL,
        "langle" to MathDelimiter.LANGLE,
        "rangle" to MathDelimiter.RANGLE,
        "lvert" to MathDelimiter.PIPE,
        "rvert" to MathDelimiter.PIPE,
        "lVert" to MathDelimiter.DOUBLE_PIPE,
        "rVert" to MathDelimiter.DOUBLE_PIPE,
    )
}
