package si.goat.mobile.features.secrets

import java.io.File
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Mistakes that would leave part of a key in the message, or make a long paste freeze the app. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ComposerSecretScannerBoundaryTest {
    private val openAi = "s" + "k-" + "Ab1".repeat(8)
    private val gitHub = "gh" + "p_" + "Ab1".repeat(12)
    private val dash = "-".repeat(5)

    private fun pem(body: String) = dash + "BEGIN PRIVATE" + " KEY" + dash + body + dash + "END PRIVATE" + " KEY" + dash

    @Test
    fun aPublicNameHidesOnlyItsOwnValue() {
        assertEquals(listOf(openAi), ComposerSecretScanner.detect("VITE_MODE=1 $openAi").map { it.value })
        assertEquals(listOf(gitHub), ComposerSecretScanner.detect("VITE_KEY=$openAi $gitHub").map { it.value })
        assertEquals("OPENAI_API_KEY", ComposerSecretScanner.detect("NAME=x $openAi").single().name)
    }

    @Test
    fun everyPemBlockIsTakenWhole() {
        val first = pem("\n" + "A".repeat(64) + "\nshort==\n")
        val second = pem("\n" + "B".repeat(64) + "\n")
        assertEquals(listOf(first, second), ComposerSecretScanner.detect("$first\n$second").map { it.value })
        val escaped = pem("\\n" + "C".repeat(64) + "\\nshort==\\n")
        assertEquals(escaped, ComposerSecretScanner.detect("KEY=\"$escaped\"").single().value)
    }

    @Test
    fun aFullStopAfterTheKeyIsNotPartOfIt() {
        val jwt = "ey" + "Jabcdef.ghijkl.mnopqr"
        val gitLab = "gl" + "pat-" + "Ab1_".repeat(6)
        for (key in listOf(jwt, gitLab, openAi)) {
            assertEquals(key, ComposerSecretScanner.detect("It is $key.").single().value)
        }
        val bearer = "abcdefgh12345678"
        assertEquals(bearer, ComposerSecretScanner.detect("Bearer $bearer.").single().value)
    }

    @Test
    fun awsKeysAreUpperCase() {
        assertTrue(ComposerSecretScanner.detect("AK" + "IA" + "abcdefghijklmnop").isEmpty())
        assertEquals(1, ComposerSecretScanner.detect("AK" + "IA" + "ABCDEFGH12345678").size)
    }

    @Test
    fun aValueStillBeingTypedDoesNotInvalidateTheName() {
        assertTrue(ComposerSecretScanner.isValidSecretName("API_KEY", "A"))
        assertFalse(ComposerSecretScanner.isValidSecretName("MY_hunter2_KEY", "hunter2"))
    }

    @Test
    fun chainsOfNearMatchesStayLinear() {
        val chains = listOf("ey" + "J.", "ya" + "29.", "ey" + "Jabcde.a.", dash + "BEGIN PRIVATE" + " KEY" + dash, "Bearer ", "g2" + "s1.")
        for (chain in chains) {
            val input = chain.repeat(1_000_000 / chain.length)
            val started = System.nanoTime()
            ComposerSecretScanner.detect(input)
            val elapsedMs = (System.nanoTime() - started) / 1_000_000
            // A quadratic scan of this input takes minutes.
            assertTrue("$chain took $elapsedMs ms", elapsedMs < 5_000)
        }
    }

    /** Runs the token patterns of the shared rules over the shared fixtures: whatever they match, the composer must take out too. */
    @Test
    fun findsEveryTokenTheSharedRulesFind() {
        val folder = generateSequence(File("").absoluteFile) { it.parentFile }.map { File(it, "packages/secret-redaction") }.first { it.isDirectory }
        val rules = JSONObject(File(folder, "rules.json").readText()).getJSONArray("text").let { all -> (0 until all.length()).map(all::getJSONObject) }
            .filter { it.getString("id") in tokenRules }
        assertEquals(tokenRules, rules.map { it.getString("id") }.toSet())
        val patterns = rules.map { it.getString("id") to Regex(it.getString("pattern")) }
        val fixtures = JSONObject(File(folder, "fixtures.json").readText()).getJSONArray("texts")
        val matched = HashMap<String, Int>()
        for (index in 0 until fixtures.length()) {
            val fixture = fixtures.getJSONObject(index)
            // Fixtures that look like a live key are stored in parts, so a repository scanner does not report them.
            val parts = fixture.optJSONArray("inputParts")
            val input = if (parts == null) fixture.getString("input") else (0 until parts.length()).joinToString("") { parts.getString(it) }
            val found = ComposerSecretScanner.detect(input)
            for ((id, pattern) in patterns) {
                for (match in pattern.findAll(input)) {
                    val start = match.range.first + match.groupValues.getOrElse(1) { "" }.length
                    val end = match.range.last + 1
                    // Inside a value of its own NAME, a front-end variable is public on purpose.
                    assertTrue("fixture $index, $id", found.any { it.start <= start && it.end >= end } || "VITE_" in input)
                    matched.merge(id, 1, Int::plus)
                }
            }
        }
        assertTrue("rules without a fixture: ${tokenRules - matched.keys}", matched.size >= tokenRules.size - 2)
    }

    private val tokenRules = setOf(
        "pem-private-key-block", "pem-private-key-header", "jwt", "openai-style-key", "github-token", "github-pat", "gitlab-token", "xai-api-key",
        "google-api-key", "google-oauth-token", "slack-token", "goat-mcp-token", "goat-share-token", "aws-access-key", "stripe-key",
        "huggingface-token", "npm-token", "pypi-token", "groq-api-key", "perplexity-api-key", "linear-api-key",
    )
}
