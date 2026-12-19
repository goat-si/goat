package si.goat.mobile.features.richcontent.code

import androidx.compose.ui.graphics.Color

enum class SyntaxTokenKind {
    KEYWORD,
    STRING,
    NUMBER,
    CONSTANT,
    COMMENT,
    FUNCTION,
    TYPE,
    PROPERTY,
    TAG,
    ATTRIBUTE,
    DIFF_ADD,
    DIFF_REMOVE,
    DIFF_HUNK,
}

data class SyntaxToken(
    val start: Int,
    val end: Int,
    val kind: SyntaxTokenKind,
)

/**
 * Exact syntax token colors matching RN `apps/mobile/src/native/enrichedMarkdownStyle.ts:71-96`.
 */
data class SyntaxColorPalette(
    val keyword: Color,
    val string: Color,
    val number: Color,
    val constant: Color,
    val comment: Color,
    val function: Color,
    val type: Color,
    val property: Color,
    val tag: Color,
    val attribute: Color,
) {
    fun colorFor(kind: SyntaxTokenKind): Color = when (kind) {
        SyntaxTokenKind.KEYWORD -> keyword
        SyntaxTokenKind.STRING -> string
        SyntaxTokenKind.NUMBER -> number
        SyntaxTokenKind.CONSTANT -> constant
        SyntaxTokenKind.COMMENT -> comment
        SyntaxTokenKind.FUNCTION -> function
        SyntaxTokenKind.TYPE -> type
        SyntaxTokenKind.PROPERTY -> property
        SyntaxTokenKind.TAG -> tag
        SyntaxTokenKind.ATTRIBUTE -> attribute
        SyntaxTokenKind.DIFF_ADD -> tag
        SyntaxTokenKind.DIFF_REMOVE -> keyword
        SyntaxTokenKind.DIFF_HUNK -> function
    }

    companion object {
        val Light = SyntaxColorPalette(
            keyword = Color(0xFFCF222E),
            string = Color(0xFF0A3069),
            number = Color(0xFF0550AE),
            constant = Color(0xFF0550AE),
            comment = Color(0xFF6E7781),
            function = Color(0xFF8250DF),
            type = Color(0xFF953800),
            property = Color(0xFF0550AE),
            tag = Color(0xFF116329),
            attribute = Color(0xFF0550AE),
        )

        val Dark = SyntaxColorPalette(
            keyword = Color(0xFFFF7B72),
            string = Color(0xFFA5D6FF),
            number = Color(0xFF79C0FF),
            constant = Color(0xFF79C0FF),
            comment = Color(0xFF8B949E),
            function = Color(0xFFD2A8FF),
            type = Color(0xFFFFA657),
            property = Color(0xFF79C0FF),
            tag = Color(0xFF7EE787),
            attribute = Color(0xFF79C0FF),
        )

        fun forTheme(isDark: Boolean): SyntaxColorPalette = if (isDark) Dark else Light
    }
}

internal enum class LexerMode {
    C_STYLE,
    HASH_SCRIPT,
    MARKUP,
    STYLESHEET,
    JSON,
    SQL,
    DIFF,
    MARKDOWN,
    DASH_COMMENT,
    PERCENT_COMMENT,
    SEMICOLON_COMMENT,
}

internal data class LanguageProfile(
    val mode: LexerMode,
    val keywords: Set<String>,
    val constants: Set<String>,
    val hashComments: Boolean = false,
    val caseInsensitiveKeywords: Boolean = false,
    val tripleQuotes: Boolean = false,
    val backtickStrings: Boolean = false,
    val dollarVariables: Boolean = false,
)

