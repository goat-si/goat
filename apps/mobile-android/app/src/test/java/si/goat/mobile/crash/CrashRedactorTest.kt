package si.goat.mobile.crash

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CrashRedactorTest {

    @Test
    fun scrubsUrlCredentialsSecretQueryParamsHeadersTokensAndJwts() {
        val raw = buildString {
            appendLine("Connect failed: https://alice:s3cr3tPass@relay.example.com:8443/pair?pen=invite_secret_12345&route=lan&access_token=tok_abc987#code_verifier=verif_999")
            appendLine("Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturePayloadHere")
            appendLine("Proxy-Authorization: Basic dXNlcjpwYXNzMTIz")
            appendLine("Cookie: session=abc123; csrf=xyz789; theme=dark")
            appendLine("X-Api-Key: sk-live-1234567890abcdef123456")
            appendLine("""payload={"noiseKey":"nk_secret_value","room_key":"rk_99999","device_code":"dc_55555","entitlement":"ent_777"}""")
            appendLine("keys: ghp_1234567890abcdefghij1234567890abcd AIzaSyDummyKeyValue1234567890abcdefg AKIAIOSFODNN7EXAMPLE")
            appendLine("contact: developer.ops+test@example.org")
        }

        val redacted = CrashRedactor.redactText(raw)

        val forbidden = listOf(
            "alice:s3cr3tPass",
            "s3cr3tPass",
            "invite_secret_12345",
            "tok_abc987",
            "verif_999",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "signaturePayloadHere",
            "dXNlcjpwYXNzMTIz",
            "session=abc123",
            "csrf=xyz789",
            "sk-live-1234567890abcdef123456",
            "nk_secret_value",
            "rk_99999",
            "dc_55555",
            "ent_777",
            "ghp_1234567890abcdefghij1234567890abcd",
            "AIzaSyDummyKeyValue1234567890abcdefg",
            "AKIAIOSFODNN7EXAMPLE",
            "developer.ops+test@example.org",
        )
        for (secret in forbidden) {
            assertFalse("Expected secret '$secret' to be redacted in:\n$redacted", redacted.contains(secret))
        }
        assertTrue("Host should remain diagnosable", redacted.contains("relay.example.com:8443/pair"))
        assertTrue("Non-secret route param may remain", redacted.contains("route=lan"))
        assertTrue("Email marker expected", redacted.contains("[REDACTED_EMAIL]"))
    }

    @Test
    fun scrubsClosedAndTruncatedPemPrivateKeysLinearly() {
        val closedPem = """
            error loading key:
            -----BEGIN EC PRIVATE KEY-----
            MHcCAQEEIPsecretKeyMaterialLineOne
            secretKeyMaterialLineTwo==
            -----END EC PRIVATE KEY-----
            after marker
        """.trimIndent()
        val redactedClosed = CrashRedactor.redactText(closedPem)
        assertFalse(redactedClosed.contains("MHcCAQEEIPsecretKeyMaterialLineOne"))
        assertFalse(redactedClosed.contains("secretKeyMaterialLineTwo"))
        assertTrue(redactedClosed.contains("[REDACTED_PRIVATE_KEY]"))
        assertTrue(redactedClosed.contains("after marker"))

        val truncatedPem = """
            truncated trace:
            -----BEGIN PRIVATE KEY-----
            MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSj
            unclosedSecretBodyWithoutFooter
        """.trimIndent()
        val redactedTruncated = CrashRedactor.redactText(truncatedPem)
        assertFalse(redactedTruncated.contains("MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSj"))
        assertFalse(redactedTruncated.contains("unclosedSecretBodyWithoutFooter"))
        assertTrue(redactedTruncated.contains("[REDACTED_PRIVATE_KEY]"))

        // Malformed unclosed prefix line must not shadow a subsequent real private key block.
        val shadowedPem = """
            -----BEGIN MALFORMED PREFIX WITHOUT CLOSING DASHES
            -----BEGIN PRIVATE KEY-----
            ShadowedSecretKeyBody123456
            -----END PRIVATE KEY-----
            tail
        """.trimIndent()
        val redactedShadowed = CrashRedactor.redactText(shadowedPem)
        assertFalse(redactedShadowed.contains("ShadowedSecretKeyBody123456"))
        assertTrue(redactedShadowed.contains("[REDACTED_PRIVATE_KEY]"))
        assertTrue(redactedShadowed.contains("tail"))
    }

    @Test
    fun scrubsLocalFilePathsWhilePreservingKotlinAndJavaStackFrames() {
        val raw = buildString {
            appendLine("java.io.FileNotFoundException: /data/user/0/si.goat.goat2.native/no_backup/secret.db (Permission denied)")
            appendLine("also /data/user_de/0/si.goat.goat2.native/files/key.bin and /storage/emulated/0/Download/private.txt")
            appendLine("desktop /Users/alex/projects/repo/token.json /home/dev/secrets.env file:///sdcard/DCIM/img.jpg")
            appendLine("windows D:\\Users\\Alex\\AppData\\Local\\secret.txt")
            appendLine("\tat si.goat.mobile.core.LiveHostStorage.open(LiveHostStorage.kt:142)")
            appendLine("\tat si.goat.mobile.GoatNativeApplication.onCreate(GoatNativeApplication.kt:155)")
        }

        val redacted = CrashRedactor.redactText(raw)

        val forbiddenPaths = listOf(
            "/data/user/0/si.goat.goat2.native/no_backup/secret.db",
            "/data/user_de/0/si.goat.goat2.native/files/key.bin",
            "/storage/emulated/0/Download/private.txt",
            "/Users/alex/projects/repo/token.json",
            "/home/dev/secrets.env",
            "/sdcard/DCIM/img.jpg",
            "D:\\Users\\Alex\\AppData\\Local\\secret.txt",
        )
        for (path in forbiddenPaths) {
            assertFalse("Expected path '$path' to be redacted in:\n$redacted", redacted.contains(path))
        }
        assertTrue(
            "Kotlin stack frame must stay readable",
            redacted.contains("at si.goat.mobile.core.LiveHostStorage.open(LiveHostStorage.kt:142)"),
        )
        assertTrue(
            "Second stack frame must stay readable",
            redacted.contains("at si.goat.mobile.GoatNativeApplication.onCreate(GoatNativeApplication.kt:155)"),
        )
    }

    @Test
    fun formatsCyclicAndHostileThrowablesWithoutOverflowOrCrash() {
        val root = RuntimeException("root secret token=super_secret_token_999")
        val mid = IllegalStateException("mid /home/alice/key.pem", root)
        root.addSuppressed(mid)

        val formatted = CrashRedactor.formatThrowable(
            throwable = mid,
            maxFrames = 16,
            maxCauseDepth = 6,
        )
        assertFalse(formatted.stackTrace.contains("super_secret_token_999"))
        assertFalse(formatted.stackTrace.contains("/home/alice/key.pem"))
        assertTrue(formatted.stackTrace.contains("IllegalStateException"))
        assertTrue(formatted.stackTrace.contains("Caused by:"))

        val hostile = object : RuntimeException() {
            override val message: String
                get() = throw IllegalStateException("hostile message getter")
        }
        val hostileFormatted = CrashRedactor.formatThrowable(hostile)
        assertEquals("", hostileFormatted.message)
        assertTrue(hostileFormatted.stackTrace.isNotEmpty())
    }

    @Test
    fun surrogateSafeTruncationNeverSplitsUtf16Pairs() {
        val emoji = "\uD83D\uDE80"
        val repeated = emoji.repeat(100)
        val truncated = CrashRedactor.truncateUtf8Safely(repeated, maxBytes = 15)
        val bytes = truncated.toByteArray(Charsets.UTF_8)
        assertTrue("Expected <= 15 UTF-8 bytes, got ${bytes.size}", bytes.size <= 15)
        for (i in truncated.indices) {
            val ch = truncated[i]
            if (Character.isHighSurrogate(ch)) {
                assertTrue("Dangling high surrogate at index $i", i + 1 < truncated.length && Character.isLowSurrogate(truncated[i + 1]))
            }
        }
    }
}
