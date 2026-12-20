import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// Executes Path 1 (Pen QR v1/v2 + pairing link) real-hub pairing handshake over `PenPairingService`:
/// `pairOpen` -> `POST /api/pen/pair` -> `GET /api/pen/pair/result` (35s poll timeout > host 25s hold) ->
/// `openManagedSocket(localSignKeyB64: "", service: "goat2", wsPath: "/ws")`.
enum LiveGoatCoreClientPairing {
    private static let pairPostTimeoutMs: UInt32 = 20_000
    private static let pairResultPollTimeoutMs: UInt32 = 35_000
    private static let pairCancelTimeoutMs: UInt32 = 5_000
    private static let pairResultTotalTimeoutSeconds: TimeInterval = 120
    private static let maxResultPollAttempts = 120

    static func loadPhoneIdentity(
        for machine: PersistedPairedMachineRecord,
        bridge: any NativeClientBridgeProtocol,
        store: NativePairedMachineStore
    ) throws -> PenPhoneIdentityRecord {
        if let keyRef = machine.phoneKeyRef?.trimmingCharacters(in: .whitespacesAndNewlines),
           !keyRef.isEmpty {
            guard let existingKey = store.loadPhoneNoiseKeyB64(forKeyRef: keyRef) else {
                throw GoatCoreError.rpcFailure(
                    message: "Missing migrated phone Noise key for '\(machine.displayName)'."
                )
            }
            return try bridge.phoneIdentity(fromNoiseKeyB64: existingKey)
        }
        return try loadOrCreatePhoneIdentity(bridge: bridge, store: store)
    }

    static func loadOrCreatePhoneIdentity(
        bridge: any NativeClientBridgeProtocol,
        store: NativePairedMachineStore
    ) throws -> PenPhoneIdentityRecord {
        if let existingKey = store.loadPhoneNoiseKeyB64(),
           let identity = try? bridge.phoneIdentity(fromNoiseKeyB64: existingKey) {
            return identity
        }
        let created = try bridge.newPhoneIdentity()
        store.savePhoneNoiseKeyB64(created.noiseKeyB64)
        return created
    }

    /// Sanitizes device name to 1..64 non-control ASCII/UTF-8 characters matching `goat2_contracts::phone::valid_name`.
    static func sanitizedDeviceName(_ raw: String? = nil) -> String {
        let candidate: String
        if let raw, !raw.isEmpty {
            candidate = raw
        } else {
            #if canImport(UIKit)
            candidate = "iPhone"
            #else
            candidate = Host.current().localizedName ?? "GOAT iOS"
            #endif
        }
        let filteredScalars = candidate.unicodeScalars.filter { scalar in
            scalar.value >= 0x20 && scalar.value != 0x7F
        }
        let cleaned = String(String.UnicodeScalarView(filteredScalars))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if cleaned.isEmpty {
            return "GOAT iPhone"
        }
        return String(cleaned.prefix(64))
    }

