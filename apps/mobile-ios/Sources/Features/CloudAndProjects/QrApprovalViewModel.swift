import Foundation
import Observation

@Observable
@MainActor
public final class QrApprovalViewModel {
    public let request: QrApprovalRequest
    public let client: any QrApprovalClient
    public let authorizer: any BiometricApprovalAuthorizer
    public let now: @Sendable () -> Int64

    public private(set) var hosts: [QrApprovalHostOption]
    public var selectedHostID: String?
    public private(set) var phase: QrApprovalPhase = .loading
    public private(set) var details: QrApprovalDetails?
    public private(set) var errorMessage: String?
    public private(set) var needsKeyBinding = false
    public private(set) var bindPendingOnDesktop = false
    public private(set) var isBindingKey = false
    public private(set) var didDecline = false
    public private(set) var verifyCode = ""

    private var generation: UInt64 = 0
    // RN: apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:458-476,712-727.
    private var bindingGeneration: UInt64 = 0

    public init(
        request: QrApprovalRequest,
        hosts: [QrApprovalHostOption],
        client: any QrApprovalClient,
        authorizer: any BiometricApprovalAuthorizer,
        now: @escaping @Sendable () -> Int64
    ) {
        self.request = request
        self.hosts = hosts
        self.client = client
        self.authorizer = authorizer
        self.now = now
        self.selectedHostID = defaultQrApprovalHostID(hosts, approverNodeID: request.approverNodeID)
    }

    public var expiresAtMs: Int64 { details?.expiresAtMs ?? request.payloadExpiresAtMs }

    public var remainingSeconds: Int {
        qrApprovalRemainingSeconds(expiresAtMs: expiresAtMs, nowMs: now())
    }

    public var canApprove: Bool {
        guard phase == .ready, remainingSeconds > 0, selectedHostID != nil else { return false }
        switch request.kind {
        case .meshJoin:
            guard case .meshJoin = details else { return false }
            return normalizeQrMeshVerifyCode(verifyCode) != nil
        case .tempWeb:
            guard case .tempWeb = details else { return false }
            return asciiDigits(verifyCode).count == 2
        }
    }

    public var displayedVerifyCode: String {
        switch request.kind {
        case .meshJoin:
            guard verifyCode.count > 3 else { return verifyCode }
            let split = verifyCode.index(verifyCode.startIndex, offsetBy: 3)
            return "\(verifyCode[..<split]) \(verifyCode[split...])"
        case .tempWeb:
            return verifyCode
        }
    }

    public var isDeclineEnabled: Bool { phase != .submitting }

    public func setVerifyCode(_ raw: String) {
        let digits = asciiDigits(raw)
        switch request.kind {
        case .meshJoin:
            verifyCode = String(digits.prefix(6))
        case .tempWeb:
            verifyCode = String(digits.prefix(2))
        }
    }

    public func selectHost(_ id: String) {
        guard hosts.contains(where: { $0.id == id }) else { return }
        selectedHostID = id
    }

    public func load() async {
        generation &+= 1
        let token = generation
        phase = .loading
        errorMessage = nil
        if request.kind == .meshJoin && hosts.isEmpty {
            errorMessage = QrApprovalCopy.pairPhoneFirst
            phase = .ready
            return
        }
        do {
            let inspected = try await client.inspect(request, hostID: request.kind == .tempWeb ? selectedHostID : selectedHostID)
            guard token == generation else { return }
            details = inspected
            phase = .ready
        } catch {
            guard token == generation else { return }
            errorMessage = qrApprovalErrorMessage(error)
            phase = .ready
        }
    }

    public func approve() async {
        if phase == .loading || phase == .submitting { return }
        if case .approved = phase { return }
        if remainingSeconds == 0 { return }
        guard let hostID = selectedHostID else {
            errorMessage = QrApprovalCopy.connectComputerFirst
            return
        }
        let verify: String
        let reason: String
        switch request.kind {
        case .meshJoin:
            guard case .meshJoin = details else {
                errorMessage = QrApprovalCopy.meshDetailsMissing
                return
            }
            guard let code = normalizeQrMeshVerifyCode(verifyCode) else {
                errorMessage = QrApprovalCopy.meshCodeInvalid
                return
            }
            verify = code
            reason = QrApprovalCopy.meshBiometricReason
        case .tempWeb:
            guard case .tempWeb = details else {
                errorMessage = QrApprovalCopy.webDetailsMissing
                return
            }
            let digits = asciiDigits(verifyCode)
            guard digits.count == 2 else {
                errorMessage = QrApprovalCopy.webCodeInvalid
                return
            }
            verify = digits
            reason = QrApprovalCopy.webBiometricReason
        }
        phase = .submitting
        errorMessage = nil
        generation &+= 1
        let token = generation
        let outcome = await authorizer.authorizeApproval(reason: reason)
        guard token == generation else { return }
        if let message = qrBiometricFailureMessage(outcome) {
            errorMessage = message
            phase = .ready
            return
        }
        do {
            try await client.approve(request, hostID: hostID, verifyCode: verify)
            guard token == generation else { return }
            phase = .approved(request.kind)
        } catch {
            guard token == generation else { return }
            if let server = error as? QrApprovalServerError, server.code == "approval_sign_key_required" {
                needsKeyBinding = true
            }
            errorMessage = qrApprovalErrorMessage(error)
            phase = .ready
        }
    }

    public func requestKeyBinding() async {
        guard let hostID = selectedHostID, !isBindingKey else { return }
        isBindingKey = true
        errorMessage = nil
        bindingGeneration &+= 1
        let token = bindingGeneration
        let outcome = await authorizer.authorizeApproval(reason: QrApprovalCopy.bindBiometricReason)
        guard token == bindingGeneration else {
            isBindingKey = false
            return
        }
        if let message = qrBiometricFailureMessage(outcome) {
            errorMessage = message
            isBindingKey = false
            return
        }
        var pairingGen = 0
        var retried = false
        while true {
            do {
                let result = try await client.requestKeyBinding(hostID: hostID, pairingGen: pairingGen)
                guard token == bindingGeneration else { break }
                switch result {
                case .alreadyBoundSameKey:
                    needsKeyBinding = false
                    bindPendingOnDesktop = false
                case .pendingOwnerConfirmation:
                    bindPendingOnDesktop = true
                }
                break
            } catch {
                guard token == bindingGeneration else { break }
                if !retried,
                   let server = error as? QrApprovalServerError,
                   server.code == "pairing_gen_mismatch",
                   let next = server.pairingGen {
                    pairingGen = next
                    retried = true
                    continue
                }
                errorMessage = qrApprovalErrorMessage(error)
                break
            }
        }
        isBindingKey = false
    }

    public func decline() {
        guard phase != .submitting else { return }
        didDecline = true
    }
}
