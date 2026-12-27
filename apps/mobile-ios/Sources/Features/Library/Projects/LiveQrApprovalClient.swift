import Foundation

/// Provides a live host-backed `QrApprovalClient` when attached to a real `GoatCoreClientProtocol`.
public protocol GoatQrApprovalProviding: Sendable {
    func makeQrApprovalClient() -> any QrApprovalClient
}

/// Live host-backed `QrApprovalClient` wired over Pen HTTP (`/api/account/qr/mesh-join/{inspect,approve}`,
/// `/api/account/phone/bind-sign-key`) and HTTPS rendezvous (`/v1/web/qr/{inspect,approve}`).
public final class LiveQrApprovalClient: QrApprovalClient, @unchecked Sendable {
    public typealias PenHttpTransport = @Sendable (_ hostID: String, _ method: String, _ path: String, _ body: [String: Any]) async throws -> (status: Int, body: String)
    public typealias ExternalHttpTransport = @Sendable (_ url: URL, _ body: [String: Any]) async throws -> (status: Int, body: String)
    public typealias PhoneContextProvider = @Sendable (_ hostID: String) async throws -> (phoneID: String, targetNodeID: String, noisePubRaw32: Data, accountID: String, meshID: String)

    private struct InspectedMeshState {
        let requestID: String
        let challenge: String
        let meshID: String
        let accountID: String
        let approverNodeID: String
        let hostFingerprint: String
        let devicePubKeyHash: String
        let newDeviceSignPub: Data
        let newDeviceNoisePub: Data
        let qrExpiresAtMs: UInt64
    }

    private struct InspectedWebState {
        let qrSessionID: String
        let nonce: String
        let origin: String
        let webSignPub: Data
        let webNoisePub: Data
        let webPubKeyHash: String
    }

    public static let defaultLoginBaseURL = "https://auth.trygoat.ai"
    private static let tempWebDefaultTTLMs: UInt64 = 2 * 60 * 60 * 1000
    private static let tempWebDefaultIdleMs: UInt64 = 15 * 60 * 1000

    private let penTransport: PenHttpTransport
    private let externalTransport: ExternalHttpTransport
    private let phoneContext: PhoneContextProvider
    private let signer: any QrApprovalSigningKeyProvider
    private let loginBaseURL: String
    private let allowLoopbackOriginForTests: Bool
    private let nowMs: @Sendable () -> Int64
    private let lock = NSLock()
    private var inspectedMeshByID: [String: InspectedMeshState] = [:]
    private var inspectedWebByID: [String: InspectedWebState] = [:]