    static func pairWithPenQR(
        qr: ParsedPenQrPayload,
        bridge: any NativeClientBridgeProtocol,
        store: NativePairedMachineStore,
        deviceName: String? = nil,
        onSasCode: (@Sendable (String) -> Void)? = nil,
        isCurrent: (@Sendable () -> Bool)? = nil,
        onHandleOpened: (@Sendable (String) -> Bool)? = nil,
        onHandleClosed: (@Sendable (String) -> Bool)? = nil,
        onCommitRecord: (@Sendable (PersistedPairedMachineRecord) -> Bool)? = nil
    ) throws -> PersistedPairedMachineRecord {
        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }
        let phoneIdentity = try loadOrCreatePhoneIdentity(bridge: bridge, store: store)
        let dialRelays = Self.resolvedRelays(
            relays: qr.relays,
            direct: qr.direct,
            compiledRelays: bridge.compiledRelays()
        ).relays
        GoatCoreLog.info("Pen pairing dial started nodeId=\(qr.nodeID) service=goat2 relays=\(dialRelays.count) direct=\(qr.direct.count)")
        let dial = PenPairingDialRequest(
            nodeID: qr.nodeID,
            remoteNoisePubB64: qr.serverNoisePubB64,
            secretB64: qr.secretB64,
            localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            relays: dialRelays,
            direct: qr.direct,
            service: "goat2",
            timeoutMs: pairPostTimeoutMs
        )
        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }
        let opened: PenPairingOpenedRecord
        do {
            opened = try bridge.pairOpen(request: dial)
        } catch {
            if let isCurrent, !isCurrent() {
                throw CancellationError()
            }
            throw error
        }
        if let onHandleOpened, !onHandleOpened(opened.handleID) {
            bridge.pairClose(handleID: opened.handleID)
            throw CancellationError()
        }
        var pairSubmitted = false
        var pairSucceeded = false
        var hostEnded = false
        defer {
            if pairSucceeded {
                // `onCommitRecord` already cleared the active handle under lock so no concurrent cancel can race.
                _ = onHandleClosed?(opened.handleID)
                bridge.pairClose(handleID: opened.handleID)
            } else {
                let shouldClose = onHandleClosed?(opened.handleID) ?? true
                if shouldClose {
                    if pairSubmitted && !hostEnded {
                        _ = try? bridge.pairHttp(
                            handleID: opened.handleID,
                            method: "POST",
                            path: "/api/pen/pair/cancel",
                            bodyText: nil,
                            timeoutMs: pairCancelTimeoutMs
                        )
                    }
                    bridge.pairClose(handleID: opened.handleID)
                }
            }
        }
        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }
        onSasCode?(opened.sasCode)
        GoatCoreLog.info("Pen pairing opened nodeId=\(qr.nodeID) awaiting host confirmation")

        let safeName = sanitizedDeviceName(deviceName)
        let appVersion = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "1.0.0"
        // Exact `PairBody` contract (`crates/goat2-host-ws/src/phone_pairing.rs:193-209`):
        // omit `signPub` unless accompanied by a valid `PhoneBindPairV1` `signPubProof`.
        let requestBody = LiveGoatCoreClientProjections.encodeJSON([
            "name": safeName,
            "platform": "ios",
            "appVersion": appVersion,
        ])
        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }
        let postResp: PenPairingHttpResponse
        do {
            pairSubmitted = true
            postResp = try bridge.pairHttp(
                handleID: opened.handleID,
                method: "POST",
                path: "/api/pen/pair",
                bodyText: requestBody,
                timeoutMs: pairPostTimeoutMs
            )
        } catch {
            if let isCurrent, !isCurrent() {
                throw CancellationError()
            }
            throw error
        }
        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }
        guard (200..<300).contains(postResp.status) else {
            hostEnded = true
            throw GoatCoreError.rpcFailure(
                message: "Host pairing request rejected (HTTP \(postResp.status))."
            )
        }

        let postObj = LiveGoatCoreClientProjections.parseJSONObject(postResp.bodyText)
        var finalObj: [String: Any]?
        if postResp.status == 200, let env = postObj?["environmentId"] as? String, !env.isEmpty {
            finalObj = postObj
        } else {
            // Poll `GET /api/pen/pair/result` (bound to Pen stream; 204 = pending, 200 = approved, 409 = refused).
            var approved = false
            let pollDeadline = Date().addingTimeInterval(pairResultTotalTimeoutSeconds)
            for _ in 0..<maxResultPollAttempts where Date() < pollDeadline {
                if let isCurrent, !isCurrent() {
                    throw CancellationError()
                }
                let pollResp: PenPairingHttpResponse
                do {
                    pollResp = try bridge.pairHttp(
                        handleID: opened.handleID,
                        method: "GET",
                        path: "/api/pen/pair/result",
                        bodyText: nil,
                        timeoutMs: pairResultPollTimeoutMs
                    )
                } catch {
                    if let isCurrent, !isCurrent() {
                        throw CancellationError()
                    }
                    throw error
                }
                if let isCurrent, !isCurrent() {
                    throw CancellationError()
                }
                if pollResp.status == 204 {
                    continue
                }
                if pollResp.status == 409 {
                    hostEnded = true
                    let errObj = LiveGoatCoreClientProjections.parseJSONObject(pollResp.bodyText)
                    let reason = (errObj?["reason"] as? String) ?? "declined"
                    throw GoatCoreError.rpcFailure(message: "Pairing request was \(reason) on the host.")
                }
                guard pollResp.status == 200 else {
                    throw GoatCoreError.rpcFailure(
                        message: "Pairing approval poll failed (HTTP \(pollResp.status))."
                    )
                }
                let pollObj = LiveGoatCoreClientProjections.parseJSONObject(pollResp.bodyText)
                if let env = pollObj?["environmentId"] as? String, !env.isEmpty {
                    finalObj = pollObj
                    approved = true
                    break
                }
                let legacyStatus = ((pollObj?["status"] as? String) ?? "").lowercased()
                if legacyStatus == "denied" || legacyStatus == "rejected" || legacyStatus == "expired" {
                    throw GoatCoreError.rpcFailure(message: "Pairing request was \(legacyStatus) on the host.")
                }
            }
            if !approved {
                throw GoatCoreError.rpcFailure(message: "Timed out waiting for pairing approval on the host (SAS \(opened.sasCode)).")
            }
        }

        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }

        let envID = (finalObj?["environmentId"] as? String)
            ?? (finalObj?["machineId"] as? String)
            ?? qr.nodeID
        let displayName = (finalObj?["label"] as? String)
            ?? (finalObj?["hostName"] as? String)
            ?? (finalObj?["machineName"] as? String)
            ?? "Host \(qr.nodeID.prefix(6))"
        let relays = (finalObj?["relays"] as? [String]).flatMap { $0.isEmpty ? nil : $0 } ?? qr.relays
        let direct = (finalObj?["direct"] as? [String]).flatMap { $0.isEmpty ? nil : $0 } ?? qr.direct
        let hostAddress = direct.first ?? relays.first ?? qr.nodeID

        let record = PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: qr.nodeID,
            displayName: displayName,
            remoteNoisePubB64: qr.serverNoisePubB64,
            relays: relays,
            direct: direct,
            hostAddress: hostAddress,
            routeKindRaw: qr.inferredRouteKind.rawValue
        )
        if let onCommitRecord {
            guard onCommitRecord(record) else {
                throw CancellationError()
            }
        }
        pairSucceeded = true
        return record
    }

    static func resolvedRelays(
        relays: [String],
        direct: [String],
        compiledRelays: [String]
    ) -> (relays: [String], fallbackRelays: [String]) {
        if relays.isEmpty && !direct.isEmpty {
            // Relay-free direct LAN / Tailscale pairing must never inject fallback public relays.
            return ([], [])
        }
        let fallback = compiledRelays.isEmpty ? PairingLinkParser.defaultPenRelays : compiledRelays
        return (relays.isEmpty ? fallback : relays, fallback)
    }

    static func openSocketRequest(
        for machine: PersistedPairedMachineRecord,
        generation: UInt64,
        localNoiseKeyB64: String,
        compiledRelays: [String] = PairingLinkParser.defaultPenRelays
    ) -> PenOpenSocketRequest {
        let resolved = resolvedRelays(
            relays: machine.relays,
            direct: machine.direct,
            compiledRelays: compiledRelays
        )
        return PenOpenSocketRequest(
            socketID: "pen-\(machine.environmentID)-\(generation)",
            generation: generation,
            nodeID: machine.nodeID,
            remoteNoisePubB64: machine.remoteNoisePubB64,
            localNoiseKeyB64: localNoiseKeyB64,
            localSignKeyB64: "",
            relays: resolved.relays,
            fallbackRelays: resolved.fallbackRelays,
            direct: machine.direct,
            service: "goat2",
            wsPath: "/ws",
            timeoutMs: 30_000
        )
    }
}

