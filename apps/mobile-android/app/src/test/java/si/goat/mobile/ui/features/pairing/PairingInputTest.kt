package si.goat.mobile.ui.features.pairing

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.pairing.flow.ClassifiedPairingInput
import si.goat.mobile.features.pairing.flow.HostAndCode
import si.goat.mobile.features.pairing.flow.PairingInput
import si.goat.mobile.features.pairing.flow.PenChannelMismatch
import si.goat.mobile.features.pairing.flow.UnrecognizedReason
import si.goat.mobile.features.pairing.flow.pairingScreenCopy
import si.goat.mobile.features.pairing.flow.resolveConnectHubIntent

/** Cases ported from RN pairingClipboard.test.ts and pairing.test.ts. */
class PairingInputTest {
    private val token = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8w"
    private val bare = "goat2://pair?pen=$token"
    private val releasePen = ClassifiedPairingInput.PenLink(bare, "goat2", null)

    private fun classify(raw: String, channel: PenChannel? = PenChannel.RELEASE) = PairingInput.classify(raw, channel)

    @Test
    fun penChannelForScheme_mapsDevAndRelease() {
        assertEquals(PenChannel.DEV, PairingInput.penChannelForScheme("goat2-dev"))
        assertEquals(PenChannel.DEV, PairingInput.penChannelForScheme("goat-dev"))
        assertEquals(PenChannel.RELEASE, PairingInput.penChannelForScheme("goat2"))
        assertEquals(PenChannel.RELEASE, PairingInput.penChannelForScheme("goat2-preview"))
        assertEquals(PenChannel.RELEASE, PairingInput.penChannelForScheme("goat"))
        assertEquals(null, PairingInput.penChannelForScheme("t3code"))
    }

    @Test
    fun extractsBareQuotedWrappedAndEmbeddedPenLinks() {
        assertEquals(releasePen, classify(bare))
        assertEquals(releasePen, classify(" “goat2://pair?pen=${token.take(20)}\n${token.drop(20)}” "))
        assertEquals(releasePen, classify("Pair my Mac with: goat2://pair?pen=$token. Thanks!"))
        assertEquals(releasePen, classify("goat2://pair?pen=$token&utm_source=copy"))
    }

    @Test
    fun flagsChannelMismatch() {
        assertEquals(null, (classify("goat2-preview://pair?pen=$token") as ClassifiedPairingInput.PenLink).channelMismatch)
        assertEquals(null, (classify("goat://pair?pen=$token") as ClassifiedPairingInput.PenLink).channelMismatch)
        val dev = "goat2-dev://pair?pen=$token"
        assertEquals(
            ClassifiedPairingInput.PenLink(dev, "goat2-dev", PenChannelMismatch(PenChannel.RELEASE, PenChannel.DEV, "goat2-dev")),
            classify(dev),
        )
        assertEquals(
            ClassifiedPairingInput.PenLink(bare, "goat2", PenChannelMismatch(PenChannel.DEV, PenChannel.RELEASE, "goat2")),
            classify(bare, PenChannel.DEV),
        )
    }

    @Test
    fun preservesHubLinks() {
        assertEquals(
            ClassifiedPairingInput.HubLink("https://hub.tail1234.ts.net/pair#token=hub-secret", "https://hub.tail1234.ts.net", "hub-secret"),
            classify("goat2://pair?pairingUrl=https%3A%2F%2Fhub.tail1234.ts.net%2Fpair%23token%3Dhub-secret", null),
        )
        assertEquals(
            ClassifiedPairingInput.HubLink("http://[fd7a:115c:a1e0::9]:3773/#token=ip6-tok", "http://[fd7a:115c:a1e0::9]:3773", "ip6-tok"),
            classify("t3code://pair?pairingUrl=http%3A%2F%2F%5Bfd7a%3A115c%3Aa1e0%3A%3A9%5D%3A3773%2F%23token%3Dip6-tok", null),
        )
        assertEquals(
            ClassifiedPairingInput.HubLink("https://hub.tail1234.ts.net/#token=abc123", "https://hub.tail1234.ts.net", "abc123"),
            classify("Open https://hub.tail1234.ts.net/#token=abc123 to pair", null),
        )
    }

    @Test
    fun detectsBareSasCodesOnly() {
        assertEquals(ClassifiedPairingInput.SasCode("482917"), classify("482917"))
        assertEquals(ClassifiedPairingInput.SasCode("482917"), classify("  482 917  "))
        assertEquals(ClassifiedPairingInput.Unrecognized(UnrecognizedReason.NOT_GOAT_QR), classify("code is 482917"))
    }

