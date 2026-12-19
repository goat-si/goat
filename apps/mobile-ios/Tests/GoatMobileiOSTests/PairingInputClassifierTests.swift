import XCTest
@testable import GoatMobileiOSCore

/// RN pairingClipboard.ts classifyPairingInput, pairing.ts, pairingErrorCopy.ts and pairingDiagnostics.ts.
final class PairingInputClassifierTests: XCTestCase {
    private let penToken = String(repeating: "A", count: 120)

    private func classify(_ raw: String, channel: PenBuildChannel? = .release) -> ClassifiedPairingInput {
        PairingInputClassifier.classify(raw, currentChannel: channel)
    }

    func testEmptyAndBareSasCode() {
        XCTAssertEqual(classify("   "), .empty)
        XCTAssertEqual(classify("123 456"), .sasCode("123456"))
        XCTAssertEqual(classify("123456"), .sasCode("123456"))
        XCTAssertNotEqual(classify("1234567"), .sasCode("1234567"))
    }

    func testBareWrappedAndLineBrokenPenLinks() {
        XCTAssertEqual(classify("goat2://pair?pen=\(penToken)"), .penLink(payload: "goat2://pair?pen=\(penToken)", scheme: "goat2", channelMismatch: nil))
        XCTAssertEqual(classify("\"GOAT2://pair?pen=\(penToken)\"."), .penLink(payload: "goat2://pair?pen=\(penToken)", scheme: "goat2", channelMismatch: nil))
        let half = penToken.prefix(60)
        XCTAssertEqual(classify("goat2://pair?pen=\(half)\n\(penToken.dropFirst(60))"), .penLink(payload: "goat2://pair?pen=\(penToken)", scheme: "goat2", channelMismatch: nil))
        XCTAssertEqual(classify("Open this: goat://pair?pen=\(penToken) thanks"), .penLink(payload: "goat://pair?pen=\(penToken)", scheme: "goat", channelMismatch: nil))
    }

    func testUnsupportedSchemeEmbeddedPenLinkNeverFallsThroughToHub() {
        XCTAssertEqual(classify("see t3code://pair?pen=\(penToken)"), .unrecognized(.notGoatQR))
    }

    func testChannelMismatchBothWays() {
        XCTAssertEqual(
            classify("goat2-dev://pair?pen=\(penToken)", channel: .release),
            .penLink(payload: "goat2-dev://pair?pen=\(penToken)", scheme: "goat2-dev", channelMismatch: PenChannelMismatch(expectedChannel: .release, scannedChannel: .dev, scannedScheme: "goat2-dev"))
        )
        guard case .penLink(_, _, let mismatch?) = classify("goat2://pair?pen=\(penToken)", channel: .dev) else {
            return XCTFail("release link in a Dev build is a mismatch")
        }
        XCTAssertEqual(PairingCopy.channelMismatch(mismatch), "This pairing code is for GOAT 2, not GOAT 2 Dev. Open GOAT 2 Dev on your computer, or scan with GOAT 2 on this phone.")
        XCTAssertNil(PairingInputClassifier.penChannel(forScheme: "t3code"))
    }

    func testHubLinksDirectWrappedHostedAndEmbedded() {
        XCTAssertEqual(classify("https://hub.example.com/#token=abc"), .hubLink(pairingURL: "https://hub.example.com/#token=abc", host: "https://hub.example.com", code: "abc"))
        let wrapped = "goat2://pair?pairingUrl=" + "https://hub.example.com/#token=abc".addingPercentEncoding(withAllowedCharacters: .alphanumerics)!
        XCTAssertEqual(classify(wrapped), .hubLink(pairingURL: "https://hub.example.com/#token=abc", host: "https://hub.example.com", code: "abc"))
        XCTAssertEqual(classify("https://app.goat.si/pair?host=https%3A%2F%2Fhub.local%3A3773%2F#token=t1"), .hubLink(pairingURL: "https://app.goat.si/pair?host=https%3A%2F%2Fhub.local%3A3773%2F#token=t1", host: "https://hub.local:3773", code: "t1"))
        XCTAssertEqual(classify("copy: https://hub.example.com/?token=q1 ok"), .hubLink(pairingURL: "https://hub.example.com/?token=q1", host: "https://hub.example.com", code: "q1"))
    }

    func testRejectedInputs() {
        XCTAssertEqual(classify("https://example.com/docs"), .unrecognized(.nonPairingURL))
        XCTAssertEqual(classify("goat2://pair?foo=1"), .unrecognized(.missingPenParam))
        XCTAssertEqual(classify("WIFI:S:home;T:WPA;P:secret;;"), .unrecognized(.notGoatQR))
        XCTAssertEqual(classify("goat2-approve:mesh/v1?x=1"), .unrecognized(.approvalQR), "approval QRs are 12C's; the pairing classifier never pairs them")
    }

    // qrApproval.ts:42-43,363-377: approval shapes win over any link embedded in them.
    func testApprovalShapedStringsNeverYieldPenOrHubLinks() {
        XCTAssertEqual(classify("goat2-approve:mesh/v1?x=goat2://pair?pen=\(penToken)"), .unrecognized(.approvalQR))
        XCTAssertEqual(classify("GOAT2-APPROVE:web/v1?u=https://hub.example.com/#token=abc"), .unrecognized(.approvalQR))
        XCTAssertEqual(classify("goat2://approve?next=https://hub.example.com/#token=abc"), .unrecognized(.approvalQR))
        XCTAssertEqual(classify("goat2-dev://x/--/mesh-join?a=1"), .unrecognized(.approvalQR))
        XCTAssertEqual(PairingCopy.rejectedInput(.unrecognized(.approvalQR)), "This approval QR code is invalid or was rejected for security reasons. Show a fresh QR code and scan again.")
    }

