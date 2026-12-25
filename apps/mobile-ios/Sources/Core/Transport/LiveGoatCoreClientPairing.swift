import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif
#if canImport(UIKit)
import UIKit
#endif

/// Executes Path 1 (Pen QR v1/v2 + pairing link) real-hub pairing handshake over `PenPairingService`
/// and delegates canonical pairing link parsing (`R-17C` `parse_pairing_link_json`) and relay resolution
/// (`RS-9` `wire_resolve_pen_relays`) to Rust FFI.
enum LiveGoatCoreClientPairing {
    private static let pairPostTimeoutMs: UInt32 = 20_000
    private static let pairResultPollTimeoutMs: UInt32 = 35_000
    private static let pairCancelTimeoutMs: UInt32 = 5_000
    private static let pairResultTotalTimeoutSeconds: TimeInterval = 120
    private static let maxResultPollAttempts = 120

    /// Parses any raw pairing input (Pen QR v1/v2 link, custom-scheme redirect/token URI,
    /// direct HTTPS/LAN/Tailscale URL, or manual code) via Rust `R-17C` `parse_pairing_link_json`,
    /// failing closed with opaque constant-text errors that never echo secrets or raw URLs.
    static func parsePairingLink(
        _ rawInput: String,
        compiledRelays: [String] = PairingLinkParser.defaultPenRelays,
        nowUnixSeconds: Int64? = nil,
        acceptedSchemes: [String]? = nil,
        allowRawQrBase64: Bool = false
    ) throws -> ParsedPairingInput {
        #if canImport(GoatClientCore)
        var options: [String: Any] = [
            "compiledRelays": compiledRelays,
            "allowRawQrBase64": allowRawQrBase64,
        ]
        if let nowUnixSeconds { options["nowUnixSeconds"] = nowUnixSeconds }
        if let acceptedSchemes { options["acceptedSchemes"] = acceptedSchemes }
        let rawJSON: String
        do {
            rawJSON = try GoatClientCore.parsePairingLinkJson(
                rawInput: rawInput,
                optionsJson: LiveGoatCoreClientProjections.encodeJSON(options)
            )
        } catch let err as PenServiceError {
            switch err {
            case .Failed(_, let detail):
                throw GoatCoreError.invalidPairingInput(reason: detail)
            }
        }
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON),
              let kind = root["kind"] as? String else {
            throw GoatCoreError.invalidPairingInput(reason: "Malformed pairing parser output.")
        }
        switch kind {
        case "pen_qr":
            guard let qr = root["penQr"] as? [String: Any],
                  let version = (qr["version"] as? Int) ?? (qr["version"] as? NSNumber)?.intValue,
                  let nodeID = qr["nodeId"] as? String,
                  let serverNoisePubB64 = qr["serverNoisePubB64"] as? String,
                  let secretB64 = qr["secretB64"] as? String,
                  let expiresAt = LiveGoatCoreClientProjections.uint64Value(qr["expiresAtUnixSeconds"]).flatMap({ UInt32(exactly: $0) }) else {
                throw GoatCoreError.invalidPairingInput(reason: "Incomplete Pen QR payload from parser.")
            }
            return .penQR(ParsedPenQrPayload(
                version: version, nodeID: nodeID, serverNoisePubB64: serverNoisePubB64,
                secretB64: secretB64, expiresAtUnixSeconds: expiresAt,
                relays: (qr["relays"] as? [String]) ?? [], direct: (qr["direct"] as? [String]) ?? []
            ))
        case "pen_token_link", "direct_host_url":
            guard let targetURL = root["targetUrl"] as? String, !targetURL.isEmpty else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing URI missing target URL.")
            }
            return .pairingURI(targetURL: targetURL, token: root["token"] as? String)
        case "manual_code":
            guard let code = root["code"] as? String, !code.isEmpty else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing code missing value.")
            }
            return .manualCode(code: code)
        default:
            throw GoatCoreError.invalidPairingInput(reason: "Unsupported pairing payload kind.")
        }
        #else
        guard rawInput.utf8.count <= 4_096 else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing input exceeds maximum allowed length.")
        }
        let trimmed = rawInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawInput.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7F || $0 == "\\" }) else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing input contains disallowed control or escape characters.")
        }
        if let acceptedSchemes, let schemeRange = trimmed.range(of: "://") {
            let scheme = String(trimmed[..<schemeRange.lowerBound]).lowercased()
            if scheme != "http" && scheme != "https" {
                let allowed = Set(acceptedSchemes.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
                guard allowed.contains(scheme) else {
                    throw GoatCoreError.invalidPairingInput(reason: "Unsupported pairing URL scheme.")
                }
            }
        }
        if allowRawQrBase64, !trimmed.contains("://"), trimmed.count >= 110,
           trimmed.utf8.allSatisfy({ ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x41 && $0 <= 0x5A) || ($0 >= 0x61 && $0 <= 0x7A) || $0 == 0x2D || $0 == 0x5F }) {
            guard let data = PairingLinkParser.decodeBase64URL(trimmed) else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing QR payload is not valid base64url.")
            }
            return .penQR(try PairingLinkParser.decodePenQrBytes(
                data, compiledRelays: compiledRelays, nowUnixSeconds: nowUnixSeconds ?? Int64(Date().timeIntervalSince1970)
            ))
        }
        return try PairingLinkParser.parse(
            rawInput, compiledRelays: compiledRelays, nowUnixSeconds: nowUnixSeconds ?? Int64(Date().timeIntervalSince1970)
        )
        #endif
    }

    static func loadPhoneIdentity(
        for machine: PersistedPairedMachineRecord,
        bridge: any NativeClientBridgeProtocol,
        store: NativePairedMachineStore
    ) throws -> PenPhoneIdentityRecord {
        if let keyRef = machine.phoneKeyRef?.trimmingCharacters(in: .whitespacesAndNewlines), !keyRef.isEmpty {
            guard let existingKey = store.loadPhoneNoiseKeyB64(forKeyRef: keyRef) else {
                throw GoatCoreError.rpcFailure(message: "Missing migrated phone Noise key for '\(machine.displayName)'.")
            }
            return try bridge.phoneIdentity(fromNoiseKeyB64: existingKey)
        }
        return try loadOrCreatePhoneIdentity(bridge: bridge, store: store)
    }

    static func loadOrCreatePhoneIdentity(bridge: any NativeClientBridgeProtocol, store: NativePairedMachineStore) throws -> PenPhoneIdentityRecord {
        if let existingKey = store.loadPhoneNoiseKeyB64(), let identity = try? bridge.phoneIdentity(fromNoiseKeyB64: existingKey) {
            return identity
        }
        let created = try bridge.newPhoneIdentity()
        store.savePhoneNoiseKeyB64(created.noiseKeyB64)
        return created
    }

    /// Sanitizes device name to 1..64 non-control ASCII/UTF-8 characters matching `goat2_contracts::phone::valid_name`.
    static func sanitizedDeviceName(_ raw: String? = nil, isPad: Bool = GoatDeviceFamily.isPad) -> String {
        #if canImport(UIKit)
        let defaultName = genericDeviceName(isPad: isPad)
        #else
        let defaultName = Host.current().localizedName ?? "GOAT iOS"
        #endif
        let candidate = (raw?.isEmpty == false) ? raw! : defaultName
        let cleaned = String(String.UnicodeScalarView(candidate.unicodeScalars.filter { $0.value >= 0x20 && $0.value != 0x7F }))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? "GOAT \(genericDeviceName(isPad: isPad))" : String(cleaned.prefix(64))
    }

    static func genericDeviceName(isPad: Bool) -> String { isPad ? "iPad" : "iPhone" }

    private static func checkCurrent(_ isCurrent: (@Sendable () -> Bool)?) throws {
        if let isCurrent, !isCurrent() { throw CancellationError() }
    }

    private static func runCancellable<T>(_ isCurrent: (@Sendable () -> Bool)?, _ op: () throws -> T) throws -> T {
        try checkCurrent(isCurrent)
        do {
            let value = try op()
            try checkCurrent(isCurrent)
            return value
        } catch {
            try checkCurrent(isCurrent)
            throw error
        }
    }

    static func pairWithPenQR(
        qr: ParsedPenQrPayload,
        bridge: any NativeClientBridgeProtocol,
        store: NativePairedMachineStore,
        deviceName: String? = nil,
        approvalKey: (any QrApprovalSigningKeyProvider)? = nil,
        nameFor: (@Sendable (PersistedPairedMachineRecord) -> String)? = nil,
        onSasCode: (@Sendable (String) -> Void)? = nil,
        isCurrent: (@Sendable () -> Bool)? = nil,
        onHandleOpened: (@Sendable (String) -> Bool)? = nil,
        onHandleClosed: (@Sendable (String) -> Bool)? = nil,
        onReview: (@Sendable (PersistedPairedMachineRecord) throws -> Void)? = nil,
        onCommitRecord: (@Sendable (PersistedPairedMachineRecord) -> Bool)? = nil
    ) throws -> PersistedPairedMachineRecord {
        try checkCurrent(isCurrent)
        let phoneIdentity = try loadOrCreatePhoneIdentity(bridge: bridge, store: store)
        let dialRelays = resolvedRelays(relays: qr.relays, direct: qr.direct, compiledRelays: bridge.compiledRelays()).relays
        GoatCoreLog.info("Pen pairing dial started nodeId=\(qr.nodeID) service=goat2 relays=\(dialRelays.count) direct=\(qr.direct.count)")
        let dial = PenPairingDialRequest(
            nodeID: qr.nodeID, remoteNoisePubB64: qr.serverNoisePubB64, secretB64: qr.secretB64,
            localNoiseKeyB64: phoneIdentity.noiseKeyB64, relays: dialRelays, direct: qr.direct,
            service: "goat2", timeoutMs: pairPostTimeoutMs
        )
        let opened: PenPairingOpenedRecord
        do {
            opened = try bridge.pairOpen(request: dial)
        } catch {
            try checkCurrent(isCurrent)
            throw error
        }
        // Not `runCancellable`: it would throw for a pairing cancelled during the dial and drop the opened handle.
        if let onHandleOpened, !onHandleOpened(opened.handleID) {
            bridge.pairClose(handleID: opened.handleID)
            throw CancellationError()
        }
        var pairSubmitted = false, pairSucceeded = false, hostEnded = false
        defer {
            if pairSucceeded {
                _ = onHandleClosed?(opened.handleID)
                bridge.pairClose(handleID: opened.handleID)
            } else if onHandleClosed?(opened.handleID) ?? true {
                if pairSubmitted && !hostEnded {
                    _ = try? bridge.pairHttp(handleID: opened.handleID, method: "POST", path: "/api/pen/pair/cancel", bodyText: nil, timeoutMs: pairCancelTimeoutMs)
                }
                bridge.pairClose(handleID: opened.handleID)
            }
        }
        try checkCurrent(isCurrent)
        onSasCode?(opened.sasCode)
        GoatCoreLog.info("Pen pairing opened nodeId=\(qr.nodeID) awaiting host confirmation")

        let appVersion = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "1.0.0"
        var requestFields: [String: Any] = ["name": sanitizedDeviceName(deviceName), "platform": "ios", "appVersion": appVersion]
        requestFields.merge(approvalKeyFields(approvalKey, noisePubB64: phoneIdentity.noisePubB64, sasB64: opened.sasB64)) { $1 }
        let requestBody = LiveGoatCoreClientProjections.encodeJSON(requestFields)
        let postResp = try runCancellable(isCurrent) {
            pairSubmitted = true
            return try bridge.pairHttp(handleID: opened.handleID, method: "POST", path: "/api/pen/pair", bodyText: requestBody, timeoutMs: pairPostTimeoutMs)
        }
        guard (200..<300).contains(postResp.status) else {
            hostEnded = true
            GoatCoreLog.warning("Pen pairing request rejected status=\(postResp.status)")
            throw refusal(in: postResp) ?? (postResp.status == 429 ? PairingFailureReason.tooManyRequests : .hostRejected)
        }

        let postObj = LiveGoatCoreClientProjections.parseJSONObject(postResp.bodyText)
        var finalObj: [String: Any]?
        if postResp.status == 200, let env = postObj?["environmentId"] as? String, !env.isEmpty {
            finalObj = postObj
        } else {
            let pollDeadline = Date().addingTimeInterval(pairResultTotalTimeoutSeconds)
            for _ in 0..<maxResultPollAttempts where Date() < pollDeadline {
                let pollResp = try runCancellable(isCurrent) {
                    try bridge.pairHttp(handleID: opened.handleID, method: "GET", path: "/api/pen/pair/result", bodyText: nil, timeoutMs: pairResultPollTimeoutMs)
                }
                if pollResp.status == 204 { continue }
                if pollResp.status == 409 {
                    hostEnded = true
                    throw refusal(in: pollResp) ?? PenPairingHostRefusal(reason: "declined")
                }
                guard pollResp.status == 200 else {
                    GoatCoreLog.warning("Pen pairing approval poll failed status=\(pollResp.status)")
                    throw PairingFailureReason.hostRejected
                }
                let pollObj = LiveGoatCoreClientProjections.parseJSONObject(pollResp.bodyText)
                if let env = pollObj?["environmentId"] as? String, !env.isEmpty { finalObj = pollObj; break }
                let legacy = ((pollObj?["status"] as? String) ?? "").lowercased()
                if ["denied", "rejected", "expired"].contains(legacy) {
                    throw PenPairingHostRefusal(reason: legacy)
                }
            }
            if finalObj == nil {
                throw PairingFailureReason.notApproved
            }
        }

        try checkCurrent(isCurrent)
        let envID = (finalObj?["environmentId"] as? String) ?? (finalObj?["machineId"] as? String) ?? qr.nodeID
        let displayName = (finalObj?["label"] as? String) ?? (finalObj?["hostName"] as? String) ?? (finalObj?["machineName"] as? String) ?? "Host \(qr.nodeID.prefix(6))"
        let relays = (finalObj?["relays"] as? [String]).flatMap { $0.isEmpty ? nil : $0 } ?? qr.relays
        let direct = (finalObj?["direct"] as? [String]).flatMap { $0.isEmpty ? nil : $0 } ?? qr.direct
        var record = PersistedPairedMachineRecord(
            environmentID: envID, nodeID: qr.nodeID, displayName: displayName,
            remoteNoisePubB64: qr.serverNoisePubB64, relays: relays, direct: direct,
            hostAddress: direct.first ?? relays.first ?? qr.nodeID, routeKindRaw: qr.inferredRouteKind.rawValue
        )
        if let nameFor { record = record.named(nameFor(record)) }
        try onReview?(record)
        try checkCurrent(isCurrent)
        if let onCommitRecord, !onCommitRecord(record) { throw CancellationError() }
        pairSucceeded = true
        return record
    }

    /// The approval key and its proof for this pairing. Without a usable key both stay out, and the pairing goes on.
    static func approvalKeyFields(_ key: (any QrApprovalSigningKeyProvider)?, noisePubB64: String, sasB64: String?) -> [String: String] {
        guard let key, let sas = sasB64.flatMap(QrApprovalCrypto.decodeBase64URL), sas.count == 32,
              let noise = MachineKeys.canonicalKey(noisePubB64).flatMap(QrApprovalCrypto.decodeBase64URL),
              let signPub = try? key.publicKeyRaw32(), signPub.count == 32,
              let proof = try? key.signTranscript(QrApprovalCrypto.phoneBindPairV1Transcript(noisePub: noise, sas: sas, signPub: signPub))
        else { return [:] }
        return ["signPub": QrApprovalCrypto.encodeBase64URL(signPub), "signPubProof": QrApprovalCrypto.encodeBase64URL(proof)]
    }

    /// The host's no, when the answer carries one (409 with "declined", "expired" or "full").
    private static func refusal(in response: PenPairingHttpResponse) -> PenPairingHostRefusal? {
        guard response.status == 409,
              let reason = LiveGoatCoreClientProjections.parseJSONObject(response.bodyText)?["reason"] as? String else { return nil }
        return PenPairingHostRefusal(reason: reason)
    }

    static func resolvedRelays(
        relays: [String],
        direct: [String],
        compiledRelays: [String]
    ) -> (relays: [String], fallbackRelays: [String]) {
        let cleanRelays = relays.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let cleanDirect = direct.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        if cleanRelays.isEmpty && !cleanDirect.isEmpty { return ([], []) }
        let cleanCompiled = compiledRelays.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let fallback = cleanCompiled.isEmpty ? PairingLinkParser.defaultPenRelays : cleanCompiled
        let resolved = MobileWireRoutingBridge.resolvePenRelays(
            relays: cleanRelays,
            directEndpoints: cleanDirect,
            defaultRelays: fallback
        )
        return (resolved, fallback)
    }

    static func openSocketRequest(
        for machine: PersistedPairedMachineRecord,
        generation: UInt64,
        localNoiseKeyB64: String,
        compiledRelays: [String] = PairingLinkParser.defaultPenRelays
    ) -> PenOpenSocketRequest {
        let resolved = resolvedRelays(relays: machine.relays, direct: machine.direct, compiledRelays: compiledRelays)
        return PenOpenSocketRequest(
            socketID: "pen-\(machine.environmentID)-\(generation)", generation: generation,
            nodeID: machine.nodeID, remoteNoisePubB64: machine.remoteNoisePubB64,
            localNoiseKeyB64: localNoiseKeyB64, localSignKeyB64: "",
            relays: resolved.relays, fallbackRelays: resolved.fallbackRelays, direct: machine.direct,
            service: "goat2", wsPath: "/ws", timeoutMs: 30_000
        )
    }
}

