import Foundation
import CryptoKit

// apps/mobile/src/testing/memoryNativeHarness.tsx:680-687 and SettingsMemoryRouteScreen.test.tsx:840-875.
final class PreviewLegacyMemoryHubBacking: @unchecked Sendable {
    private struct State {
        var settings: GoatCoreLegacyMemoryHubSettings
        var version: Int
        var members: [GoatCoreLegacyMemoryHubMember]
        var view: GoatCoreLegacyMemoryHubSettingsView { .init(settings: settings, version: version, members: members) }
    }
    private struct Receipt {
        let requestDigest: String
        var result: GoatCoreLegacyMemoryHubUpdateResult
        var superseded: Bool = false
    }
    private struct Provision {
        let target: String
        let credentialVersion: Int
        var credential: String?
    }
    private let lock = NSLock()
    private let hub = "synthetic-selected-tunnel"
    private let device = "synthetic-device"
    private let space = "00000000-0000-4000-8000-000000000001"
    private var states: [String: State] = [
        "synthetic-selected-tunnel": .init(settings: .hub(memorySpaceId: "00000000-0000-4000-8000-000000000001"), version: 1, members: []),
        "synthetic-device": .init(settings: .disabled, version: 1, members: [])
    ]
    private var receipts: [String: Receipt] = [:]
    private var provisions: [String: Provision] = [:]
    private var installed: [String: String] = [:]
    private func key(_ environmentID: String, _ requestID: String) -> String { "\(environmentID):\(requestID)" }
    private func failure(_ code: GoatCoreLegacyMemoryError.Code) -> GoatCoreLegacyMemoryError { .init(tag: .hub, code: code) }
    private func requestDigest(_ input: GoatCoreLegacyMemoryHubUpdateInput) throws -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let bytes = try encoder.encode(input)
        return SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
    }
    private func retirePendingCredentials(for target: String) {
        let affected = provisions.compactMap { id, provision in
            provision.target == target && provision.credential != nil ? id : nil
        }
        for id in affected {
            provisions[id]?.credential = nil
            let receiptKey = key(hub, id)
            if var receipt = receipts[receiptKey] {
                receipt.result = .init(view: receipt.result.view, credential: nil)
                receipt.superseded = true
                receipts[receiptKey] = receipt
            }
        }
    }
    func get(environmentID: String) throws -> GoatCoreLegacyMemoryHubSettingsView {
        try lock.withLock {
            guard let state = states[environmentID] else { throw failure(.unavailable) }
            return state.view
        }
    }
    func memoryStatus(environmentID: String) throws -> (state: String, space: String?, retained: String?) {
        let settings = try get(environmentID: environmentID).settings
        switch settings {
        case .disabled: return ("disabled", nil, environmentID == hub ? space : nil)
        case .hub(let id): return (id == nil ? "bootstrapping" : "online", id, nil)
        case .member(_, _, _, let id): return (id == nil ? "bootstrapping" : "offline", id, nil)
        }
    }
    func memoryEnabled(environmentID: String) throws -> Bool {
        try memoryStatus(environmentID: environmentID).state == "online"
    }
    func update(environmentID: String, input: GoatCoreLegacyMemoryHubUpdateInput) throws -> GoatCoreLegacyMemoryHubUpdateResult {
        try lock.withLock {
            guard input.valid else { throw failure(.invalidOutput) }
            guard var state = states[environmentID] else { throw failure(.unavailable) }
            let digest = try requestDigest(input)
            let requestKey = key(environmentID, input.requestId)
            if let receipt = receipts[requestKey] {
                guard receipt.requestDigest == digest else { throw failure(.operationIdReused) }
                guard !receipt.superseded else { throw failure(.identityMismatch) }
                let saved = receipt.result.view
                let roster: [GoatCoreLegacyMemoryHubMember]
                if case .hub(let savedSpace?) = saved.settings, case .hub(let currentSpace?) = state.settings, savedSpace == currentSpace {
                    roster = state.members
                } else { roster = [] }
                return .init(view: .init(settings: saved.settings, version: saved.version, members: roster), credential: receipt.result.credential)
            }
            guard state.version == input.expectedVersion else { throw failure(.revisionChanged) }
            var credential: GoatCoreLegacyMemoryHubCredential?
            switch input.action {
            case .configure(let settings):
                switch settings {
                case .disabled:
                    let previousMembers = state.members
                    state.settings = .disabled; state.members = []
                    if environmentID == hub {
                        for member in previousMembers { retirePendingCredentials(for: member.environmentId) }
                        provisions.removeAll()
                    } else { installed.removeValue(forKey: environmentID) }
                case .hub(let requestedSpace):
                    guard environmentID == hub, requestedSpace == nil || requestedSpace == space else { throw failure(.spaceMismatch) }
                    state.settings = .hub(memorySpaceId: space)
                case .member:
                    throw failure(.bootstrapRequired)
                }
            case .provisionMember(let target), .rotateMemberCredential(let target):
                guard environmentID == hub, state.settings == .hub(memorySpaceId: space) else { throw failure(.hubDisabled) }
                guard target == device else { throw failure(.notFound) }
                let existing = state.members.first { $0.environmentId == target }
                if case .provisionMember = input.action, existing != nil { throw failure(.operationIdReused) }
                if case .rotateMemberCredential = input.action, existing == nil { throw failure(.notFound) }
                if existing != nil { retirePendingCredentials(for: target) }
                let version = (existing?.credentialVersion ?? 0) + 1
                let symbol = version.isMultiple(of: 2) ? "b" : "a"
                let value = String(repeating: symbol, count: 43)
                state.members.removeAll { $0.environmentId == target }
                state.members.append(.init(environmentId: target, credentialVersion: version, status: .pendingAck, joinedAt: nil))
                credential = .init(requestId: input.requestId, environmentId: target, memorySpaceId: space, credentialVersion: version, credential: value)
                provisions[input.requestId] = .init(target: target, credentialVersion: version, credential: value)
            case .revokeMember(let target):
                guard environmentID == hub, state.settings == .hub(memorySpaceId: space) else { throw failure(.hubDisabled) }
                guard state.members.contains(where: { $0.environmentId == target }) else { throw failure(.notFound) }
                retirePendingCredentials(for: target)
                state.members.removeAll { $0.environmentId == target }
            case .installCredential(let hubID, let endpoint, let memorySpaceID, let secret):
                state.settings = .member(hubEnvironmentId: hubID, endpoint: endpoint,
                    secretName: "memory-hub-installed-\(input.requestId)", memorySpaceId: memorySpaceID)
                state.members = []
                installed[environmentID] = secret
            case .acknowledgeCredential(let credentialRequestID):
                guard environmentID == hub, var provision = provisions[credentialRequestID], provision.credential != nil,
                      let index = state.members.firstIndex(where: { $0.environmentId == provision.target && $0.credentialVersion == provision.credentialVersion }) else {
                    throw failure(.notFound)
                }
                state.members[index] = .init(environmentId: provision.target, credentialVersion: provision.credentialVersion, status: .active, joinedAt: 0)
                provision.credential = nil; provisions[credentialRequestID] = provision
                let priorKey = key(environmentID, credentialRequestID)
                if var prior = receipts[priorKey] { prior.result = .init(view: prior.result.view, credential: nil); receipts[priorKey] = prior }
            }
            state.version += 1
            guard state.view.valid else { throw failure(.invalidOutput) }
            states[environmentID] = state
            let result = GoatCoreLegacyMemoryHubUpdateResult(view: state.view, credential: credential)
            receipts[requestKey] = .init(requestDigest: digest, result: result)
            return result
        }
    }
}
