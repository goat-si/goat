import XCTest
@testable import GoatMobileiOSCore

// Parse and classify cases from packages/shared/src/qrApproval.test.ts.
// Builder-only TTL throws and binary transcript vectors are not in this slice.
final class Wave12CQrApprovalScanTests: XCTestCase {
    private let baseNowSec: Int64 = 1_765_497_600
    private var baseNowMs: Int64 { baseNowSec * 1000 }
    private let challenge22 = "abcdefghijklmnopqrstuv"
    private let nonce22 = "0123456789abcdefghijkl"
    private let request22 = "req_0123456789abcdef01"
    private let session22 = "sess_0123456789abcdef0"
    private let pub43 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef0123456789_"

    func testBlocksApprovalDeepLinksAndAllowsPairingLinks() {
        let blocked = [
            "\(QrApprovalScanCopy.scheme)mesh/v1?c=\(challenge22)",
            "\(QrApprovalScanCopy.scheme)web/v1?s=\(session22)",
            "GOAT2-APPROVE:mesh/v1?c=abc",
            "  goat2-approve://mesh/v1  ",
            "goat2://approve",
            "goat2://approve?c=abc",
            "goat2://approve/mesh/v1?c=abc",
            "goat2-dev://approve?c=abc",
            "goat2-preview://approve/web",
            "goat2://mesh-join?c=abc",
            "goat2-dev://mesh-join/v1",
            "goat2://web-login?s=abc",
            "goat2-nightly://web-login/v1",
            "goat2:///approve",
            "goat2://expo-host/--/approve",
        ]
        for url in blocked {
            XCTAssertTrue(isBlockedExternalApprovalDeepLink(url), url)
        }
        let allowed = [
            "",
            "   ",
            "goat2://pair?pen=abc",
            "goat2-dev://pair?pairingUrl=https%3A%2F%2Fexample.com",
            "goat2://inbox",
            "goat2://threads/thr_123",
            "goat2://settings/account",
            "https://app.trygoat.ai",
        ]
        for url in allowed {
            XCTAssertFalse(isBlockedExternalApprovalDeepLink(url), url)
        }
    }

    func testParsesCanonicalMeshJoinUri() {
        let uri = meshURI(mesh: "m3shid234567abcdefghij2345", approver: "n0deid234567abcdefghij2345", exp: baseNowSec + 90)
        guard case .payload(let payload) = parseMeshJoinQrUri(uri, nowMs: baseNowMs) else {
            return XCTFail("expected mesh payload")
        }
        XCTAssertEqual(payload.joinChallenge, challenge22)
        XCTAssertEqual(payload.newDevicePubKeyHash, pub43)
        XCTAssertEqual(payload.targetMeshId, "m3shid234567abcdefghij2345")
        XCTAssertEqual(payload.approverNodeId, "n0deid234567abcdefghij2345")
        XCTAssertEqual(payload.requestId, request22)
        XCTAssertEqual(payload.expSec, baseNowSec + 90)
        XCTAssertEqual(payload.raw, uri)
    }

    func testMeshParseRejectsForbiddenSecretKeys() {
        for key in ["token", "jwt", "assertion", "secret", "psk", "roomKey", "verifyCode", "code", "numberMatch"] {
            let uri = meshURI(mesh: "mesh-1", approver: "node-a", exp: baseNowSec + 90) + "&\(key)=123456"
            guard case .invalid(let reason) = parseMeshJoinQrUri(uri, nowMs: baseNowMs) else {
                return XCTFail("expected invalid for \(key)")
            }
            XCTAssertTrue(reason.contains("Forbidden"), key)
        }
    }