    public init(
        penTransport: @escaping PenHttpTransport,
        phoneContext: @escaping PhoneContextProvider,
        signer: any QrApprovalSigningKeyProvider = KeychainQrApprovalSigningKeyProvider(),
        externalTransport: ExternalHttpTransport? = nil,
        loginBaseURL: String = LiveQrApprovalClient.defaultLoginBaseURL,
        allowLoopbackOriginForTests: Bool = false,
        nowMs: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }
    ) {
        self.penTransport = penTransport
        self.phoneContext = phoneContext
        self.signer = signer
        self.externalTransport = externalTransport ?? { url, body in
            try await Self.defaultExternalTransport(url, body, allowLoopback: allowLoopbackOriginForTests)
        }
        self.loginBaseURL = loginBaseURL.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        self.allowLoopbackOriginForTests = allowLoopbackOriginForTests
        self.nowMs = nowMs
    }

    public func inspect(_ request: QrApprovalRequest, hostID: String?) async throws -> QrApprovalDetails {
        switch request.kind {
        case .meshJoin:
            return try await inspectMeshJoin(request, hostID: hostID)
        case .tempWeb:
            return try await inspectTempWeb(request)
        }
    }

    public func approve(_ request: QrApprovalRequest, hostID: String, verifyCode: String) async throws {
        switch request.kind {
        case .meshJoin:
            try await approveMeshJoin(request, hostID: hostID, verifyCode: verifyCode)
        case .tempWeb:
            try await approveTempWeb(request, hostID: hostID, verifyCode: verifyCode)
        }
    }

    public func requestKeyBinding(hostID: String, pairingGen: Int) async throws -> QrApprovalKeyBindingResult {
        let ctx = try await phoneContext(hostID)
        guard !ctx.phoneID.isEmpty, !ctx.meshID.isEmpty, ctx.noisePubRaw32.count == 32 else {
            throw QrApprovalServerError(status: 400, code: "missing_phone_context", message: QrApprovalCopy.connectComputerFirst)
        }
        let signPub = try signer.publicKeyRaw32()
        let genU64 = UInt64(max(0, pairingGen))
        let transcript = QrApprovalCrypto.phoneBindSessionV1Transcript(
            meshID: ctx.meshID,
            phoneID: ctx.phoneID,
            pairingGen: genU64,
            noisePub: ctx.noisePubRaw32,
            signPub: signPub
        )
        let sig = try signer.signTranscript(transcript)
        let body: [String: Any] = [
            "meshId": ctx.meshID,
            "pairingGen": pairingGen,
            "signPub": QrApprovalCrypto.encodeBase64URL(signPub),
            "proof": QrApprovalCrypto.encodeBase64URL(sig),
        ]
        let (status, raw) = try await penTransport(hostID, "POST", "/api/account/phone/bind-sign-key", body)
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(raw)
        guard (200..<300).contains(status) else {
            throw Self.parseServerError(status: status, parsed: parsed, fallback: GoatL10n.sourceText("Approval key binding failed (\(status))."))
        }
        let state = (parsed?["state"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return state == "already_bound_same_key" ? .alreadyBoundSameKey : .pendingOwnerConfirmation
    }

    // MARK: - Mesh Join

    private func inspectMeshJoin(_ request: QrApprovalRequest, hostID: String?) async throws -> QrApprovalDetails {
        guard let targetHostID = hostID ?? request.approverNodeID, !targetHostID.isEmpty else {
            throw QrApprovalServerError(status: 400, code: "no_host", message: QrApprovalCopy.pairPhoneFirst)
        }
        guard case .meshJoin(let payload) = request.parsedPayload else {
            throw QrApprovalServerError(status: 400, code: "invalid_payload", message: QrApprovalCopy.meshDetailsMissing)
        }
        let ctx = try await phoneContext(targetHostID)
        guard !ctx.accountID.isEmpty else {
            throw QrApprovalServerError(status: 400, code: "missing_account_id", message: GoatL10n.sourceText("Sign in to your GOAT account on this computer first."))
        }
        let body: [String: Any] = [
            "requestId": payload.requestId,
            "challenge": payload.joinChallenge,
            "devicePubKeyHash": payload.newDevicePubKeyHash,
            "targetMeshId": payload.targetMeshId,
            "accountId": ctx.accountID,
        ]
        let (status, raw) = try await penTransport(targetHostID, "POST", "/api/account/qr/mesh-join/inspect", body)
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(raw)
        guard (200..<300).contains(status) else {
            throw Self.parseServerError(status: status, parsed: parsed, fallback: GoatL10n.sourceText("Mesh join inspect failed (\(status))."))
        }
        guard let rec = parsed,
              let signPubStr = Self.nonEmpty(rec["newDeviceSignPub"]),
              let noisePubStr = Self.nonEmpty(rec["newDeviceNoisePub"]),
              let fingerprint = Self.nonEmpty(rec["hostFingerprint"]),
              let signPub = QrApprovalCrypto.decodeBase64URL(signPubStr),
              let noisePub = QrApprovalCrypto.decodeBase64URL(noisePubStr),
              signPub.count == 32,
              noisePub.count == 32 else {
            throw QrApprovalServerError(status: status, code: "incomplete_inspect_metadata", message: GoatL10n.sourceText("Host returned incomplete device keys or fingerprint."))
        }
        guard QrApprovalCrypto.verifyPubKeyHash(
            signPubBase64URL: signPubStr,
            noisePubBase64URL: noisePubStr,
            expectedHashBase64URL: payload.newDevicePubKeyHash
        ) else {
            throw QrApprovalServerError(status: 403, code: "pubkey_hash_mismatch", message: QrApprovalCopy.pubkeyMismatch)
        }
        let expiresAtMs = Self.positiveInt64(rec["qrExpiresAtMs"])
            ?? Self.positiveInt64(rec["qrExpiresAt"])
            ?? Self.positiveInt64(rec["expiresAtMs"])
            ?? (payload.expSec * 1000)
        let state = InspectedMeshState(
            requestID: Self.nonEmpty(rec["requestId"]) ?? payload.requestId,
            challenge: payload.joinChallenge,
            meshID: Self.nonEmpty(rec["meshId"]) ?? payload.targetMeshId,
            accountID: Self.nonEmpty(rec["accountId"]) ?? ctx.accountID,
            approverNodeID: Self.nonEmpty(rec["approverNodeId"]) ?? payload.approverNodeId,
            hostFingerprint: fingerprint,
            devicePubKeyHash: Self.nonEmpty(rec["devicePubKeyHash"]) ?? payload.newDevicePubKeyHash,
            newDeviceSignPub: signPub,
            newDeviceNoisePub: noisePub,
            qrExpiresAtMs: UInt64(max(0, expiresAtMs))
        )
        lock.withLock { inspectedMeshByID[request.challengeID] = state }
        return .meshJoin(QrMeshJoinDetails(
            deviceName: Self.nonEmpty(rec["deviceName"]) ?? QrApprovalCopy.newDevice,
            os: Self.nonEmpty(rec["os"]) ?? "",
            observedIp: Self.nonEmpty(rec["observedIp"]) ?? "",
            region: Self.nonEmpty(rec["region"]) ?? "",
            email: Self.nonEmpty(rec["email"]),
            hostFingerprint: fingerprint,
            expiresAtMs: expiresAtMs
        ))
    }

    private func approveMeshJoin(_ request: QrApprovalRequest, hostID: String, verifyCode: String) async throws {
        guard let state = lock.withLock({ inspectedMeshByID[request.challengeID] }) else {
            throw QrApprovalServerError(status: 400, code: "not_inspected", message: QrApprovalCopy.meshDetailsMissing)
        }
        let ctx = try await phoneContext(hostID)
        guard !ctx.phoneID.isEmpty else {
            throw QrApprovalServerError(status: 400, code: "missing_phone_id", message: QrApprovalCopy.connectComputerFirst)
        }
        let signPub = try signer.publicKeyRaw32()
        let approvedAt = UInt64(max(0, nowMs()))
        let transcript = QrApprovalCrypto.meshJoinApproveV1Transcript(
            meshID: state.meshID,
            accountID: state.accountID,
            approverNodeID: state.approverNodeID,
            requestID: state.requestID,
            joinChallenge: state.challenge,
            qrExpiresAtMs: state.qrExpiresAtMs,
            newDeviceSignPub: state.newDeviceSignPub,
            newDeviceNoisePub: state.newDeviceNoisePub,
            hostFingerprint: state.hostFingerprint,
            verifyCode: verifyCode,
            approverPhoneID: ctx.phoneID,
            approverSignPub: signPub,
            approvedAtMs: approvedAt
        )
        let sig = try signer.signTranscript(transcript)
        let body: [String: Any] = [
            "requestId": state.requestID,
            "challenge": state.challenge,
            "verifyCode": verifyCode,
            "devicePubKeyHash": state.devicePubKeyHash,
            "signature": QrApprovalCrypto.encodeBase64URL(sig),
            "approvedAtMs": approvedAt,
        ]
        let (status, raw) = try await penTransport(hostID, "POST", "/api/account/qr/mesh-join/approve", body)
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(raw)
        guard (200..<300).contains(status) else {
            throw Self.parseServerError(status: status, parsed: parsed, fallback: GoatL10n.sourceText("Mesh join approval failed (\(status))."))
        }
    }

    // MARK: - Temp Web

    private func inspectTempWeb(_ request: QrApprovalRequest) async throws -> QrApprovalDetails {
        guard case .tempWeb(let payload) = request.parsedPayload else {
            throw QrApprovalServerError(status: 400, code: "invalid_payload", message: QrApprovalCopy.webDetailsMissing)
        }
        guard let url = URL(string: "\(loginBaseURL)/v1/web/qr/inspect") else {
            throw QrApprovalServerError(status: 400, code: "invalid_url", message: QrApprovalCopy.couldNotComplete)
        }
        let body: [String: Any] = [
            "qrSessionId": payload.qrSessionId,
            "nonce": payload.nonce,
            "webPubKeyHash": payload.webPubKeyHash,
        ]
        let (status, raw) = try await externalTransport(url, body)
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(raw)
        guard (200..<300).contains(status) else {
            throw Self.parseServerError(status: status, parsed: parsed, fallback: GoatL10n.sourceText("Temporary web QR inspect failed (\(status))."))
        }
        guard let rec = parsed else {
            throw QrApprovalServerError(status: status, code: "malformed_response", message: GoatL10n.sourceText("Malformed inspect response."))
        }
        let origin = Self.nonEmpty(rec["origin"]) ?? payload.origin
        let originCheck = validateTempWebOrigin(origin, options: QrTempWebOriginOptions(allowLoopbackForTests: allowLoopbackOriginForTests))
        guard case .allowed(let verifiedOrigin) = originCheck, verifiedOrigin == payload.origin else {
            throw QrApprovalServerError(status: 403, code: "origin_not_allowed", message: QrApprovalCopy.originNotAllowed)
        }
        guard let signPubStr = Self.nonEmpty(rec["webSignPub"]),
              let noisePubStr = Self.nonEmpty(rec["webNoisePub"]),
              (Self.nonEmpty(rec["webPubKeyHash"]) ?? payload.webPubKeyHash) == payload.webPubKeyHash,
              QrApprovalCrypto.verifyPubKeyHash(
                signPubBase64URL: signPubStr,
                noisePubBase64URL: noisePubStr,
                expectedHashBase64URL: payload.webPubKeyHash
              ),
              let signPub = QrApprovalCrypto.decodeBase64URL(signPubStr),
              let noisePub = QrApprovalCrypto.decodeBase64URL(noisePubStr) else {
            throw QrApprovalServerError(status: 403, code: "pubkey_hash_mismatch", message: QrApprovalCopy.pubkeyMismatch)
        }
        let expiresAtMs = Self.positiveInt64(rec["expiresAtMs"]) ?? (payload.expSec * 1000)
        let state = InspectedWebState(
            qrSessionID: Self.nonEmpty(rec["qrSessionId"]) ?? payload.qrSessionId,
            nonce: payload.nonce,
            origin: verifiedOrigin,
            webSignPub: signPub,
            webNoisePub: noisePub,
            webPubKeyHash: payload.webPubKeyHash
        )
        lock.withLock { inspectedWebByID[request.challengeID] = state }
        return .tempWeb(QrTempWebDetails(
            origin: verifiedOrigin,
            browserLabel: Self.nonEmpty(rec["browserLabel"]),
            ipRegion: Self.nonEmpty(rec["ipRegion"]),
            expiresAtMs: expiresAtMs
        ))
    }

    private func approveTempWeb(_ request: QrApprovalRequest, hostID: String, verifyCode: String) async throws {
        guard let state = lock.withLock({ inspectedWebByID[request.challengeID] }) else {
            throw QrApprovalServerError(status: 400, code: "not_inspected", message: QrApprovalCopy.webDetailsMissing)
        }
        guard let url = URL(string: "\(loginBaseURL)/v1/web/qr/approve") else {
            throw QrApprovalServerError(status: 400, code: "invalid_url", message: QrApprovalCopy.couldNotComplete)
        }
        let ctx = try await phoneContext(hostID)
        guard !ctx.phoneID.isEmpty, !ctx.accountID.isEmpty, !ctx.meshID.isEmpty, !ctx.targetNodeID.isEmpty else {
            throw QrApprovalServerError(status: 400, code: "missing_phone_context", message: QrApprovalCopy.connectComputerFirst)
        }
        let signPub = try signer.publicKeyRaw32()
        let issuedAt = UInt64(max(0, nowMs()))
        let expiresAt = issuedAt &+ Self.tempWebDefaultTTLMs
        let grantID = "grant-\(UUID().uuidString.lowercased())"
        let sessionID = state.qrSessionID
        let transcript = QrApprovalCrypto.tempWebGrantV1Transcript(
            accountID: ctx.accountID,
            meshID: ctx.meshID,
            targetNodeID: ctx.targetNodeID,
            grantID: grantID,
            sessionID: sessionID,
            nonce: state.nonce,
            origin: state.origin,
            webSignPub: state.webSignPub,
            webNoisePub: state.webNoisePub,
            issuedAtMs: issuedAt,
            expiresAtMs: expiresAt,
            idleTimeoutMs: Self.tempWebDefaultIdleMs,
            approverPhoneID: ctx.phoneID,
            approverSignPub: signPub
        )
        let sig = try signer.signTranscript(transcript)
        let grant: [String: Any] = [
            "v": 1,
            "grantId": grantID,
            "sessionId": sessionID,
            "accountId": ctx.accountID,
            "meshId": ctx.meshID,
            "targetNodeId": ctx.targetNodeID,
            "nonce": state.nonce,
            "origin": state.origin,
            "webSignPub": QrApprovalCrypto.encodeBase64URL(state.webSignPub),
            "webNoisePub": QrApprovalCrypto.encodeBase64URL(state.webNoisePub),
            "scope": QrApprovalScanCopy.tempWebSessionScope,
            "issuedAtMs": issuedAt,
            "expiresAtMs": expiresAt,
            "idleTimeoutMs": Self.tempWebDefaultIdleMs,
            "approverPhoneId": ctx.phoneID,
            "approverSignPub": QrApprovalCrypto.encodeBase64URL(signPub),
            "sig": QrApprovalCrypto.encodeBase64URL(sig),
        ]
        let body: [String: Any] = [
            "qrSessionId": state.qrSessionID,
            "nonce": state.nonce,
            "numberMatch": verifyCode,
            "grant": grant,
        ]
        let (status, raw) = try await externalTransport(url, body)
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(raw)
        guard (200..<300).contains(status) else {
            throw Self.parseServerError(status: status, parsed: parsed, fallback: GoatL10n.sourceText("Temporary web login approval failed (\(status))."))
        }
    }

    // MARK: - Helpers

    private static func isLoopbackHost(_ host: String?) -> Bool {
        guard let host = host?.lowercased() else { return false }
        return host == "localhost" || host == "127.0.0.1" || host == "::1" || host == "[::1]"
    }

    static func validateExternalEndpointURL(_ url: URL, allowLoopback: Bool) throws {
        let scheme = url.scheme?.lowercased() ?? ""
        if scheme == "https" { return }
        if allowLoopback, scheme == "http", isLoopbackHost(url.host) { return }
        throw QrApprovalServerError(
            status: 0,
            code: "insecure_transport_rejected",
            message: GoatL10n.sourceText("HTTPS is required for QR approval requests.")
        )
    }

    private final class NoQrApprovalRedirect: NSObject, URLSessionTaskDelegate {
        func urlSession(
            _ session: URLSession,
            task: URLSessionTask,
            willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest,
            completionHandler: @escaping @Sendable (URLRequest?) -> Void
        ) {
            completionHandler(nil)
        }
    }

    private static func defaultExternalTransport(
        _ url: URL,
        _ body: [String: Any],
        allowLoopback: Bool
    ) async throws -> (status: Int, body: String) {
        try validateExternalEndpointURL(url, allowLoopback: allowLoopback)
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.setValue("application/json", forHTTPHeaderField: "Accept")
        req.cachePolicy = .reloadIgnoringLocalAndRemoteCacheData
        req.httpShouldHandleCookies = false
        req.timeoutInterval = 20
        req.httpBody = Data(LiveGoatCoreClientProjections.encodeJSON(body).utf8)
        let config = URLSessionConfiguration.ephemeral
        config.httpShouldSetCookies = false
        config.httpCookieAcceptPolicy = .never
        config.urlCache = nil
        config.requestCachePolicy = .reloadIgnoringLocalAndRemoteCacheData
        config.tlsMinimumSupportedProtocolVersion = .TLSv12
        let session = URLSession(configuration: config, delegate: NoQrApprovalRedirect(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for: req)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        return (status, String(decoding: data, as: UTF8.self))
    }

    private static func parseServerError(status: Int, parsed: [String: Any]?, fallback: String) -> QrApprovalServerError {
        let code = nonEmpty(parsed?["error"]) ?? "http_\(status)"
        let message = nonEmpty(parsed?["message"]) ?? fallback
        let pairingGen = (parsed?["pairingGen"] as? Int) ?? (parsed?["pairingGen"] as? NSNumber)?.intValue
        return QrApprovalServerError(status: status, code: code, message: message, pairingGen: pairingGen)
    }

    private static func nonEmpty(_ value: Any?) -> String? {
        guard let str = value as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func positiveInt64(_ value: Any?) -> Int64? {
        if let n = value as? Int64, n > 0 { return n }
        if let n = value as? Int, n > 0 { return Int64(n) }
        if let n = value as? NSNumber, n.int64Value > 0 { return n.int64Value }
        return nil
    }
}

// MARK: - LiveGoatCoreClient / CutoverGated / Deferred Wiring

extension LiveGoatCoreClient: GoatQrApprovalProviding {
    public func makeQrApprovalClient() -> any QrApprovalClient {
        LiveQrApprovalClient(
            penTransport: { [weak self] hostID, method, path, body in
                guard let self else {
                    throw QrApprovalServerError(status: 503, code: "offline", message: QrApprovalCopy.connectComputerFirst)
                }
                let envID = self.resolveQrHostEnvironmentID(for: hostID)
                let bodyText = LiveGoatCoreClientProjections.encodeJSON(body)
                let req = try self.makePenHttpRequest(
                    environmentID: envID,
                    method: method,
                    path: path,
                    headers: ["Accept": "application/json", "Content-Type": "application/json"],
                    bodyText: bodyText,
                    timeoutMs: 20_000
                )
                let response = try await self.bridge.penHttpRequest(request: req)
                return (Int(response.status), response.body)
            },
            phoneContext: { [weak self] hostID in
                guard let self else {
                    throw QrApprovalServerError(status: 503, code: "offline", message: QrApprovalCopy.connectComputerFirst)
                }
                let envID = self.resolveQrHostEnvironmentID(for: hostID)
                let machine = self.lock.withLock { self.pairedMachines[envID] }
                guard let machine else {
                    throw QrApprovalServerError(status: 400, code: "no_host", message: QrApprovalCopy.pairPhoneFirst)
                }
                guard let phoneID = self.frames.phoneID(for: envID), !phoneID.isEmpty else {
                    throw QrApprovalServerError(
                        status: 400,
                        code: "missing_phone_id",
                        message: GoatL10n.sourceText("Phone ID for this computer is not recorded yet. Connect to the computer once and retry.")
                    )
                }
                let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(
                    for: machine,
                    bridge: self.bridge,
                    store: self.machineStore
                )
                guard let noisePubRaw = QrApprovalCrypto.decodeBase64URL(phoneIdentity.noisePubB64)
                    ?? Data(base64Encoded: phoneIdentity.noisePubB64),
                      noisePubRaw.count == 32 else {
                    throw QrApprovalServerError(
                        status: 500,
                        code: "invalid_phone_identity",
                        message: GoatL10n.sourceText("This phone's pairing public key is invalid.")
                    )
                }
                var accountID = self.presenceAndPush.pushTarget(for: envID)?.accountID ?? ""
                var meshID = ""
                if let roomKeyObj = try? await self.performPenHttpJSON(
                    environmentID: envID,
                    method: "GET",
                    path: "/api/account/room-key",
                    timeoutMs: 8_000
                ) {
                    if accountID.isEmpty {
                        accountID = ((roomKeyObj["accountId"] as? String) ?? "")
                            .trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                    meshID = ((roomKeyObj["meshId"] as? String) ?? "")
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                }
                if accountID.isEmpty || meshID.isEmpty,
                   let statusObj = try? await self.performPenHttpJSON(
                    environmentID: envID,
                    method: "GET",
                    path: "/api/account/status",
                    timeoutMs: 8_000
                   ) {
                    let acctObj = statusObj["account"] as? [String: Any]
                    let meshJoinObj = statusObj["meshJoin"] as? [String: Any]
                    if accountID.isEmpty {
                        accountID = ((acctObj?["accountId"] as? String)
                            ?? (statusObj["accountId"] as? String)
                            ?? (acctObj?["sub"] as? String)
                            ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                    if meshID.isEmpty {
                        meshID = ((statusObj["meshId"] as? String)
                            ?? (meshJoinObj?["meshId"] as? String)
                            ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                }
                guard !accountID.isEmpty else {
                    throw QrApprovalServerError(
                        status: 400,
                        code: "missing_account_id",
                        message: GoatL10n.sourceText("Sign in to your GOAT account on this computer first.")
                    )
                }
                guard !meshID.isEmpty else {
                    throw QrApprovalServerError(
                        status: 400,
                        code: "missing_mesh_id",
                        message: GoatL10n.sourceText("This computer's mesh ID is unavailable. Reconnect and retry.")
                    )
                }
                return (
                    phoneID: phoneID,
                    targetNodeID: machine.nodeID,
                    noisePubRaw32: noisePubRaw,
                    accountID: accountID,
                    meshID: meshID
                )
            },
            signer: KeychainQrApprovalSigningKeyProvider(accessGroup: identity.keychainAccessGroup)
        )
    }

    private func resolveQrHostEnvironmentID(for hostID: String) -> String {
        lock.withLock {
            if pairedMachines[hostID] != nil { return hostID }
            if let match = pairedMachines.values.first(where: { $0.nodeID == hostID }) {
                return match.environmentID
            }
            return hostID
        }
    }
}

extension CutoverGatedGoatCoreClient: GoatQrApprovalProviding {
    public func makeQrApprovalClient() -> any QrApprovalClient {
        GatedQrApprovalClient(gate: self)
    }
}

extension DeferredLiveGoatCoreClient: GoatQrApprovalProviding {
    public func makeQrApprovalClient() -> any QrApprovalClient {
        DeferredQrApprovalClient(deferred: self)
    }
}

private final class GatedQrApprovalClient: QrApprovalClient, @unchecked Sendable {
    private let gate: CutoverGatedGoatCoreClient
    private let lock = NSLock()
    private var cached: (any QrApprovalClient)?

    init(gate: CutoverGatedGoatCoreClient) { self.gate = gate }

    private func resolved(from client: any GoatCoreClientProtocol, operation: String) throws -> any QrApprovalClient {
        if let existing = lock.withLock({ cached }) { return existing }
        guard let provider = client as? any GoatQrApprovalProviding else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        let created = provider.makeQrApprovalClient()
        lock.withLock { cached = created }
        return created
    }

    func inspect(_ request: QrApprovalRequest, hostID: String?) async throws -> QrApprovalDetails {
        try await gate.gated("inspecting QR approval") { client in
            let inner = try self.resolved(from: client, operation: "qrApproval.inspect")
            return try await inner.inspect(request, hostID: hostID)
        }
    }

    func approve(_ request: QrApprovalRequest, hostID: String, verifyCode: String) async throws {
        try await gate.gated("approving QR request") { client in
            let inner = try self.resolved(from: client, operation: "qrApproval.approve")
            try await inner.approve(request, hostID: hostID, verifyCode: verifyCode)
        }
    }

    func requestKeyBinding(hostID: String, pairingGen: Int) async throws -> QrApprovalKeyBindingResult {
        try await gate.gated("binding approval signing key") { client in
            let inner = try self.resolved(from: client, operation: "qrApproval.requestKeyBinding")
            return try await inner.requestKeyBinding(hostID: hostID, pairingGen: pairingGen)
        }
    }
}

private final class DeferredQrApprovalClient: QrApprovalClient, @unchecked Sendable {
    private let deferred: DeferredLiveGoatCoreClient
    private let lock = NSLock()
    private var cached: (any QrApprovalClient)?

    init(deferred: DeferredLiveGoatCoreClient) { self.deferred = deferred }

    private func resolved() throws -> any QrApprovalClient {
        if let existing = lock.withLock({ cached }) { return existing }
        guard let provider = deferred.resolveForPenPairing() as? any GoatQrApprovalProviding else {
            throw GoatCoreError.coreBindingNotAttached(operation: "qrApproval")
        }
        let client = provider.makeQrApprovalClient()
        lock.withLock { cached = client }
        return client
    }

    func inspect(_ request: QrApprovalRequest, hostID: String?) async throws -> QrApprovalDetails {
        try await resolved().inspect(request, hostID: hostID)
    }

    func approve(_ request: QrApprovalRequest, hostID: String, verifyCode: String) async throws {
        try await resolved().approve(request, hostID: hostID, verifyCode: verifyCode)
    }

    func requestKeyBinding(hostID: String, pairingGen: Int) async throws -> QrApprovalKeyBindingResult {
        try await resolved().requestKeyBinding(hostID: hostID, pairingGen: pairingGen)
    }
}
