import Foundation
import XCTest
@testable import GoatMobileiOSCore

enum LiveTestFixtures {
    static func makePairedBootstrap(
        directoryPrefix: String,
        environmentID: String,
        nodeID: String,
        displayName: String,
        directLANAddress: String? = nil
    ) throws -> (bootstrap: GoatAppBootstrap, bridge: FakeNativeClientBridge, tempDir: URL) {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("\(directoryPrefix)-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)

        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests",
            displayName: "GOAT Tests",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests",
            appGroupIdentifier: "group.si.goat.tests",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        let phoneIdentity = try bridge.newPhoneIdentity()
        let keyRef = "goat.native.phone.identity.\(environmentID)"
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: keyRef,
            valueData: Data(phoneIdentity.noiseKeyB64.utf8),
            accessGroup: identity.keychainAccessGroup,
            accessibility: .whenUnlockedThisDeviceOnly
        ))
        let relay = "https://relay.goat.test"
        let route: ConnectionRouteKind = directLANAddress == nil ? .penRelay : .directLAN
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: environmentID,
                nodeID: nodeID,
                displayName: displayName,
                remoteNoisePubB64: "remote-pub-b64",
                relays: [relay],
                direct: directLANAddress.map { [$0] } ?? [],
                hostAddress: directLANAddress ?? relay,
                routeKindRaw: route.rawValue,
                phoneKeyRef: keyRef
            ),
        ])

        let protectedData = MutableProtectedDataProvider(initial: true)
        let gate = ProtectedDataGate(provider: protectedData)
        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: keychain,
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in bridge }
        )
        return (bootstrap, bridge, tempDir)
    }

    static func buildSamplePenQrV2Base64URL(
        nodeByte: UInt8,
        pubByte: UInt8,
        relay: String = "wss://158-180-76-7.sslip.io",
        directIPv4: [UInt8] = [100, 64, 1, 9],
        directPort: UInt16 = 47021,
        expiresAt: UInt32 = UInt32(Date().timeIntervalSince1970) + 600,
        includeDirect: Bool = true
    ) -> String {
        var bytes: [UInt8] = [2] // v2
        bytes.append(contentsOf: Array(repeating: nodeByte, count: 16))
        bytes.append(contentsOf: Array(repeating: pubByte, count: 32))
        bytes.append(contentsOf: Array(repeating: 0x33, count: 32))
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relayASCII = Array(relay.utf8)
        bytes.append(1)
        bytes.append(UInt8(relayASCII.count))
        bytes.append(contentsOf: relayASCII)
        if includeDirect {
            bytes.append(1)
            bytes.append(4)
            bytes.append(contentsOf: directIPv4)
            bytes.append(UInt8((directPort >> 8) & 0xFF))
            bytes.append(UInt8(directPort & 0xFF))
        } else {
            bytes.append(0)
        }
        return Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }
}


extension LiveTestFixtures {
    @discardableResult
    static func pairHost(
        client: LiveGoatCoreClient,
        bridge: FakeNativeClientBridge,
        environmentID: String,
        label: String,
        seedByte: UInt8,
        scopes: [String]? = ["orchestration:read", "orchestration:operate", "settings:write", "filesystem:read"],
        capabilities: [String] = ["host_memory", "bot_chat_tabs/1", "artifacts/1", "mobile_routine_crud/1"]
    ) async throws -> String {
        let b64url = buildSamplePenQrV2Base64URL(
            nodeByte: seedByte, pubByte: seedByte &+ 1, expiresAt: 1_900_000_000, includeDirect: false
        )
        bridge.pairHttpResponder = { method, path, _ in
            if method == "POST", path == "/api/pen/pair" {
                return PenPairingHttpResponse(status: 202, bodyText: #"{"status":"pending"}"#)
            }
            let bodyObj: [String: Any] = [
                "environmentId": environmentID,
                "label": label,
                "relays": ["wss://158-180-76-7.sslip.io"],
            ]
            return PenPairingHttpResponse(status: 200, bodyText: LiveGoatCoreClientProjections.encodeJSON(bodyObj))
        }
        _ = try await client.pairMachine(input: .pairingURI("goat2://pair?pen=\(b64url)"))
        await client.waitForDrainIdle()
        let req = try XCTUnwrap(bridge.openedSockets.last(where: { $0.socketID.contains(environmentID) }))
        var helloObj: [String: Any] = [
            "type": "phone_hello",
            "environmentId": environmentID,
            "label": label,
            "trustLevel": "owner",
            "capabilities": capabilities,
        ]
        if let scopes { helloObj["scopes"] = scopes }
        bridge.emitInboundFrame(
            environmentID: environmentID,
            socketID: req.socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(helloObj)
        )
        await client.waitForDrainIdle()
        return req.socketID
    }
}