    func testMeshParseRejectsBadLengthsExpiryAndOversizeTTL() {
        XCTAssertFalse(parseMeshJoinQrUri(meshURI(mesh: "mesh-1", approver: "node-a", exp: baseNowSec + 90, challenge: "tooshort"), nowMs: baseNowMs).ok)
        XCTAssertFalse(parseMeshJoinQrUri(meshURI(mesh: "mesh-1", approver: "node-a", exp: baseNowSec + 90, pub: "short"), nowMs: baseNowMs).ok)
        XCTAssertFalse(parseMeshJoinQrUri(meshURI(mesh: "mesh-1", approver: "node-a", exp: baseNowSec + 90, request: "short_11chr"), nowMs: baseNowMs).ok)
        let valid = meshURI(mesh: "mesh-1", approver: "node-a", exp: baseNowSec + 90)
        guard case .expired(_, let exp) = parseMeshJoinQrUri(valid, nowMs: (baseNowSec + 90) * 1000) else {
            return XCTFail("expected expired")
        }
        XCTAssertEqual(exp, baseNowSec + 90)
        XCTAssertFalse(parseMeshJoinQrUri(meshURI(mesh: "mesh-1", approver: "node-a", exp: baseNowSec + 126), nowMs: baseNowMs).ok)
        XCTAssertTrue(parseMeshJoinQrUri(meshURI(mesh: "mesh-1", approver: "node-a", exp: baseNowSec + 125), nowMs: baseNowMs).ok)
    }

    func testMeshParseRejectsSchemeAuthorityFragmentAndDuplicate() {
        let query = "c=\(challenge22)&p=\(pub43)&m=mesh-1&a=node-a&r=\(request22)&e=\(baseNowSec + 90)"
        XCTAssertFalse(parseMeshJoinQrUri("goat2://mesh/v1?\(query)", nowMs: baseNowMs).ok)
        XCTAssertFalse(parseMeshJoinQrUri("goat2-approve://mesh/v1?\(query)", nowMs: baseNowMs).ok)
        XCTAssertFalse(parseMeshJoinQrUri("goat2-approve:mesh/v1?\(query)#frag", nowMs: baseNowMs).ok)
        XCTAssertFalse(parseMeshJoinQrUri("goat2-approve:mesh/v1?\(query)&m=mesh-2", nowMs: baseNowMs).ok)
    }

    func testMeshParseRejectsMalformedQueryEdges() {
        let valid = meshURI(mesh: "mesh-1", approver: "node-a", exp: baseNowSec + 90)
        XCTAssertFalse(parseMeshJoinQrUri(valid + "&extra=1", nowMs: baseNowMs).ok)
        XCTAssertFalse(parseMeshJoinQrUri(valid.replacing("&r=\(request22)", with: ""), nowMs: baseNowMs).ok)
        XCTAssertFalse(parseMeshJoinQrUri(valid.replacing("mesh-1", with: "mesh+1"), nowMs: baseNowMs).ok)
        XCTAssertFalse(parseMeshJoinQrUri(valid.replacing("mesh-1", with: "mesh%ZZ1"), nowMs: baseNowMs).ok)
        XCTAssertFalse(parseMeshJoinQrUri(valid.replacing("mesh-1", with: "mesh 1"), nowMs: baseNowMs).ok)
    }

    func testTempWebOriginAllowlist() {
        for origin in QrApprovalScanCopy.allowedOrigins {
            XCTAssertEqual(validateTempWebOrigin(origin), .allowed(origin))
            XCTAssertTrue(isAllowedTempWebOrigin(origin))
        }
        let rejected = [
            "http://app.trygoat.ai",
            "http://nightly.app.trygoat.ai",
            "javascript:alert(1)",
            "data:text/html,hi",
            "https://app.trygoat.ai.evil.com",
            "https://evil-app.trygoat.ai",
            "https://app.trygoat.ai/",
            "https://app.trygoat.ai:443",
            "https://app.trygoat.ai/login",
            "https://app.trygoat.ai?next=/",
            "https://app.trygoat.ai#hash",
            "https://user@app.trygoat.ai",
            "https://user:pass@app.trygoat.ai",
            "http://localhost:5173",
            "http://127.0.0.1:4173",
        ]
        for origin in rejected {
            XCTAssertFalse(validateTempWebOrigin(origin).ok, origin)
            XCTAssertFalse(isAllowedTempWebOrigin(origin), origin)
        }
    }