    @Test
    fun rejectsOtherInputBeforeDialling() {
        assertEquals(ClassifiedPairingInput.Empty, classify(""))
        assertEquals(ClassifiedPairingInput.Unrecognized(UnrecognizedReason.NOT_GOAT_QR), classify("t3code://pair?pen=$token"))
        assertEquals(ClassifiedPairingInput.Unrecognized(UnrecognizedReason.MISSING_PEN_PARAM), classify("goat2://pair"))
        assertEquals(ClassifiedPairingInput.Unrecognized(UnrecognizedReason.NOT_GOAT_QR), classify("WIFI:S:HomeNet;T:WPA;P:secret;;"))
        assertEquals(ClassifiedPairingInput.Unrecognized(UnrecognizedReason.NON_PAIRING_URL), classify("https://example.com/welcome"))
    }

    @Test
    fun approvalQrCodesGoToTheSheetAndExternalApprovalLinksAreRefused() {
        val mesh = "goat2-approve:mesh/v1?c=abc"
        assertEquals(ClassifiedPairingInput.ApprovalQr(mesh), classify(mesh))
        assertEquals(ClassifiedPairingInput.ApproveQrInvalid, classify("goat2://approve?c=abc"))
        assertEquals(ClassifiedPairingInput.ApproveQrInvalid, classify("goat2-dev://mesh-join?c=abc"))
    }

    @Test
    fun buildPairingUrlFollowsRn() {
        assertEquals("http://192.168.1.100:3773/#token=pairing-token", PairingInput.buildPairingUrl("192.168.1.100:3773", "pairing-token"))
        assertEquals("https://remote.example.com/#token=pairing-token", PairingInput.buildPairingUrl("remote.example.com", "pairing-token"))
        assertEquals("https://192.168.1.100:3773/#token=pairing-token", PairingInput.buildPairingUrl("https://192.168.1.100:3773", "pairing-token"))
        assertEquals(
            "https://remote.example.com/#token=pairing-token",
            PairingInput.buildPairingUrl("https://remote.example.com/?host=https%3A%2F%2Fother.example.com", "pairing-token"),
        )
    }

    @Test
    fun parsePairingUrlReadsHostedLinks() {
        assertEquals(
            HostAndCode("https://desktop.tailnet.ts.net", "pairing-token"),
            PairingInput.parsePairingUrl("https://app.t3.codes/pair?host=https%3A%2F%2Fdesktop.tailnet.ts.net%2F#token=pairing-token"),
        )
        assertEquals(HostAndCode("https://hub.example.com", "abc"), PairingInput.parsePairingUrl("https://hub.example.com/x?token=abc"))
        assertEquals(HostAndCode("not a url", ""), PairingInput.parsePairingUrl("not a url"))
    }

    @Test
    fun looksLikeGoat2PairingKnowsTheCodeAndPenPorts() {
        assertTrue(PairingInput.looksLikeGoat2Pairing("100.101.102.103", "482913"))
        assertTrue(PairingInput.looksLikeGoat2Pairing("192.168.1.20", " 482 913 "))
        assertTrue(PairingInput.looksLikeGoat2Pairing("100.101.102.103:47021", ""))
        assertTrue(PairingInput.looksLikeGoat2Pairing("http://[fd7a:115c:a1e0::9]:47022/", "x"))
        assertFalse(PairingInput.looksLikeGoat2Pairing("192.168.1.100:3773", "pairing-token"))
        assertFalse(PairingInput.looksLikeGoat2Pairing("https://hub.tail1234.ts.net", "1234567"))
        assertFalse(PairingInput.looksLikeGoat2Pairing("hub.example.com:470210", ""))
    }

    @Test
    fun intentFollowsRouteParamsThenSavedEnvironments() {
        assertEquals(ConnectHubIntent.ADD_ROUTE, resolveConnectHubIntent("hub", routeFor = "env-1", savedEnvironmentCount = 0))
        assertEquals(ConnectHubIntent.ADD_SERVER, resolveConnectHubIntent("add-server", null, 2))
        assertEquals(ConnectHubIntent.HUB, resolveConnectHubIntent(null, null, 0))
        assertEquals(ConnectHubIntent.CHANGE_HUB, resolveConnectHubIntent(null, null, 1))
        assertEquals(ConnectHubIntent.CHANGE_HUB, resolveConnectHubIntent("add-route", null, 1))
        assertEquals("Change machine", pairingScreenCopy(ConnectHubIntent.CHANGE_HUB).title)
        assertEquals("Pair another machine", pairingScreenCopy(ConnectHubIntent.ADD_SERVER).title)
    }
}