internal object SyntaxLanguageProfiles {
    fun forLanguageId(id: Int): LanguageProfile = when (id) {
        15 -> DIFF_PROFILE
        47, 49 -> MARKDOWN_PROFILE
        36, 37, 38 -> JSON_PROFILE
        1, 3, 33, 68, 75, 78 -> MARKUP_PROFILE
        12, 43, 63, 65 -> STYLESHEET_PROFILE
        67 -> SQL_PROFILE
        4, 5, 57 -> SHELL_PROFILE
        24, 40, 50, 59, 60 -> PYTHON_PROFILE
        9, 16, 17, 23, 29, 46, 51, 55, 61, 70, 71, 79 -> HASH_SCRIPT_PROFILE
        18, 31, 45 -> DASH_COMMENT_PROFILE
        19, 20, 21, 42, 48 -> PERCENT_COMMENT_PROFILE
        2, 8, 44, 76 -> SEMICOLON_COMMENT_PROFILE
        else -> C_STYLE_PROFILE
    }

    private val COMMON_CONSTANTS = setOf(
        "true", "false", "null", "nil", "none", "None", "True", "False",
        "undefined", "NaN", "Infinity", "this", "self", "Self", "super",
    )

    private val C_STYLE_KEYWORDS = setOf(
        "abstract", "as", "async", "await", "bool", "break", "by", "case", "catch", "class",
        "companion", "const", "continue", "crate", "data", "default", "defer", "def", "do",
        "else", "enum", "export", "extends", "extern", "fallthrough", "final", "finally", "fn",
        "for", "from", "fun", "func", "function", "get", "go", "goto", "guard", "if", "impl",
        "implements", "import", "in", "init", "inline", "interface", "internal", "is", "lateinit",
        "let", "loop", "match", "mod", "mut", "namespace", "new", "object", "open", "operator",
        "out", "override", "package", "private", "protected", "pub", "public", "range", "ref",
        "return", "sealed", "select", "set", "static", "struct", "suspend", "switch", "template",
        "throw", "throws", "trait", "try", "type", "typealias", "typedef", "typeof", "unsafe",
        "use", "using", "val", "var", "virtual", "void", "where", "while", "with", "yield",
        "echo", "require", "include", "record", "protocol", "extension", "actor", "comptime",
        "orelse", "errdefer", "contract", "pragma", "mapping", "message", "service", "rpc",
        "syntax", "repeated", "optional", "module", "begin", "end",
    )

    private val PYTHON_KEYWORDS = setOf(
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
        "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in",
        "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise", "return", "try",
        "while", "with", "yield", "func", "var", "const", "export", "signal", "extends",
        "function", "end", "module", "struct", "mutable", "using", "proc", "let",
    )

    private val SHELL_KEYWORDS = setOf(
        "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case",
        "esac", "in", "function", "return", "export", "local", "readonly", "declare", "unset",
        "set", "shift", "exit", "exec", "source", "echo", "printf", "cd", "pwd", "test",
        "param", "foreach", "switch", "try", "catch", "finally", "throw", "filter", "rem",
    )

    private val HASH_SCRIPT_KEYWORDS = setOf(
        "def", "do", "end", "if", "elsif", "else", "unless", "case", "when", "while", "until",
        "for", "in", "class", "module", "return", "yield", "begin", "rescue", "ensure", "raise",
        "require", "include", "extend", "attr_reader", "attr_writer", "attr_accessor", "fn",
        "defmodule", "defp", "with", "FROM", "RUN", "CMD", "COPY", "ADD", "ENV", "ARG", "WORKDIR",
        "EXPOSE", "ENTRYPOINT", "LABEL", "USER", "VOLUME", "resource", "variable", "output",
        "provider", "locals", "data", "query", "mutation", "subscription", "fragment", "type",
        "input", "enum", "scalar", "interface", "union", "schema", "let", "rec", "inherit",
        "my", "our", "sub", "use", "package", "project", "set", "add_executable", "add_library",
    )

    private val SQL_KEYWORDS = setOf(
        "select", "from", "where", "join", "inner", "left", "right", "outer", "full", "cross",
        "on", "as", "and", "or", "not", "in", "is", "null", "like", "ilike", "between", "exists",
        "group", "by", "having", "order", "asc", "desc", "limit", "offset", "union", "all",
        "distinct", "insert", "into", "values", "update", "set", "delete", "create", "alter",
        "drop", "table", "index", "view", "trigger", "primary", "key", "foreign", "references",
        "constraint", "default", "unique", "check", "case", "when", "then", "else", "end",
        "begin", "commit", "rollback", "transaction", "with", "recursive", "returning", "cast",
    )