    // WHATWG URLSearchParams reads "+" as a space; URL serialization drops default ports (pairing.ts:52-97).
    func testFormDecodingAndDefaultPorts() {
        XCTAssertEqual(PairingAddress.parse("https://hub.example.com/#token=a+b").code, "a b")
        XCTAssertEqual(PairingAddress.parse("https://hub.example.com:443/#token=x").host, "https://hub.example.com")
        XCTAssertEqual(PairingAddress.build(host: "https://hub.example.com:443", code: "abc"), "https://hub.example.com/#token=abc")
        XCTAssertEqual(PairingAddress.build(host: "hub.example.com", code: "a b"), "https://hub.example.com/#token=a+b")
    }

    func testRejectedInputCopyIsFixedAndNeverEchoesInput() {
        let secret = "https://example.com/?secret=hunter2"
        let message = PairingCopy.rejectedInput(classify(secret))
        XCTAssertEqual(message, "This link is not a GOAT pairing link. Open Settings › Machines › Devices that can connect › Pair a device on GOAT Desktop.")
        XCTAssertFalse(message?.contains("hunter2") ?? true)
        XCTAssertEqual(PairingCopy.rejectedInput(.sasCode("123456")), "That looks like a 6-digit verification code. Scan the QR code or paste the pairing link first. The 6-digit code appears after connecting.")
        XCTAssertEqual(PairingCopy.rejectedInput(.empty), "Clipboard is empty. Copy a pairing link from GOAT Desktop first.")
        XCTAssertNil(PairingCopy.rejectedInput(.penLink(payload: "x", scheme: "goat2", channelMismatch: nil)))
    }

    // pairing.ts:46-97.
    func testAddressAndCodeHelpers() {
        XCTAssertTrue(PairingAddress.looksLikeGoat2Pairing(host: "192.168.1.4:47021", code: "x"))
        XCTAssertTrue(PairingAddress.looksLikeGoat2Pairing(host: "hub", code: "123 456"))
        XCTAssertFalse(PairingAddress.looksLikeGoat2Pairing(host: "192.168.1.4:3773", code: "abcd"))
        XCTAssertEqual(PairingAddress.build(host: "192.168.1.4:3773", code: "abc"), "http://192.168.1.4:3773/#token=abc")
        XCTAssertEqual(PairingAddress.build(host: "hub.example.com?x=1", code: "abc"), "https://hub.example.com/#token=abc")
        XCTAssertEqual(PairingAddress.parse("https://hub.example.com/path?token=q#token=h").code, "h")
    }

    // pairingErrorCopy.ts:57-165.
    func testPenErrorAndNotPairedCopy() {
        XCTAssertEqual(PairingCopy.penError(.busy), "Another pairing attempt is already in progress. Try again in a moment.")
        XCTAssertEqual(PairingCopy.penError(.decode(.expired)), "This pairing code expired. Show a new QR code on GOAT Desktop and try again.")
        XCTAssertEqual(PairingCopy.penError(.relayListMissing), "This build is missing its Pen relay list. Reinstall or update GOAT Mobile.")
        let lan = PairingCopy.notPaired(reason: "Can't reach this machine. Check the phone is on the same network as the machine, or turn on Tailscale on both and pair again.", isOffline: false)
        XCTAssertTrue(lan.showLocalNetworkSettings)
        XCTAssertTrue(lan.message.contains("Local Network access is enabled for GOAT in iOS Settings"))
        XCTAssertEqual(PairingCopy.notPaired(reason: "anything", isOffline: true).message, "This phone is offline. Connect to Wi-Fi or cellular, then try again.")
        XCTAssertEqual(PairingCopy.refusal("declined"), "Pairing was declined on the machine.")
        XCTAssertEqual(PairingCopy.formatCode("482913"), "482 913")
    }

    // pairingDiagnostics.ts:71-90 and pairingDiagnosticsCopy.ts.
    func testDiagnosisStepsTailnetOfflineAndLocalNetwork() {
        let tailnet = PairingDiagnosis.diagnose(host: "https://studio.tail1234.ts.net:3773", error: .environmentOffline(environmentID: "x"), isOffline: false)
        XCTAssertEqual(tailnet.failedStep, .network)
        XCTAssertTrue(tailnet.tailnet)
        XCTAssertTrue(tailnet.copy(errorMessage: "e").hasPrefix("Can't reach the hub over Tailscale."))
        XCTAssertTrue(PairingDiagnosis.diagnose(host: "100.101.1.2:3773", error: .rpcFailure(message: "x"), isOffline: false).tailnet)

        let offline = PairingDiagnosis.diagnose(host: "192.168.1.4", error: .rpcFailure(message: "x"), isOffline: true)
        XCTAssertEqual(offline.failedStep, .network)
        XCTAssertEqual(offline.copy(errorMessage: "e"), "This phone is offline. Connect to Wi\u{2011}Fi or cellular, then try again.")

        let lan = PairingDiagnosis.diagnose(host: "192.168.1.4:3773", error: .environmentOffline(environmentID: "x"), isOffline: false)
        XCTAssertTrue(lan.suggestsLocalNetworkSettings)
        XCTAssertEqual(lan.steps.map(\.state), [.failed, .unchecked, .unchecked])

        let token = PairingDiagnosis.diagnose(host: "192.168.1.4", error: .authExpired(environmentID: "x"), isOffline: false)
        XCTAssertEqual(token.steps.map(\.state), [.passed, .passed, .failed])
        XCTAssertEqual(PairingDiagnosis.diagnose(host: "h", error: .invalidPairingInput(reason: "r"), isOffline: false).copy(errorMessage: "raw"), "raw")
    }
}