extension LiveGoatCoreClient {
    /// Admits or updates a Google/Cloud Account-approved host into `pairedMachines` without
    /// overwriting or disconnecting other paired machines. Fails closed on Keychain write failure,
    /// invalid phone identity, or cross-lineage/TOFU key mismatch.
    func admitCloudAccountMachine(
        environmentID: String,
        nodeID: String,
        displayName: String,
        remoteNoisePubB64: String,
        relays: [String],
        phoneKey: String,
        keyRef: String
    ) throws {
        guard keyRef.hasPrefix("goat.native.cloud.identity."),
              !environmentID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !nodeID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !remoteNoisePubB64.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid cloud machine identity.")
        }
        _ = try bridge.phoneIdentity(fromNoiseKeyB64: phoneKey)
        let trimmedName = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        func isAllowedCloudTransition(_ existing: PersistedPairedMachineRecord) -> Bool {
            guard existing.remoteNoisePubB64 == remoteNoisePubB64,
                  existing.nodeID == nodeID else {
                return false
            }
            // Allow same cloud session, cloud re-login (new `goat.native.cloud.identity.*` keyRef),
            // or QR-to-cloud transition (`phoneKeyRef == nil` or Expo-migrated QR key refs) when TOFU
            // server key & nodeID match identically (`P0-5`).
            if let existingKeyRef = existing.phoneKeyRef?.trimmingCharacters(in: .whitespacesAndNewlines),
               !existingKeyRef.isEmpty {
                return existingKeyRef.hasPrefix("goat.native.cloud.identity.")
                    || existingKeyRef == LegacyExpoSecureStoreKeys.phoneIdentityV1
                    || existingKeyRef.hasPrefix(LegacyExpoSecureStoreKeys.penKeyPrefix)
            }
            return true
        }
        // Verify TOFU pinning & collect any existing direct LAN/Tailscale endpoints before persisting the key.
        let (preservedDirect, preservedHostAddress, preservedRouteKindRaw) = try lock.withLock { () -> ([String], String?, String?) in
            var directEndpoints: [String] = []
            var hostAddr: String?
            var routeKind: String?
            if let existing = pairedMachines[environmentID] {
                guard isAllowedCloudTransition(existing) else {
                    throw GoatCoreError.rpcFailure(message: "Refused cloud host update with mismatched lineage or key.")
                }
                if !existing.direct.isEmpty {
                    directEndpoints = existing.direct
                    hostAddr = existing.hostAddress
                    routeKind = existing.routeKindRaw
                }
            }
            for existing in pairedMachines.values where existing.nodeID == nodeID && existing.environmentID != environmentID {
                guard isAllowedCloudTransition(existing) else {
                    throw GoatCoreError.rpcFailure(message: "Refused cloud host replacement with mismatched lineage or key.")
                }
                if directEndpoints.isEmpty && !existing.direct.isEmpty {
                    directEndpoints = existing.direct
                    hostAddr = existing.hostAddress
                    routeKind = existing.routeKindRaw
                }
            }
            return (directEndpoints, hostAddr, routeKind)
        }
        let record = PersistedPairedMachineRecord(
            environmentID: environmentID,
            nodeID: nodeID,
            displayName: trimmedName.isEmpty ? nodeID : trimmedName,
            remoteNoisePubB64: remoteNoisePubB64,
            relays: relays,
            direct: preservedDirect,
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
        let (rollback, evictedEnvIDs, evictedSockets) = try lock.withLock { () -> (RollbackState, [String], [String]) in
            if let existing = pairedMachines[environmentID] {
                guard isAllowedCloudTransition(existing) else {
                    throw GoatCoreError.rpcFailure(message: "Refused cloud host update with mismatched lineage or key.")
                }
            }
            let snapshot = RollbackState(
                pairedMachines: pairedMachines,
                machineOrder: machineOrder,
                activeMachineID: activeMachineID,
                connectionStatus: connectionStatusByEnv[environmentID]
            )
            var closedSockets: [String] = []
            let stale = pairedMachines.values
                .filter { $0.nodeID == nodeID && $0.environmentID != environmentID }
                .map(\.environmentID)
            for oldEnv in stale {
                guard let existing = pairedMachines[oldEnv],
                      isAllowedCloudTransition(existing) else {
                    throw GoatCoreError.rpcFailure(message: "Refused cloud host replacement with mismatched lineage or key.")
                }
            }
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
                if let oldActive = socketIDByEnv.removeValue(forKey: oldEnv) { closedSockets.append(oldActive) }
                if let oldPending = pendingSocketIDByEnv.removeValue(forKey: oldEnv) { closedSockets.append(oldPending) }
            }
            if pairedMachines[environmentID] != nil {
                if let oldActive = socketIDByEnv.removeValue(forKey: environmentID) { closedSockets.append(oldActive) }
                if let oldPending = pendingSocketIDByEnv.removeValue(forKey: environmentID) { closedSockets.append(oldPending) }
            }
            pairedMachines[environmentID] = record
            if !machineOrder.contains(environmentID) {
                machineOrder.append(environmentID)
            }
            if activeMachineID == nil {
                activeMachineID = environmentID
            }
            connectionStatusByEnv[environmentID] = .connecting
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: environmentID)
            reconnectAttemptByEnv.removeValue(forKey: environmentID)
            revokedEnvIDs.remove(environmentID)
            return (snapshot, stale, closedSockets)
        }
        do {
            try connectMachineSocket(record)
        } catch {
            lock.withLock {
                pairedMachines = rollback.pairedMachines
                machineOrder = rollback.machineOrder
                activeMachineID = rollback.activeMachineID
                if let prevStatus = rollback.connectionStatus {
                    connectionStatusByEnv[environmentID] = prevStatus
                } else {
                    connectionStatusByEnv.removeValue(forKey: environmentID)
                }
            }
            throw error
        }
        for oldSock in evictedSockets {
            bridge.closeManagedSocket(socketID: oldSock, reason: "replaced")
        }
        for oldEnv in evictedEnvIDs {
            frames.clearEnvironment(oldEnv)
        }
        persistMachinesSnapshot()
        if let active = lock.withLock({ activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } }) {
            machineStore.saveActiveMachineID(active)
        }
        notifyWorkspaceChanged()
    }

    func dependentFleetPeerLabels(forHubEnvironmentID hubEnvironmentID: String) -> [String] {
        let directNodeIDs = lock.withLock { () -> Set<String> in
            var ids = Set<String>()
            for (envID, rec) in pairedMachines where envID != hubEnvironmentID {
                ids.insert(envID)
                ids.insert(rec.nodeID)
            }
            return ids
        }
        return frames.catalog.dependentFleetPeerLabels(
            forTransport: hubEnvironmentID,
            excludingNodeIDs: directNodeIDs
        )
    }

    func directPairedMachinesSnapshot() -> [PenPairedMachine] {
        lock.withLock {
            machineOrder.compactMap { envID -> PenPairedMachine? in
                guard let rec = pairedMachines[envID] else { return nil }
                let label = frames.hostLabel(for: envID) ?? rec.displayName
                return PenPairedMachine(
                    nodeId: rec.environmentID,
                    label: label,
                    environmentId: rec.environmentID,
                    relayCount: max(1, rec.relays.count),
                    refused: revokedEnvIDs.contains(envID)
                )
            }
        }
    }
}
