package si.goat.mobile.features.secrets

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ComposerSecretScannerTest {
    private data class Case(val id: String, val valid: String, val short: String)

    private fun token(prefix: String, count: Int): String = prefix + "a".repeat(count)
    private fun prefix(vararg pieces: String): String = pieces.joinToString("")

    private fun cases(): List<Case> = listOf(
        Case("openai-style-key", token(prefix("s", "k", "-"), 16), token(prefix("s", "k", "-"), 15)),
        Case("github-token", token(prefix("gh", "p", "_"), 20), token(prefix("gh", "p", "_"), 19)),
        Case("github-pat", token(prefix("github", "_", "pat", "_"), 20), token(prefix("github", "_", "pat", "_"), 19)),
        Case("gitlab-token", token(prefix("gl", "pat", "-"), 20), token(prefix("gl", "pat", "-"), 19)),
        Case("xai-api-key", token(prefix("x", "ai", "-"), 20), token(prefix("x", "ai", "-"), 19)),
        Case("google-api-key", token(prefix("A", "I", "z", "a"), 35), token(prefix("A", "I", "z", "a"), 34)),
        Case("google-oauth-token", prefix("ya", "29", ".", "a".repeat(20)), prefix("ya", "29", ".", "a".repeat(19))),
        Case("slack-token", token(prefix("xox", "b", "-"), 10), token(prefix("xox", "b", "-"), 9)),
        Case("goat-mcp-token", token(prefix("goat", "_", "mcp", "_"), 20), token(prefix("goat", "_", "mcp", "_"), 19)),
        Case("goat-share-token", prefix("g2", "s1", ".", "a", ".", "b"), prefix("g2", "s1", ".", "a", ".")),
        Case("aws-access-key", "AKIA" + "A".repeat(16), "AKIA" + "A".repeat(15)),
        Case("stripe-key", token(prefix("s", "k", "_live_"), 20), token(prefix("s", "k", "_live_"), 19)),
        Case("huggingface-token", token(prefix("h", "f", "_"), 20), token(prefix("h", "f", "_"), 19)),
        Case("npm-token", token(prefix("n", "pm", "_"), 20), token(prefix("n", "pm", "_"), 19)),
        Case("pypi-token", token(prefix("pypi", "-"), 20), token(prefix("pypi", "-"), 19)),
        Case("groq-api-key", token(prefix("gsk", "_"), 20), token(prefix("gsk", "_"), 19)),
        Case("perplexity-api-key", token(prefix("pplx", "-"), 20), token(prefix("pplx", "-"), 19)),
        Case("linear-api-key", token(prefix("lin", "_api_"), 20), token(prefix("lin", "_api_"), 19)),
        Case("jwt", prefix("ey", "J", "abcde", ".", "fghij", ".", "klmno"), prefix("ey", "J", "abcd", ".", "fghij", ".", "klmno")),
        Case("bearer-auth", token("Bearer ", 0) + "a".repeat(16), token("Bearer ", 0) + "a".repeat(15)),
    )

    @Test
    fun everyTokenRuleHasPositiveAndOneShorterCase() {
        for (case in cases()) {
            val input = if (case.id == "bearer-auth") case.valid else "value " + case.valid
            val found = ComposerSecretScanner.detect(input)
            assertEquals(case.id, 1, found.size)
            assertEquals(case.id, case.valid.removePrefix("Bearer "), found.single().value)
            assertTrue(case.id, ComposerSecretScanner.detect(if (case.id == "bearer-auth") case.short else "value " + case.short).isEmpty())
        }
    }

    @Test
    fun pemBlockAndHeaderAreDetected() {
        val dash = "-".repeat(5)
        val begin = dash + "BEGIN " + "RSA " + "PRIVATE KEY" + dash
        val end = dash + "END " + "RSA " + "PRIVATE KEY" + dash
        val body = "A".repeat(32)
        val block = begin + "\n" + body + "\n" + end
        assertEquals("pem-private-key-block", ComposerSecretScanner.detect(block).single().ruleId)
        assertEquals("pem-private-key-header", ComposerSecretScanner.detect(begin + "\n" + body).single().ruleId)
        assertTrue(ComposerSecretScanner.detect(begin.dropLast(1)).isEmpty())
    }

    @Test
    fun boundariesAndSpecificRuleWinOverBearer() {
        val key = token(prefix("gh", "p", "_"), 20)
        assertTrue(ComposerSecretScanner.detect("x$key").isEmpty())
        assertEquals(1, ComposerSecretScanner.detect("($key)").size)
        val text = "Authorization: Bearer $key and " + token(prefix("s", "k", "-"), 16)
        val found = ComposerSecretScanner.detect(text)
        assertEquals(listOf("github-token", "openai-style-key"), found.map { it.ruleId })
        assertEquals(key, found.first().value)
    }

    @Test
    fun assignmentsAndPublicNames() {
        val key = token(prefix("s", "k", "-"), 16)
        val quoted = ComposerSecretScanner.detect("export OPENAI_KEY = \"$key\"").single()
        assertEquals("OPENAI_KEY", quoted.name)
        val publicPrefixes = listOf("NEXT_PUBLIC_", "NUXT_PUBLIC_", "EXPO_PUBLIC_", "PUBLIC_", "VITE_", "REACT_APP_", "VUE_APP_", "GATSBY_", "STORYBOOK_")
        for (publicPrefix in publicPrefixes) assertTrue(ComposerSecretScanner.detect(publicPrefix + "KEY=$key").isEmpty())
        val ownName = token(prefix("gh", "p", "_"), 20)
        assertEquals("GITHUB_TOKEN", ComposerSecretScanner.detect(ownName + "=x").single().name)
        assertFalse(ComposerSecretScanner.isValidSecretName(prefix("MY_", ownName)))
        assertFalse(ComposerSecretScanner.isValidSecretName(ownName))
    }

    @Test
    fun aqKeysAndNonSecrets() {
        val aq = token(prefix("A", "Q", "."), 20)
        assertEquals("google-api-key", ComposerSecretScanner.detect(aq).single().ruleId)
        assertTrue(ComposerSecretScanner.detect(token(prefix("A", "Q", "."), 19)).isEmpty())
        val prose = "git " + "a".repeat(40) + " /tmp/" + "a".repeat(40) + ".pem ordinary prose"
        assertTrue(ComposerSecretScanner.detect(prose).isEmpty())
    }

    @Test
    fun redactionMaskAndNames() {
        val key = token(prefix("s", "k", "-"), 20)
        val detected = ComposerSecretScanner.detect(key).single()
        assertFalse(detected.toString().contains(key))
        assertEquals(prefix("s", "k", "-") + "••••" + "aaaa", ComposerSecretScanner.mask(key))
        assertEquals("••••", ComposerSecretScanner.mask("short-value"))
        assertEquals("API_KEY_2", ComposerSecretScanner.uniqueName("API_KEY", setOf("API_KEY")))
        val long = "A".repeat(64)
        assertEquals(64, ComposerSecretScanner.uniqueName(long, setOf(long)).length)
        assertTrue(ComposerSecretScanner.uniqueName(long, setOf(long)).endsWith("_2"))
    }

    @Test
    fun scanTimeStaysLinearForNearMatches() {
        val near = (prefix("s", "k", "-") + "a".repeat(15)).repeat(60_000).take(1_000_000)
        val large = (prefix("s", "k", "-") + "a".repeat(15)).repeat(240_000).take(4_000_000)
        val first = System.nanoTime()
        ComposerSecretScanner.detect(near)
        val firstElapsed = System.nanoTime() - first
        val second = System.nanoTime()
        ComposerSecretScanner.detect(large)
        val secondElapsed = System.nanoTime() - second
        assertTrue(secondElapsed < firstElapsed * 10 + 200_000_000L)
    }
}