extension LiveGoatCoreClient {
    /// Admits or updates a Google/Cloud Account-approved host into `pairedMachines` without
    /// overwriting or disconnecting other paired machines. Fails closed on Keychain write failure,
    /// invalid phone identity, or cross-lineage/TOFU key mismatch.
    func admitCloudAccountMachine(
        environmentID: String, nodeID: String, displayName: String,
        remoteNoisePubB64: String, relays: [String], phoneKey: String, keyRef: String
    ) throws {
        guard keyRef.hasPrefix("goat.native.cloud.identity."),
              !environmentID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !nodeID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !remoteNoisePubB64.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid cloud machine identity.")
        }
        _ = try bridge.phoneIdentity(fromNoiseKeyB64: phoneKey)
        // Account data may bring routes. It never replaces the keys of a machine that a person checked.
        let checked = machinePins.pin(nodeID: nodeID)
        for pin in [checked, machinePins.pin(environmentID: environmentID)].compactMap({ $0 }) {
            guard pin.nodeID == nodeID, pin.noisePubB64 == MachineKeys.canonicalKey(remoteNoisePubB64) else {
                throw GoatCoreError.rpcFailure(message: "Refused cloud host update for a checked computer with other keys.")
            }
        }

        func isAllowedTransition(_ existing: PersistedPairedMachineRecord) -> Bool {
            guard existing.remoteNoisePubB64 == remoteNoisePubB64, existing.nodeID == nodeID else { return false }
            guard let existingRef = existing.phoneKeyRef?.trimmingCharacters(in: .whitespacesAndNewlines), !existingRef.isEmpty else { return true }
            return existingRef.hasPrefix("goat.native.cloud.identity.")
                || existingRef == LegacyExpoSecureStoreKeys.phoneIdentityV1
                || existingRef.hasPrefix(LegacyExpoSecureStoreKeys.penKeyPrefix)
        }