    private val DASH_KEYWORDS = setOf(
        "local", "function", "end", "if", "then", "elseif", "else", "for", "while", "repeat",
        "until", "do", "return", "break", "in", "and", "or", "not", "module", "import", "exposing",
        "where", "let", "case", "of", "data", "type", "newtype", "class", "instance", "deriving",
    )

    private val PERCENT_KEYWORDS = setOf(
        "module", "export", "import", "case", "of", "end", "fun", "receive", "after", "when",
        "try", "catch", "begin", "function", "if", "elseif", "else", "for", "while", "return",
        "program", "subroutine", "implicit", "none", "integer", "real", "character", "logical",
        "documentclass", "usepackage", "section", "subsection", "textbf", "emph",
    )

    private val SEMICOLON_KEYWORDS = setOf(
        "def", "defn", "defn-", "defmacro", "defprotocol", "defrecord", "deftype", "ns", "let",
        "fn", "if", "when", "cond", "case", "do", "loop", "recur", "try", "catch", "finally",
        "throw", "define", "lambda", "defun", "setq", "progn", "module", "func", "param",
        "result", "local", "export", "import", "memory", "mov", "add", "sub", "jmp", "call", "ret",
    )

    private val DIFF_PROFILE = LanguageProfile(LexerMode.DIFF, emptySet(), emptySet())
    private val MARKDOWN_PROFILE = LanguageProfile(LexerMode.MARKDOWN, emptySet(), emptySet())
    private val JSON_PROFILE = LanguageProfile(LexerMode.JSON, emptySet(), emptySet())
    private val MARKUP_PROFILE = LanguageProfile(LexerMode.MARKUP, emptySet(), emptySet())
    private val STYLESHEET_PROFILE = LanguageProfile(LexerMode.STYLESHEET, emptySet(), emptySet())
    private val C_STYLE_PROFILE = LanguageProfile(
        mode = LexerMode.C_STYLE,
        keywords = C_STYLE_KEYWORDS,
        constants = COMMON_CONSTANTS,
        tripleQuotes = true,
        backtickStrings = true,
    )
    private val PYTHON_PROFILE = LanguageProfile(
        mode = LexerMode.HASH_SCRIPT,
        keywords = PYTHON_KEYWORDS,
        constants = COMMON_CONSTANTS,
        tripleQuotes = true,
    )
    private val SHELL_PROFILE = LanguageProfile(
        mode = LexerMode.HASH_SCRIPT,
        keywords = SHELL_KEYWORDS,
        constants = COMMON_CONSTANTS,
        backtickStrings = true,
        dollarVariables = true,
    )
    private val HASH_SCRIPT_PROFILE = LanguageProfile(
        mode = LexerMode.HASH_SCRIPT,
        keywords = HASH_SCRIPT_KEYWORDS,
        constants = COMMON_CONSTANTS,
        dollarVariables = true,
    )
    private val SQL_PROFILE = LanguageProfile(
        mode = LexerMode.SQL,
        keywords = SQL_KEYWORDS,
        constants = setOf("true", "false", "null"),
        caseInsensitiveKeywords = true,
    )
    private val DASH_COMMENT_PROFILE = LanguageProfile(
        mode = LexerMode.DASH_COMMENT,
        keywords = DASH_KEYWORDS,
        constants = COMMON_CONSTANTS,
    )
    private val PERCENT_COMMENT_PROFILE = LanguageProfile(
        mode = LexerMode.PERCENT_COMMENT,
        keywords = PERCENT_KEYWORDS,
        constants = COMMON_CONSTANTS,
    )
    private val SEMICOLON_COMMENT_PROFILE = LanguageProfile(
        mode = LexerMode.SEMICOLON_COMMENT,
        keywords = SEMICOLON_KEYWORDS,
        constants = COMMON_CONSTANTS,
    )
}