    func testTempWebLoopbackOnlyWhenOptedIn() {
        let options = QrTempWebOriginOptions(allowLoopbackForTests: true)
        XCTAssertEqual(validateTempWebOrigin("http://127.0.0.1:4173", options: options), .allowed("http://127.0.0.1:4173"))
        XCTAssertEqual(validateTempWebOrigin("http://localhost:5173", options: options), .allowed("http://localhost:5173"))
        XCTAssertEqual(validateTempWebOrigin("http://[::1]:5173", options: options), .allowed("http://[::1]:5173"))
        XCTAssertFalse(validateTempWebOrigin("http://127.0.0.1:5173/path", options: options).ok)
        XCTAssertFalse(validateTempWebOrigin("http://127.0.0.1:99999", options: options).ok)
        XCTAssertFalse(validateTempWebOrigin("https://app.trygoat.ai.evil.com", options: options).ok)
    }

    func testParsesCanonicalTempWebUri() {
        let uri = webURI(origin: "https%3A%2F%2Fapp.trygoat.ai", exp: baseNowSec + 60)
        guard case .payload(let payload) = parseTempWebQrUri(uri, nowMs: baseNowMs) else {
            return XCTFail("expected web payload")
        }
        XCTAssertEqual(payload.qrSessionId, session22)
        XCTAssertEqual(payload.nonce, nonce22)
        XCTAssertEqual(payload.webPubKeyHash, pub43)
        XCTAssertEqual(payload.origin, "https://app.trygoat.ai")
        XCTAssertEqual(payload.expSec, baseNowSec + 60)
        XCTAssertEqual(payload.raw, uri)
    }

    func testTempWebParseRejectsSpoofedOriginsForbiddenKeysAndTTL() {
        for origin in ["http%3A%2F%2Fapp.trygoat.ai", "javascript%3Aalert(1)", "https%3A%2F%2Fapp.trygoat.ai.evil.com", "https%3A%2F%2Fapp.trygoat.ai%2Fcallback"] {
            XCTAssertFalse(parseTempWebQrUri(webURI(origin: origin, exp: baseNowSec + 60), nowMs: baseNowMs).ok)
        }
        for key in ["token", "jwt", "assertion", "secret", "numberMatch", "code"] {
            let uri = webURI(origin: "https%3A%2F%2Fapp.trygoat.ai", exp: baseNowSec + 60) + "&\(key)=42"
            XCTAssertFalse(parseTempWebQrUri(uri, nowMs: baseNowMs).ok, key)
        }
        XCTAssertFalse(parseTempWebQrUri(webURI(origin: "https%3A%2F%2Fapp.trygoat.ai", exp: baseNowSec + 66), nowMs: baseNowMs).ok)
        let valid = webURI(origin: "https%3A%2F%2Fnightly.app.trygoat.ai", exp: baseNowSec + 60)
        guard case .expired(_, let exp) = parseTempWebQrUri(valid, nowMs: (baseNowSec + 60) * 1000) else {
            return XCTFail("expected expired")
        }
        XCTAssertEqual(exp, baseNowSec + 60)
    }

