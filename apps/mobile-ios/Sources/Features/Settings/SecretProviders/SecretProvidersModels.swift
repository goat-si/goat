import Foundation

/// A 1Password account of one machine, as its settings hold it. It is a name for the 1Password app, never a credential.
struct OnePasswordAccount: Identifiable, Sendable, Equatable {
    /// References carry it as their provider.
    var id: String
    var label: String?
    /// Sign-in address or account id.
    var account: String
    /// For references that name only an item and a field.
    var vault: String?

    var title: String { label ?? id }
}

/// A place that reads from an account. It never names the item.
struct OnePasswordUse: Sendable, Equatable, Hashable {
    enum Kind: Sendable, Equatable, Hashable { case project, mcpServer, other }
    let kind: Kind
    let name: String
}

enum OnePasswordTestResult: Sendable, Equatable, CaseIterable {
    case ok, cliMissing, signedOut, vaultNotFound, timedOut, busy, failed
}

enum SecretProvidersCall: Sendable, Equatable {
    case list
    case set(OnePasswordAccount, revision: String)
    case remove(id: String, revision: String, inUseConfirmed: Bool)
    case test(id: String)
    case whereUsed(id: String)
}

struct SecretProvidersReply: Sendable, Equatable {
    let revision: String
    let accounts: [OnePasswordAccount]
    var uses: [OnePasswordUse]?
    var test: OnePasswordTestResult?
}

enum SecretProvidersProblem: Error, Sendable, Equatable {
    case offline, notSupported, notAllowed
    /// Someone else changed the accounts since they were read.
    case changed
    case nameTaken, damagedFile
    case invalidID, invalidLabel, invalidAccount, invalidVault
    case failed
}

/// Whose accounts are meant.
enum SecretProvidersPlace: Sendable, Equatable {
    case machine(String)
    /// The machine of a thread, also behind a hub.
    case thread(String)
}

protocol SecretProvidersClient: Sendable {
    func canLoadSecretProviders(at place: SecretProvidersPlace) -> Bool
    func secretProviders(_ call: SecretProvidersCall, at place: SecretProvidersPlace) async throws -> SecretProvidersReply
}

extension SecretProvidersCall {
    var wire: [String: Any] {
        switch self {
        case .list: ["op": "list"]
        case .set(let account, let revision):
            ["op": "set", "revision": revision, "account": [
                "id": account.id, "label": account.label, "account": account.account, "vault": account.vault,
            ].compactMapValues { $0 }]
        case .remove(let id, let revision, let confirmed): ["op": "remove", "id": id, "revision": revision, "inUseConfirmed": confirmed]
        case .test(let id): ["op": "test", "id": id]
        case .whereUsed(let id): ["op": "where_used", "id": id]
        }
    }

    /// A test waits for a person at the computer.
    var timeoutMs: UInt64 {
        if case .test = self { return 60_000 }
        return 15_000
    }
}

extension SecretProvidersReply {
    static func parse(_ raw: String?) -> SecretProvidersReply? {
        guard let root = raw.flatMap(LiveGoatCoreClientProjections.parseJSONObject),
              let reply = ((root["value"] as? [String: Any]) ?? root)["secretProviders"] as? [String: Any],
              let revision = reply["revision"] as? String, let accounts = reply["accounts"] as? [[String: Any]] else { return nil }
        return SecretProvidersReply(
            revision: revision,
            accounts: accounts.compactMap { entry in
                guard let id = entry["id"] as? String, SecretVaultDetails.isProviderSlug(id), let account = entry["account"] as? String else { return nil }
                return OnePasswordAccount(id: id, label: entry["label"] as? String, account: account, vault: entry["vault"] as? String)
            },
            uses: (reply["uses"] as? [[String: Any]])?.compactMap { use in
                (use["name"] as? String).map { OnePasswordUse(kind: OnePasswordUse.Kind(wire: use["kind"] as? String), name: $0) }
            },
            test: (reply["test"] as? String).map(OnePasswordTestResult.init(wire:))
        )
    }
}

extension OnePasswordUse.Kind {
    init(wire: String?) {
        self = switch wire {
        case "project": .project
        case "mcp_server": .mcpServer
        default: .other
        }
    }
}

extension OnePasswordTestResult {
    init(wire: String) {
        self = switch wire {
        case "ok": .ok
        case "cli_missing": .cliMissing
        case "signed_out": .signedOut
        case "vault_not_found": .vaultNotFound
        case "timed_out": .timedOut
        case "busy": .busy
        default: .failed
        }
    }
}

extension SecretProvidersProblem {
    init(_ error: any Error) {
        if let problem = error as? SecretProvidersProblem {
            self = problem
            return
        }
        if case GoatCoreError.environmentOffline? = error as? GoatCoreError {
            self = .offline
            return
        }
        self = switch (error as? LiveStructuredRPCError)?.reason {
        case "accounts_changed", "account_not_found": .changed
        case "name_taken": .nameTaken
        case "accounts_damaged": .damagedFile
        case "invalid_id": .invalidID
        case "invalid_label": .invalidLabel
        case "invalid_account": .invalidAccount
        case "invalid_vault": .invalidVault
        case "not_allowed": .notAllowed
        case "remote_outdated", "not_available": .notSupported
        default: .failed
        }
    }
}
