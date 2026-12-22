package si.goat.mobile

import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/**
 * Wave 12G-Android: 1:1 React Native parity for agent awareness (subagent capsule + composer triggers),
 * PR inline hunk review + decision history + prompt links, and the cloud account/run cards, project removal,
 * QR approval and incoming share inbox. RN anchors are cited per test; the plan lives in
 * devlog/_plan/261219_wave12g_android_awareness_review_cloud.
 */
class Wave12GAgentReviewCloudTest {

    // ---------------------------------------------------------------------------------------------
    // 4. Static guard over the three new feature directories (DESIGN.md floors, owner brief)
    // ---------------------------------------------------------------------------------------------
    @Test
    fun newFeatureSourcesKeepTypeTouchColorCapsuleAndViewModelFloors() {
        val base = listOf(
            File("src/main/java/si/goat/mobile/features"),
            File("app/src/main/java/si/goat/mobile/features"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile/features"),
        ).firstOrNull { it.isDirectory } ?: error("features dir not found from ${File(".").absolutePath}")
        val expected = mapOf(
            "threads/agents" to listOf("AgentAwarenessModels", "AgentAwarenessViewModel", "SubagentFloatingCapsule", "ComposerTriggerMenu"),
            "prs/review" to listOf("ReviewAndDecisionsModels", "ReviewAndDecisionsViewModel", "PRInlineReviewScreen", "PromptLinksResolver"),
            "inbox" to listOf("DecisionHistoryScreen"),
            "library/projects" to listOf("CloudAndProjectsModels", "CloudAndProjectsViewModel", "CloudWorkspacesScreen", "ProjectsManagerScreen", "QRApprovalAndShareSheet"),
        )
        val forbidden = listOf(
            Regex("""(?<![\d.])(?:[0-9]|1[01])(?:\.\d+)?\.sp\b""") to "text below the 12sp floor",
            Regex("""labelSmall""") to "labelSmall is 11sp",
            Regex("""Color\(0x""") to "raw color literal (use GoatTheme.colors)",
            Regex("""181818""") to "legacy #181818",
            Regex("""AutoAwesome|Sparkle""", RegexOption.IGNORE_CASE) to "AI-slop glyph",
            Regex("""(?i)emerald|amber|violet""") to "raw accent hue",
            Regex("""\bVerticalDivider\b|\bHorizontalDivider\b|\bDivider\(""") to "hairline divider",
            Regex("""java\.util\.Base64|android\.util\.Base64""") to "Base64 class unavailable (minSdk 24) or stubbed in JVM tests",
        )
        val hits = mutableListOf<String>()
        expected.forEach { (dir, names) ->
            val folder = File(base, dir)
            names.forEach { name ->
                if (!File(folder, "$name.kt").isFile) hits += "missing $dir/$name.kt"
            }
            // The inbox folder is older than Wave 12G, which added only its named screen; the other folders are checked whole.
            val files = folder.walkTopDown().filter { it.isFile && (dir != "inbox" || it.nameWithoutExtension in names) }
            for (file in files) {
                val path = file.relativeTo(base).path
                if (file.extension != "kt") {
                    hits += "unexpected non-Kotlin file $path"
                    continue
                }
                val name = file.nameWithoutExtension
                val lines = file.readLines()
                // Files added after Wave 12G follow the repository limit (check-native-mobile-ratchets.ts).
                val maxLines = if (name in names) 600 else 800
                if (lines.size >= maxLines) hits += "$path has ${lines.size} lines (must be under $maxLines)"
                val text = lines.joinToString("\n")
                lines.forEachIndexed { i, line ->
                    forbidden.forEach { (re, why) -> if (re.containsMatchIn(line)) hits += "$path:${i + 1} $why: ${line.trim()}" }
                }
                if (name.endsWith("ViewModel")) {
                    if (!Regex(""":\s*ViewModel\(\)""").containsMatchIn(text)) hits += "$path must subclass androidx.lifecycle.ViewModel"
                    if (!text.contains("import androidx.lifecycle.ViewModel")) hits += "$path must import androidx.lifecycle.ViewModel"
                    if (!text.contains("viewModelScope")) hits += "$path must launch on viewModelScope"
                }
                if (name.endsWith("Screen") || name.endsWith("Sheet") || name.endsWith("Capsule") || name.endsWith("Menu")) {
                    if (!text.contains("48.dp") && !text.contains("MinTouchTarget")) hits += "$path has no 48dp touch target"
                    if (!text.contains("contentDescription") && !text.contains("semantics")) hits += "$path has no TalkBack labels"
                }
                if (name == "SubagentFloatingCapsule" && Regex("""RoundedCornerShape\(""").findAll(text).count() > 1) {
                    hits += "SubagentFloatingCapsule.kt must use exactly one capsule shape (no inner rounded pills)"
                }
            }
        }
        val tests = base.resolve("../../../../../../test/java/si/goat/mobile").canonicalFile
        val waveFiles = tests.listFiles().orEmpty().filter { it.name.startsWith("Wave12G") && it.extension == "kt" }
        assertTrue("Wave12G test sources not found", waveFiles.any { it.name == "Wave12GAgentReviewCloudTest.kt" })
        waveFiles.forEach { kt ->
            val count = kt.readLines().size
            if (count >= 600) hits += "${kt.name} has $count lines (must be under 600)"
        }
        if (hits.isNotEmpty()) fail("Wave 12G floors violated:\n" + hits.joinToString("\n"))
    }
}