        func validateLineageLocked() throws -> (staleEnvIDs: [String], direct: [String], hostAddr: String?, routeKind: String?) {
            var directEndpoints: [String] = [], hostAddr: String?, routeKind: String?
            if let existing = pairedMachines[environmentID] {
                guard isAllowedTransition(existing) else {
                    throw GoatCoreError.rpcFailure(message: "Refused cloud host update with mismatched lineage or key.")
                }
                if !existing.direct.isEmpty { directEndpoints = existing.direct; hostAddr = existing.hostAddress; routeKind = existing.routeKindRaw }
            }
            let stale = pairedMachines.values.filter { $0.nodeID == nodeID && $0.environmentID != environmentID }
            for existing in stale {
                guard isAllowedTransition(existing) else {
                    throw GoatCoreError.rpcFailure(message: "Refused cloud host replacement with mismatched lineage or key.")
                }
                if directEndpoints.isEmpty && !existing.direct.isEmpty {
                    directEndpoints = existing.direct; hostAddr = existing.hostAddress; routeKind = existing.routeKindRaw
                }
            }
            return (stale.map(\.environmentID), directEndpoints, hostAddr, routeKind)
        }

        let (_, preservedDirect, preservedHostAddress, preservedRouteKindRaw) = try lock.withLock(validateLineageLocked)
        let trimmedName = (checked?.confirmedName ?? displayName).trimmingCharacters(in: .whitespacesAndNewlines)
        let record = PersistedPairedMachineRecord(
            environmentID: environmentID, nodeID: nodeID, displayName: trimmedName.isEmpty ? nodeID : trimmedName,
            remoteNoisePubB64: remoteNoisePubB64, relays: relays, direct: preservedDirect,
            hostAddress: preservedDirect.first ?? relays.first ?? preservedHostAddress ?? "",
            routeKindRaw: preservedDirect.isEmpty ? ConnectionRouteKind.penRelay.rawValue : (preservedRouteKindRaw ?? ConnectionRouteKind.penRelay.rawValue),
            phoneKeyRef: keyRef
        )
        guard machineStore.savePhoneNoiseKeyB64(phoneKey, forKeyRef: keyRef, accessibility: .whenUnlockedThisDeviceOnly) else {
            throw GoatCoreError.rpcFailure(message: "Could not persist cloud phone Noise key to Keychain.")
        }

