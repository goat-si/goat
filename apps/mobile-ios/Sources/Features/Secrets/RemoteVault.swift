import Foundation

/// A Vault item on another machine that fits a pending request. A name and a place, never a value.
struct RemoteVaultItem: Sendable, Equatable, Identifiable {
    let id: String
    let label: String
    let origin: String
    let hostID: String
    let hostName: String

    private static let fields: Set<String> = [
        "itemId", "label", "canonicalOrigin", "kind", "hostId", "hostName", "updatedAt", "allowCrossMachineAutoTransfer",
    ]

    /// The items for exactly this site. One that carries anything else is dropped.
    static func parse(_ root: [String: Any]?, origin: String) -> [RemoteVaultItem] {
        let reply = (root?["remoteVault"] ?? (root?["value"] as? [String: Any])?["remoteVault"]) as? [String: Any]
        let items = reply?["items"] as? [[String: Any]] ?? []
        return items.prefix(16).compactMap { item in
            func text(_ key: String) -> String? {
                (item[key] as? String).flatMap { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : $0 }
            }
            guard fields.isSuperset(of: item.keys), item["kind"] as? String == "secret", text("canonicalOrigin") == origin,
                  let id = text("itemId"), let label = text("label"), let hostID = text("hostId"), let hostName = text("hostName")
            else { return nil }
            return RemoteVaultItem(id: id, label: label, origin: origin, hostID: hostID, hostName: hostName)
        }
    }

    /// A code changes every time, a card is never in the Vault, and a file has no site to match.
    static func mayHelp(kind: SecretFieldKind, delivery: String?, origin: String?) -> Bool {
        (kind == .value || kind == .login) && delivery?.lowercased() != "file" && origin != nil
    }

    /// An item is one value without a user name, so it would fill only half of a login.
    static func maySend(kind: SecretFieldKind) -> Bool { kind == .value }
}

enum RemoteVaultAction: Sendable, Equatable {
    case runThere(RemoteVaultItem)
    case sendOnce(RemoteVaultItem)

    var item: RemoteVaultItem {
        switch self {
        case .runThere(let item), .sendOnce(let item): item
        }
    }

    var payload: [String: Any] {
        let host: [String: Any] = ["nodeId": item.hostID, "name": item.hostName]
        return switch self {
        case .runThere: ["type": "run_there", "vaultHost": host, "itemId": item.id]
        case .sendOnce: ["type": "transfer_once", "vaultHost": host, "itemId": item.id, "canonicalOrigin": item.origin]
        }
    }
}

/// Why it did not happen. Only unknown leaves open whether the item was sent.
enum RemoteVaultFailure: Sendable, Equatable {
    case approveThere, itemChanged, requestClosed, outdated, unknown, failed

    init(_ error: any Error) {
        self = switch (error as? LiveStructuredRPCError)?.reason {
        case "approve_on_vault_host": .approveThere
        case "vault_item_changed", "vault_item_unusable": .itemChanged
        case "secret_request_changed", "secret_request_not_open", "secret_request_closed", "already_answered": .requestClosed
        case "remote_outdated": .outdated
        case nil, "unknown_outcome": .unknown
        default: .failed
        }
    }
}

protocol RemoteVaultClient: Sendable {
    /// Empty when no machine has one, and when the host is too old to ask.
    func locateRemoteVaultItems(threadID: String, requestID: String, origin: String) async throws -> [RemoteVaultItem]
    func useRemoteVault(threadID: String, requestID: String, action: RemoteVaultAction) async throws
}

/// Which hosts take remote_vault, from their host_status.
final class RemoteVaultHosts: @unchecked Sendable {
    static let shared = RemoteVaultHosts()
    private let lock = NSLock()
    private var supported: Set<String> = []

    func record(_ root: [String: Any], environmentID: String) {
        guard root["type"] as? String == "host_status" else { return }
        let takesIt = root["remoteVault"] as? Bool == true
        lock.withLock { _ = takesIt ? supported.insert(environmentID).inserted : supported.remove(environmentID) != nil }
    }

    func supports(_ environmentID: String) -> Bool { lock.withLock { supported.contains(environmentID) } }
}

extension SecretVaultL10n {
    static func remoteVaultSaved(host: String, machine: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("이 항목은 \(host)에 저장돼 있어요. 지금 작업은 \(machine)에서 하고 있어요.",
             "Saved on \(host). This task is running on \(machine).", locale)
    }

    static func remoteVaultDone(_ action: RemoteVaultAction, machine: String, locale: Locale = GoatL10n.activeLocale) -> String {
        let host = action.item.hostName
        return switch action {
        case .runThere: pick("이 단계를 \(host)에서 실행하라고 에이전트에게 알렸어요.", "The agent was told to run this step on \(host).", locale)
        case .sendOnce: pick("\(host)에서 한 번 보냈어요. \(machine)에는 저장하지 않아요.", "Sent once from \(host). \(machine) does not save it.", locale)
        }
    }

    static func remoteVault(_ failure: RemoteVaultFailure, host: String, machine: String, locale: Locale = GoatL10n.activeLocale) -> String {
        switch failure {
        case .approveThere:
            pick("\(host)의 GOAT 창이나 \(host)에 연결된 휴대폰에서 이 요청을 열고 전달해 주세요.",
                 "Open this request in the GOAT window on \(host), or on a phone paired with \(host), and send it from there.", locale)
        case .itemChanged:
            pick("\(host)에 이 항목이 없거나 여기서 쓸 수 없어요. 아무것도 보내지 않았어요.",
                 "\(host) no longer has this item, or it cannot be used here. Nothing was sent.", locale)
        case .requestClosed:
            pick("요청이 바뀌었거나 이미 끝났어요.",
                 "This request changed or is already closed.", locale)
        case .outdated:
            pick("\(host)와 \(machine)의 GOAT를 업데이트하면 쓸 수 있어요.", "Update GOAT on \(host) and \(machine) to use this.", locale)
        case .unknown:
            pick("이미 보냈을 수도 있어요. 다시 누르기 전에 작업을 확인해 주세요.",
                 "It may have been sent. Check the task before you try again.", locale)
        case .failed:
            pick("처리하지 못했고, 아무것도 보내지 않았어요. 다시 시도해 주세요.",
                 "That did not work, and nothing was sent. Try again.", locale)
        }
    }
}
