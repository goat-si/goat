import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// RN: packages/shared/src/qrApproval.ts:4-20
public enum QrApprovalScanCopy {
    public static let scheme = "goat2-approve:"
    public static let tempWebSessionScope = "temporary_web_session"
    public static let allowedOrigins = ["https://app.trygoat.ai", "https://nightly.app.trygoat.ai"]
}

public struct QrTempWebOriginOptions: Sendable, Equatable {
    public var allowLoopbackForTests: Bool
    public init(allowLoopbackForTests: Bool = false) { self.allowLoopbackForTests = allowLoopbackForTests }
}

public enum TempWebOriginValidation: Sendable, Equatable {
    case allowed(String)
    case rejected(String)
    public var ok: Bool { if case .allowed = self { return true }; return false }
}

// RN: packages/shared/src/qrApproval.ts:100-116 mesh fields c, p, m, a, r, e.
public struct QrMeshJoinQrPayload: Sendable, Equatable, Codable {
    public var joinChallenge: String
    public var newDevicePubKeyHash: String
    public var targetMeshId: String
    public var approverNodeId: String
    public var requestId: String
    public var expSec: Int64
    public var raw: String
}

// RN: packages/shared/src/qrApproval.ts:133-148 web fields s, n, p, o, e.
public struct QrTempWebQrPayload: Sendable, Equatable, Codable {
    public var qrSessionId: String
    public var nonce: String
    public var webPubKeyHash: String
    public var origin: String
    public var expSec: Int64
    public var raw: String
}

public enum QrApprovalParsedPayload: Sendable, Equatable, Codable {
    case meshJoin(QrMeshJoinQrPayload)
    case tempWeb(QrTempWebQrPayload)
}

// RN: packages/shared/src/qrApproval.ts:139-148. null is notApprovalQR.
public enum QrApprovalScanResult: Sendable, Equatable {
    case approval(QrApprovalRequest)
    case expired(target: QrApprovalKind, expSec: Int64, reason: String)
    case invalid(String)
    case notApprovalQR
}

/// Whether a link from outside the app asks for an approval. The rule is `links/approval_qr.rs`.
public func isBlockedExternalApprovalDeepLink(_ raw: String) -> Bool { isBlockedApprovalDeepLink(raw: raw) }

public func validateTempWebOrigin(
    _ origin: String,
    options: QrTempWebOriginOptions = QrTempWebOriginOptions()
) -> TempWebOriginValidation {
    approvalTempWebOriginRefusal(origin: origin, allowLoopback: options.allowLoopbackForTests).map { .rejected($0) } ?? .allowed(origin)
}

public func isAllowedTempWebOrigin(
    _ origin: String,
    options: QrTempWebOriginOptions = QrTempWebOriginOptions()
) -> Bool {
    validateTempWebOrigin(origin, options: options).ok
}

public func classifyQrApprovalScan(_ raw: String, nowMs: Int64) -> QrApprovalScanResult {
    // The core drops U+FEFF around a code, as JavaScript does. This app never did, and a pairing link may follow one.
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).unicodeScalars
    if trimmed.first == "\u{FEFF}" { return .notApprovalQR }
    let refusal = trimmed.last == "\u{FEFF}" ? "QR URI must not contain whitespace or control characters"
        : nowMs < 0 ? "nowMs must be a non-negative finite number" : nil
    if let refusal { return isBlockedExternalApprovalDeepLink(raw) ? .invalid(refusal) : .notApprovalQR }
    switch classifyApprovalQrPayload(raw: raw, nowMs: UInt64(clamping: nowMs)) {
    case .meshJoin(let code):
        return .approval(meshRequest(QrMeshJoinQrPayload(
            joinChallenge: code.joinChallenge, newDevicePubKeyHash: code.newDevicePubKeyHash, targetMeshId: code.targetMeshId,
            approverNodeId: code.approverNodeId, requestId: code.requestId, expSec: Int64(clamping: code.expSec), raw: code.raw)))
    case .tempWeb(let code):
        return .approval(webRequest(QrTempWebQrPayload(
            qrSessionId: code.qrSessionId, nonce: code.nonce, webPubKeyHash: code.webPubKeyHash, origin: code.origin,
            expSec: Int64(clamping: code.expSec), raw: code.raw)))
    case .expired(let target, let expSec, let reason):
        return .expired(target: target == .meshJoin ? .meshJoin : .tempWeb, expSec: Int64(clamping: expSec), reason: reason)
    case .invalid(let reason): return .invalid(reason)
    case .notApprovalQr: return .notApprovalQR
    }
}

private func meshRequest(_ payload: QrMeshJoinQrPayload) -> QrApprovalRequest {
    QrApprovalRequest(
        kind: .meshJoin,
        challengeID: payload.requestId,
        approverNodeID: payload.approverNodeId,
        payloadExpiresAtMs: expiresMs(payload.expSec),
        parsedPayload: .meshJoin(payload)
    )
}

private func webRequest(_ payload: QrTempWebQrPayload) -> QrApprovalRequest {
    QrApprovalRequest(
        kind: .tempWeb,
        challengeID: payload.qrSessionId,
        approverNodeID: nil,
        payloadExpiresAtMs: expiresMs(payload.expSec),
        parsedPayload: .tempWeb(payload)
    )
}

private func expiresMs(_ expSec: Int64) -> Int64 {
    let product = expSec.multipliedReportingOverflow(by: 1000)
    return product.overflow ? Int64.max : product.partialValue
}
