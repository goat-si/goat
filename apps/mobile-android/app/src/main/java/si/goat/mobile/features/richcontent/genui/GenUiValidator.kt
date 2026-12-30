package si.goat.mobile.features.richcontent.genui

import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.livehtml.utf8ByteCountUpTo

/** Validates a card in Rust (`rich_validate_genui_card_json`). In a build without the library a card shows its source. */
fun parseGenUiCard(code: String, streaming: Boolean = false): GenUiParseResult =
    RustWave2RichContentAdapter.validateGenUiCardOrNull(code, streaming)
        ?: GenUiParseResult.Failure("core_unavailable", "GenUI cards need the Rust library", incomplete = streaming)

private val FORBIDDEN_KEYS: Set<String> = setOf(
    "__proto__",
    "constructor",
    "prototype",
    "tostring",
    "valueof",
    "hasownproperty",
)

private fun asciiLowercase(value: String): String {
    if (value.none { it in 'A'..'Z' }) return value
    return buildString(value.length) {
        for (ch in value) append(if (ch in 'A'..'Z') (ch.code + 32).toChar() else ch)
    }
}

private fun isAsciiIdentifierChar(c: Int): Boolean =
    (c in 48..57) || (c in 65..90) || (c in 97..122) || c == 95 || c == 45 || c == 46

/** Returns true if [value] is a safe GenUI ASCII identifier (`1..=64` of `[A-Za-z0-9_.-]`, non-forbidden). */
fun isValidGenUiIdentifier(value: String): Boolean =
    value.length in 1..MAX_IDENTIFIER_CHARS && value.all { isAsciiIdentifierChar(it.code) } && asciiLowercase(value) !in FORBIDDEN_KEYS

private fun failPath(code: String, message: String): Nothing = throw GenUiValidationException(code, message)

private fun hasUriScheme(lower: String): Boolean {
    val cps = lower.codePoints().toArray()
    if (cps.isEmpty() || !(cps[0] == 0x212A || cps[0] in 'a'.code..'z'.code)) return false
    for (k in 1 until cps.size) {
        val c = cps[k]
        if (c == ':'.code) return true
        val ok = c == 0x212A || c in 'a'.code..'z'.code || c in '0'.code..'9'.code || c == '+'.code || c == '.'.code || c == '-'.code
        if (!ok) return false
    }
    return false
}

/**
 * Validates a workspace-relative path for `open_file` like Rust `validate_genui_relative_path`. Rust checks the card before
 * its templates are filled in, so the app checks the final path again.
 */
fun validateGenUiRelativePath(raw: String): String {
    if (raw.isEmpty() || utf8ByteCountUpTo(raw, MAX_RELATIVE_PATH_BYTES) > MAX_RELATIVE_PATH_BYTES) {
        failPath("invalid_path", "relativePath must be 1..=$MAX_RELATIVE_PATH_BYTES bytes")
    }
    if (raw.any { it.code < 0x20 || it.code == 0x7f }) failPath("invalid_path", "relativePath contains control characters")
    val normalized = raw.replace('\\', '/')
    val lower = asciiLowercase(normalized)
    if (normalized.startsWith("/") || hasUriScheme(lower) || lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c")) {
        failPath("unsafe_path", "relativePath must be workspace-relative")
    }
    if (normalized.startsWith("~")) failPath("unsafe_path", "relativePath cannot start with ~")
    if (normalized.split('/').any { it.isEmpty() || it == "." || it == ".." }) {
        failPath("unsafe_path", "relativePath cannot contain empty, `.`, or `..` segments")
    }
    return normalized
}
