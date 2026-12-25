package si.goat.mobile.ui.features.pairing

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import si.goat.mobile.features.pairing.pairing.PairingDiagnosis
import si.goat.mobile.features.pairing.pairing.PairingDiagnosticStep
import si.goat.mobile.features.pairing.pairing.PairingDiagnosticStepId
import si.goat.mobile.features.pairing.pairing.PairingDiagnosticStepState
import si.goat.mobile.features.pairing.flow.PenNotPairedReasons
import si.goat.mobile.features.pairing.flow.formatNotPairedReason
import si.goat.mobile.features.pairing.flow.formatPairingCode
import si.goat.mobile.features.pairing.flow.pairingDiagnosticStepTitle
import si.goat.mobile.features.pairing.flow.pairingDiagnosticsCopy

class PairingNotPairedCopyTest {

    @Test
    fun offlineOverridesAnyReasonAndNeverSuggestsLocalNetworkSettings() {
        val result = formatNotPairedReason(
            reason = PenNotPairedReasons.UNREACHABLE_NETWORK,
            isOffline = true,
        )
        assertEquals(
            "This phone is offline. Connect to Wi-Fi or cellular, then try again.",
            result.message,
        )
        assertFalse(result.showLocalNetworkSettings)
    }

    @Test
    fun refusedInviteMapsToChannelAndFreshQrGuidance() {
        val result = formatNotPairedReason(PenNotPairedReasons.REFUSED_INVITE)
        assertEquals(
            "The machine refused this invite. It may already be used, expired, or from a different GOAT channel (Dev vs release). Show a new QR code on GOAT Desktop.",
            result.message,
        )
        assertFalse(result.showLocalNetworkSettings)
    }

    @Test
    fun unreachableTailnetPreservesTailscaleGuidance() {
        val result = formatNotPairedReason(PenNotPairedReasons.UNREACHABLE_TAILNET)
        assertEquals(
            "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake.",
            result.message,
        )
        assertFalse(result.showLocalNetworkSettings)
    }

    @Test
    fun unreachableLanNetworkUsesAndroidCopyWithoutIosLocalNetworkPrompt() {
        val result = formatNotPairedReason(PenNotPairedReasons.UNREACHABLE_NETWORK)
        assertEquals(
            "Can't reach this machine. Check the phone is on the same network as the machine, the machine is awake, or turn on Tailscale on both and pair again.",
            result.message,
        )
        assertFalse(result.showLocalNetworkSettings)
        assertFalse(result.message.contains("Local Network"))
    }

    @Test
    fun unreachableServerMapsToOnlineAndAwakeGuidance() {
        val result = formatNotPairedReason(PenNotPairedReasons.UNREACHABLE_SERVER)
        assertEquals(
            "Could not reach the machine for pairing. Check that your phone is online and GOAT Desktop is awake, then try again.",
            result.message,
        )
        assertFalse(result.showLocalNetworkSettings)
    }

    @Test
    fun streamClosedAndInterruptedPre202MapToDroppedConnectionGuidance() {
        val expected =
            "Connection dropped before the machine answered. If your network switched, try scanning or pasting again."
        val closed = formatNotPairedReason(PenNotPairedReasons.STREAM_CLOSED)
        val interrupted = formatNotPairedReason(PenNotPairedReasons.INTERRUPTED_PRE_202)
        assertEquals(expected, closed.message)
        assertEquals(expected, interrupted.message)
        assertFalse(closed.showLocalNetworkSettings)
        assertFalse(interrupted.showLocalNetworkSettings)
    }

    @Test
    fun unknownReasonPassesThroughVerbatim() {
        val custom = "custom protocol failure"
        val result = formatNotPairedReason(custom)
        assertEquals(custom, result.message)
        assertFalse(result.showLocalNetworkSettings)
    }

    @Test
    fun formatPairingCodeGroupsSixDigitsAndTrimsOtherValues() {
        assertEquals("482 917", formatPairingCode("482917"))
        assertEquals("001 234", formatPairingCode(" 001 234 "))
        assertEquals("1234", formatPairingCode(" 1234 "))
        assertEquals("abc", formatPairingCode("abc"))
    }

    @Test
    fun pairingDiagnosticsCopyCoversAndroidNetworkTailnetOfflineHubTokenAndFallback() {
        val baseSteps = listOf(
            PairingDiagnosticStep(PairingDiagnosticStepId.NETWORK, PairingDiagnosticStepState.FAILED),
            PairingDiagnosticStep(PairingDiagnosticStepId.HUB, PairingDiagnosticStepState.UNCHECKED),
            PairingDiagnosticStep(PairingDiagnosticStepId.TOKEN, PairingDiagnosticStepState.UNCHECKED),
        )

        assertEquals("Tailscale", pairingDiagnosticStepTitle(PairingDiagnosticStepId.NETWORK, tailnet = true))
        assertEquals("Network", pairingDiagnosticStepTitle(PairingDiagnosticStepId.NETWORK, tailnet = false))
        assertEquals("Computer responds", pairingDiagnosticStepTitle(PairingDiagnosticStepId.HUB, tailnet = false))
        assertEquals("Pairing code", pairingDiagnosticStepTitle(PairingDiagnosticStepId.TOKEN, tailnet = true))

        assertEquals(
            "This phone is offline. Connect to Wi\u2011Fi or cellular, then try again.",
            pairingDiagnosticsCopy(
                PairingDiagnosis(baseSteps, PairingDiagnosticStepId.NETWORK, offline = true, tailnet = true),
                "err",
            ),
        )
        assertEquals(
            "Can't reach the computer over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the computer. If it is on, check the computer is awake.",
            pairingDiagnosticsCopy(
                PairingDiagnosis(baseSteps, PairingDiagnosticStepId.NETWORK, offline = false, tailnet = true),
                "err",
            ),
        )
        assertEquals(
            "Can't reach this address. Check the phone is on the same network as the computer, or use the computer's Tailscale QR code.",
            pairingDiagnosticsCopy(
                PairingDiagnosis(baseSteps, PairingDiagnosticStepId.NETWORK, offline = false, tailnet = false),
                "err",
            ),
        )
        assertEquals(
            "The address answered, but not as a computer with a GOAT this app can use. Check the address and that GOAT on the computer is up to date.",
            pairingDiagnosticsCopy(
                PairingDiagnosis(baseSteps, PairingDiagnosticStepId.HUB, offline = false, tailnet = false),
                "Wrong protocol",
            ),
        )
        assertEquals(
            "The computer rejected the pairing code. It may be used or expired. Show a new QR code on the computer and scan again.",
            pairingDiagnosticsCopy(
                PairingDiagnosis(baseSteps, PairingDiagnosticStepId.TOKEN, offline = false, tailnet = false),
                "Used token",
            ),
        )
        assertEquals(
            "Invalid address",
            pairingDiagnosticsCopy(
                PairingDiagnosis(baseSteps, failedStep = null, offline = false, tailnet = false),
                "Invalid address",
            ),
        )
    }
}
