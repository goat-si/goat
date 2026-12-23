package si.goat.mobile.features.secrets

import java.util.Locale
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.inbox.InboxSecretKind

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class SecretVaultModelsTest {
    private fun route(json: String) = parseSecretRouteTrust(JSONObject(json))

    @Test
    fun onlyAnAbsentRouteIsNeutral() {
        assertEquals(SecretRouteTrustTier.NOT_REPORTED, parseSecretRouteTrust(null).tier)
        assertEquals(SecretRouteTrustTier.NOT_REPORTED, parseSecretRouteTrust(JSONObject.NULL).tier)
        assertFalse(parseSecretRouteTrust(null).tier.inputLocked)
        for (broken in listOf<Any>("local", 1, JSONArray(), JSONObject())) {
            assertEquals(SecretRouteTrustTier.UNVERIFIED, parseSecretRouteTrust(broken).tier)
        }
        assertEquals(SecretRouteTrustTier.UNVERIFIED, route("""{"kind":"quantum_tunnel"}""").tier)
        assertTrue(SecretRouteTrustTier.UNVERIFIED.inputLocked)
    }

    @Test
    fun sealedRelayNeedsAnExplicitLock() {
        assertEquals(SecretRouteTrustTier.PEN_RELAY_SEALED, route("""{"kind":"pen_relay_sealed","penLockEnabled":true}""").tier)
        for (lock in listOf("", ""","penLockEnabled":false""", ""","penLockEnabled":null""", ""","penLockEnabled":"true"""", ""","penLockEnabled":1""")) {
            assertEquals(lock, SecretRouteTrustTier.UNVERIFIED, route("""{"kind":"pen_relay_sealed"$lock}""").tier)
        }
        for (kind in listOf("local", "direct_encrypted", "hub_forwarded_sealed", "hub_web_relayed")) {
            assertEquals(kind, SecretRouteTrustTier.UNVERIFIED, route("""{"kind":"$kind","penLockRequired":true}""").tier)
            assertEquals(kind, SecretRouteTrustTier.UNVERIFIED, route("""{"kind":"$kind","penLockRequired":"yes","penLockEnabled":false}""").tier)
            assertFalse(kind, route("""{"kind":"$kind"}""").tier.inputLocked)
        }
        assertTrue(route("""{"kind":"direct_unpinned_sas"}""").tier.inputLocked)
    }

    @Test
    fun anIntakeWithoutARouteIsUnverified() {
        assertEquals(SecretRouteTrustTier.UNVERIFIED, parseSecretIntake(JSONObject()).route.tier)
        assertFalse(parseSecretIntake(JSONObject("""{"phoneVaultCreate":"true"}""")).phoneVaultCreate)
        assertTrue(parseSecretIntake(JSONObject("""{"phoneVaultCreate":true}""")).phoneVaultCreate)
    }

    @Test
    fun originsThatCouldMisleadAreRefused() {
        assertEquals("https://example.com", canonicalSecretOrigin("HTTPS://Example.com:443/login?next=/"))
        assertEquals("http://localhost:3000", canonicalSecretOrigin("http://localhost:3000"))
        assertEquals("https://[::1]:8443", canonicalSecretOrigin("https://[::1]:8443/a"))
        assertEquals("https://xn--pple-43d.com", canonicalSecretOrigin("https://\u0430pple.com"))
        for (bad in listOf("https://bank.com@evil.com", "javascript:alert(1)", "file:///etc/passwd", "bank.com", "https://", "https://a b.com", "https://a.com:99999")) {
            assertNull(bad, canonicalSecretOrigin(bad))
        }
        assertEquals("https://evil.com", canonicalSecretOrigin("https://evil.com\\@bank.com"))
        val context = parseSecretVaultContext(JSONObject().put("origin", "https://bank.com@evil.com"))
        assertTrue(context.originRejected && context.inputLocked)
        assertFalse(parseSecretVaultContext(JSONObject()).inputLocked)
    }

    @Test
    fun brokenOptionalFieldsNeverFailTheRequest() {
        val context = parseSecretVaultContext(
            JSONObject(
                """{"vaultChoices":[{"id":"a","name":"Work","username":"jun"},{"id":"a","name":"Again"},{"id":" ","name":"x"},{"name":"no id"},7,
                {"id":"b","name":"One","provider":"team"},{"id":"c","name":"Bad","provider":5}],"vaultSkip":"future_reason","previewImageDataUrl":"https://x/y.png"}""",
            ),
        )
        assertEquals(listOf("a" to LOCAL_VAULT_PROVIDER, "b" to "team"), context.choices.map { it.id to it.provider })
        assertNull(context.skip)
        assertNull(context.previewImageDataUrl)
        for (reason in SecretVaultSkipReason.entries) {
            assertEquals(reason, parseSecretVaultContext(JSONObject().put("vaultSkip", reason.wire)).skip)
        }
        assertNull(decodeSecretPreview("data:image/svg+xml;base64,PHN2Zy8+"))
        assertNull(decodeSecretPreview("data:image/png;base64,not an image"))
    }

    @Test
    fun hostTextCannotReorderOrSplitASecurityLine() {
        assertEquals("evil moc.knab", displayLabel("evil\n\u202Emoc.knab\u0007"))
        assertNull(displayLabel("\u200B \u202E"))
        assertEquals(80, displayLabel("x".repeat(500))!!.length)
    }

    @Test
    fun referencesLeaveTheEditableText() {
        val messages = listOf(
            "Deploy with [secret:API_KEY] now",
            "Deploy with [API_KEY](goat-context://v1/secret/0) now",
            "Deploy with API_KEY (saved in `/home/me/.goat2/secrets/files/0123456789abcdef`; read it inside commands and never print it) now",
        )
        for (message in messages) {
            assertEquals(ComposerSecretReferences.Stripped("Deploy with now", listOf("API_KEY")), ComposerSecretReferences.strip(message))
        }
        val plain = "See [docs](https://example.com) and a[0] (saved in the repo)"
        assertEquals(ComposerSecretReferences.Stripped(plain, emptyList()), ComposerSecretReferences.strip(plain))
        val sent = ComposerSecretReferences.outgoingText("Deploy ", listOf("A", "B", "A"))
        assertEquals("Deploy [secret:A] [secret:B]", sent)
        assertEquals(ComposerSecretReferences.Stripped("Deploy", listOf("A", "B")), ComposerSecretReferences.strip(sent))
        assertEquals("Deploy ", ComposerSecretReferences.outgoingText("Deploy ", emptyList()))
    }

    @Test
    fun anOfferCountsOnlyForTheRequestOnScreen() {
        val offer = parseSecretIntake(
            JSONObject(
                """{"routeTrust":{"kind":"local"},"offer":{"meta":{"hostId":"h","threadId":"t","requestId":"r","kind":"code","canonicalOrigin":"https://a.com","expiresAt":1000,"version":1,"suite":"s","intakePub":"${"k".repeat(43)}"},"hostSignPub":"${"p".repeat(43)}","hostSig":"${"g".repeat(86)}"}}""",
            ),
        ).offer!!
        val binding = SecretOfferBinding("t", "r", "code", null, "https://a.com")
        assertTrue(offer.raw.contains("hostSig"))
        assertTrue(offer.isFor("h", binding, nowMs = 999))
        assertFalse(offer.isFor("h", binding, nowMs = 1000))
        assertFalse(offer.isFor("x", binding, nowMs = 0))
        val others = listOf(
            binding.copy(threadId = "x"), binding.copy(requestId = "x"),
            binding.copy(kind = "secret"), binding.copy(delivery = "file"), binding.copy(origin = "https://b.com"), binding.copy(origin = null),
        )
        for (other in others) assertFalse(offer.isFor("h", other, nowMs = 0))
    }

    @Test
    fun anOfferThatCannotBeReadIsNotSkipped() {
        fun unreadable(offer: String) = parseSecretIntake(JSONObject("""{"routeTrust":{"kind":"local"}$offer}""")).offerUnreadable
        assertFalse(unreadable(""))
        assertTrue(unreadable(""","offer":null"""))
        val meta = mapOf(
            "version" to "1", "suite" to "\"s\"", "hostId" to "\"h\"", "threadId" to "\"t\"", "requestId" to "\"r\"", "kind" to "\"secret\"",
            "expiresAt" to "1", "intakePub" to "\"${"k".repeat(43)}\"",
        )
        fun offer(meta: Map<String, String>, pub: String = "p".repeat(43), sig: String = "g".repeat(86)) =
            meta.entries.joinToString(",", ""","offer":{"meta":{""", """},"hostSignPub":"$pub","hostSig":"$sig"}""") { "\"${it.key}\":${it.value}" }
        assertFalse(unreadable(offer(meta)))
        for (name in meta.keys) assertTrue(name, unreadable(offer(meta - name)))
        assertTrue(unreadable(offer(meta + ("canonicalOrigin" to "null"))))
        assertTrue(unreadable(offer(meta + ("delivery" to "1"))))
        for (version in listOf("-1", "1.5", "65536", "\"1\"")) assertTrue(version, unreadable(offer(meta + ("version" to version))))
        for (time in listOf("1.5", "1e30", "true")) assertTrue(time, unreadable(offer(meta + ("expiresAt" to time))))
        assertFalse(unreadable(offer(meta + ("expiresAt" to "1798000000000"))))
        assertTrue(unreadable(offer(meta + ("intakePub" to "\"${"+".repeat(43)}\""))))
        assertTrue(unreadable(offer(meta, pub = "p")))
        assertTrue(unreadable(offer(meta, sig = "")))
        assertTrue(unreadable(""","offer":{"hostId":"h","threadId":"t","requestId":"r","kind":"secret","origin":"https://a.com","expiresAt":1}"""))
        assertTrue(unreadable(""","offer":true"""))
    }

    @Test
    fun everyStateHasCopyInBothLanguages() {
        val korean = SecretVaultStrings.of(Locale.KOREAN)
        val english = SecretVaultStrings.of(Locale.FRENCH)
        for (tier in SecretRouteTrustTier.entries) {
            val route = SecretRouteTrust(tier, "Studio")
            assertNotEquals(tier.name, korean.routeTitle(route), english.routeTitle(route))
            if (tier.inputLocked && tier != SecretRouteTrustTier.CHECKING) assertTrue(tier.name, !korean.routeDetail(route).isNullOrBlank())
        }
        for (reason in SecretVaultSkipReason.entries) assertNotEquals(korean.skip(reason, null), english.skip(reason, null))
        for (kind in SecretReceiptKind.entries) assertNotEquals(korean.receipt(kind, "a.com"), english.receipt(kind, "a.com"))
        assertTrue(english.receipt(SecretReceiptKind.FILE_DELIVERY, "", fileTtlSeconds = 3600).contains("1 hour"))
        assertTrue(english.receipt(SecretReceiptKind.FILE_DELIVERY, "").contains("24 hours"))
        assertEquals("Forwarded via this hub · sealed for the target computer", english.routeTitle(SecretRouteTrust(SecretRouteTrustTier.HUB_FORWARDED_SEALED)))
    }
}