        struct RollbackState {
            let pairedMachines: [String: PersistedPairedMachineRecord]
            let machineOrder: [String]
            let activeMachineID: String?
            let connectionStatus: MachineConnectionStatus?
        }

        let knowsSavedMachines = !hasPendingHydrationRetry
        let (rollback, evictedEnvIDs, evictedSockets) = try lock.withLock { () -> (RollbackState, [String], [String]) in
            let stale = try validateLineageLocked().staleEnvIDs
            let snapshot = RollbackState(pairedMachines: pairedMachines, machineOrder: machineOrder, activeMachineID: activeMachineID, connectionStatus: connectionStatusByEnv[environmentID])
            var closedSockets: [String] = []
            for oldEnv in stale {
                pairedMachines.removeValue(forKey: oldEnv)
                machineOrder.removeAll { $0 == oldEnv }
                connectionStatusByEnv.removeValue(forKey: oldEnv)
                subscribedThreadsByEnv.removeValue(forKey: oldEnv)
                cachedBotsRawJSONByEnv.removeValue(forKey: oldEnv)
                reconnectWorkItemByEnv.removeValue(forKey: oldEnv)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: oldEnv)
                reconnectAttemptByEnv.removeValue(forKey: oldEnv)
                revokedEnvIDs.remove(oldEnv)
                closedSockets.append(contentsOf: [socketIDByEnv.removeValue(forKey: oldEnv), pendingSocketIDByEnv.removeValue(forKey: oldEnv)].compactMap { $0 })
            }
            if pairedMachines[environmentID] != nil {
                closedSockets.append(contentsOf: [socketIDByEnv.removeValue(forKey: environmentID), pendingSocketIDByEnv.removeValue(forKey: environmentID)].compactMap { $0 })
            }
            pairedMachines[environmentID] = record
            if !machineOrder.contains(environmentID) { machineOrder.append(environmentID) }
            if activeMachineID == nil { activeMachineID = environmentID }
            connectionStatusByEnv[environmentID] = .connecting
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: environmentID)
            reconnectAttemptByEnv.removeValue(forKey: environmentID)
            revokedEnvIDs.remove(environmentID)
            return (snapshot, stale, closedSockets)
        }
        let lostEarlierPairing = LiveRemovedMachines.shared.contains(client: self, environmentID: environmentID)
        LiveRemovedMachines.shared.forget(client: self, environmentID: environmentID)
        // Messages from an earlier pairing, as in `pairMachine`: they must be gone before the socket opens.
        if (knowsSavedMachines && rollback.pairedMachines[environmentID] == nil) || lostEarlierPairing { discardOutbox(environmentID: environmentID) }
        connectionRecovery.link.forgetRefusal(environmentID: environmentID)
        do {
            try connectMachineSocket(record)
        } catch {
            lock.withLock {
                pairedMachines = rollback.pairedMachines; machineOrder = rollback.machineOrder; activeMachineID = rollback.activeMachineID
                if let prev = rollback.connectionStatus { connectionStatusByEnv[environmentID] = prev }
                else { connectionStatusByEnv.removeValue(forKey: environmentID) }
            }
            throw error
        }
        for oldSock in evictedSockets { bridge.closeManagedSocket(socketID: oldSock, reason: "replaced") }
        for oldEnv in evictedEnvIDs { frames.clearEnvironment(oldEnv) }
        persistMachinesSnapshot()
        if let active = lock.withLock({ activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } }) {
            machineStore.saveActiveMachineID(active)
        }
        notifyWorkspaceChanged()
    }

    func dependentFleetPeerLabels(forHubEnvironmentID hubEnvironmentID: String) -> [String] {
        let directNodeIDs: Set<String> = lock.withLock {
            var ids = Set<String>()
            for (envID, rec) in pairedMachines where envID != hubEnvironmentID { ids.insert(envID); ids.insert(rec.nodeID) }
            return ids
        }
        return frames.catalog.dependentFleetPeerLabels(forTransport: hubEnvironmentID, excludingNodeIDs: directNodeIDs)
    }

    func directPairedMachinesSnapshot() -> [PenPairedMachine] {
        lock.withLock {
            machineOrder.compactMap { envID in
                guard let rec = pairedMachines[envID] else { return nil }
                return PenPairedMachine(
                    nodeId: rec.environmentID, label: frames.hostLabel(for: envID) ?? rec.displayName,
                    environmentId: rec.environmentID, relayCount: max(1, rec.relays.count), refused: revokedEnvIDs.contains(envID),
                    penNodeID: rec.nodeID, noisePubB64: rec.remoteNoisePubB64
                )
            }
        }
    }
}