    func testClassifyQrApprovalScanCoversMeshWebExpiredInvalidAndOther() {
        let mesh = meshURI(mesh: "mesh-1", approver: "node-a", exp: baseNowSec + 90)
        let web = webURI(origin: "https%3A%2F%2Fapp.trygoat.ai", exp: baseNowSec + 60)
        guard case .approval(let meshRequest) = classifyQrApprovalScan(mesh, nowMs: baseNowMs) else {
            return XCTFail("expected mesh approval")
        }
        XCTAssertEqual(meshRequest.kind, .meshJoin)
        XCTAssertEqual(meshRequest.challengeID, request22)
        XCTAssertEqual(meshRequest.approverNodeID, "node-a")
        if case .meshJoin(let payload)? = meshRequest.parsedPayload {
            XCTAssertEqual(payload.targetMeshId, "mesh-1")
        } else {
            XCTFail("missing mesh payload")
        }
        guard case .approval(let webRequest) = classifyQrApprovalScan(web, nowMs: baseNowMs) else {
            return XCTFail("expected web approval")
        }
        XCTAssertEqual(webRequest.kind, .tempWeb)
        XCTAssertEqual(webRequest.challengeID, session22)
        XCTAssertNil(webRequest.approverNodeID)
        if case .tempWeb(let payload)? = webRequest.parsedPayload {
            XCTAssertEqual(payload.origin, "https://app.trygoat.ai")
        } else {
            XCTFail("missing web payload")
        }
        guard case .expired(let meshTarget, _, _) = classifyQrApprovalScan(mesh, nowMs: (baseNowSec + 90) * 1000) else {
            return XCTFail("expected mesh expired")
        }
        XCTAssertEqual(meshTarget, .meshJoin)
        guard case .expired(let webTarget, _, _) = classifyQrApprovalScan(web, nowMs: (baseNowSec + 60) * 1000) else {
            return XCTFail("expected web expired")
        }
        XCTAssertEqual(webTarget, .tempWeb)
        guard case .invalid = classifyQrApprovalScan("goat2-approve:unknown/v1?x=1", nowMs: baseNowMs) else {
            return XCTFail("expected invalid target")
        }
        guard case .invalid = classifyQrApprovalScan("goat2://approve?c=abc", nowMs: baseNowMs) else {
            return XCTFail("expected blocked deep link")
        }
        XCTAssertEqual(classifyQrApprovalScan("goat2://pair?pen=abc", nowMs: baseNowMs), .notApprovalQR)
        XCTAssertEqual(classifyQrApprovalScan("https://app.trygoat.ai", nowMs: baseNowMs), .notApprovalQR)
        XCTAssertEqual(classifyQrApprovalScan("", nowMs: baseNowMs), .notApprovalQR)
    }

    private func meshURI(mesh: String, approver: String, exp: Int64, challenge: String? = nil, pub: String? = nil, request: String? = nil) -> String {
        "goat2-approve:mesh/v1?c=\(challenge ?? challenge22)&p=\(pub ?? pub43)&m=\(mesh)&a=\(approver)&r=\(request ?? request22)&e=\(exp)"
    }

    private func webURI(origin: String, exp: Int64) -> String {
        "goat2-approve:web/v1?s=\(session22)&n=\(nonce22)&p=\(pub43)&o=\(origin)&e=\(exp)"
    }
}

// One path of the classifier at a time, which the app itself never asks for.
private enum ParsedCode<Payload> {
    case payload(Payload), expired(reason: String, expSec: Int64), invalid(String)
    var ok: Bool { if case .payload = self { return true }; return false }
}

private func parse<Payload>(_ raw: String, _ nowMs: Int64, _ read: (QrApprovalParsedPayload) -> Payload?) -> ParsedCode<Payload> {
    switch classifyQrApprovalScan(raw, nowMs: nowMs) {
    case .approval(let request): request.parsedPayload.flatMap(read).map { .payload($0) } ?? .invalid("another kind of code")
    case .expired(_, let expSec, let reason): .expired(reason: reason, expSec: expSec)
    case .invalid(let reason): .invalid(reason)
    case .notApprovalQR: .invalid("no approval code")
    }
}

private func parseMeshJoinQrUri(_ raw: String, nowMs: Int64) -> ParsedCode<QrMeshJoinQrPayload> {
    parse(raw, nowMs) { if case .meshJoin(let payload) = $0 { payload } else { nil } }
}

private func parseTempWebQrUri(_ raw: String, nowMs: Int64) -> ParsedCode<QrTempWebQrPayload> {
    parse(raw, nowMs) { if case .tempWeb(let payload) = $0 { payload } else { nil } }
}
