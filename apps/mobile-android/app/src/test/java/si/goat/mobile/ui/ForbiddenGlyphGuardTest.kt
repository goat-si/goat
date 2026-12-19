package si.goat.mobile.ui

import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.File

/**
 * Permanent guard (mirror of the React Native MNB-09 ratchet): no AI-slop glyphs and no legacy
 * `#181818` dark canvas color literal anywhere in the native Android Kotlin sources.
 *
 * DESIGN.md §1.2 item 2 (`ICON-SYSTEM-01`) forbids sparkles, magic wands, rockets, ghosts and
 * anatomical brains. Recessed Precision (§2.1) replaced the `#181818` dark canvas with `#0B0B0D`.
 */
class ForbiddenGlyphGuardTest {

    private val forbiddenPatterns: List<Pair<String, Regex>> = listOf(
        "AutoAwesome icon" to Regex("""\bAutoAwesome\w*"""),
        "Sparkle icon or name" to Regex("""Sparkle""", RegexOption.IGNORE_CASE),
        "MagicWand icon" to Regex("""MagicWand""", RegexOption.IGNORE_CASE),
        "AutoFix (magic wand) icon" to Regex("""\bAutoFix\w*"""),
        "Rocket icon" to Regex("""\bIcons\.\w+\.Rocket\w*"""),
        "Forbidden icon import (also catches aliased imports)" to Regex(
            """^\s*import\s+androidx\.compose\.material\.icons\.[\w.]*\.(Rocket|AutoAwesome|AutoFix|Sparkle|MagicWand)\w*""",
        ),
        "AI-slop emoji" to Regex("\u2728|\uD83D\uDE80|\uD83E\uDDE0|\uD83D\uDC7B"),
        "legacy #181818 dark canvas color" to Regex("""0x[fF]{2}181818\b"""),
    )

    @Test
    fun noForbiddenGlyphOrLegacyCanvasInAndroidKotlinSources() {
        val root = sourceRoot()
        val files = root.walkTopDown().filter { it.isFile && it.extension == "kt" }.toList()
        assertTrue("expected Kotlin sources under $root", files.size > 50)

        val hits = mutableListOf<String>()
        files.forEach { file ->
            file.readLines().forEachIndexed { index, line ->
                forbiddenPatterns.forEach { (label, pattern) ->
                    if (pattern.containsMatchIn(line)) {
                        hits += "${file.relativeTo(root)}:${index + 1} $label: ${line.trim()}"
                    }
                }
            }
        }
        if (hits.isNotEmpty()) {
            fail("Forbidden glyphs or colors found (DESIGN.md ICON-SYSTEM-01, §2.1):\n" + hits.joinToString("\n"))
        }
    }

    @Test
    fun guardPatternsCatchKnownViolations() {
        val samples = listOf(
            "Icon(Icons.Rounded.AutoAwesome, contentDescription = null)",
            "val SparkleIcon = 1",
            "Icons.Outlined.AutoFixHigh",
            "Icons.Rounded.RocketLaunch",
            "import androidx.compose.material.icons.rounded.RocketLaunch as LaunchIcon",
            "Text(\"\u2728 New\")",
            "Text(\"\uD83D\uDE80 Launch\")",
            "val DarkScreen = Color(0xFF181818)",
        )
        samples.forEach { sample ->
            assertTrue(
                "guard must flag: $sample",
                forbiddenPatterns.any { (_, pattern) -> pattern.containsMatchIn(sample) },
            )
        }
        assertTrue(
            "fixture strings that quote another platform's hex are not color literals",
            forbiddenPatterns.none { (_, pattern) -> pattern.containsMatchIn("GoatHexColor(hex: 0x141414)") },
        )
    }

    private fun sourceRoot(): File {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile"),
            File("app/src/main/java/si/goat/mobile"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Android Kotlin sources not found from ${File(".").absolutePath}")
    }
}
