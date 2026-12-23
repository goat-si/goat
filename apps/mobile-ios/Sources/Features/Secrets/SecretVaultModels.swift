import Foundation

/// How a secret typed on this phone reaches the machine that uses it. One tier per badge.
public enum SecretRouteTrustTier: String, Sendable, Hashable, Codable, CaseIterable {
    case local
    case directEncrypted
    case penRelaySealed
    case hubForwardedSealed
    case hubWebRelayed
    case directUnpinnedSas
    case unverified

    public enum Tone: Sendable, Equatable { case neutral, warning, danger }

    public var tone: Tone {
        switch self {
        case .local, .directEncrypted, .penRelaySealed, .hubForwardedSealed: .neutral
        case .hubWebRelayed, .directUnpinnedSas: .warning
        case .unverified: .danger
        }
    }

    /// Fails closed: an unknown kind, or a sealed route whose mesh lock is not confirmed on, counts as unverified.
    public static func resolve(kind: String?, penLockRequired: Bool, penLockEnabled: Bool?) -> Self {
        if penLockRequired, penLockEnabled != true { return .unverified }
        switch kind {
        case "local": return .local
        case "direct_encrypted": return .directEncrypted
        case "pen_relay_sealed": return penLockEnabled == true ? .penRelaySealed : .unverified
        case "hub_forwarded_sealed": return penLockEnabled == true ? .hubForwardedSealed : .unverified
        case "hub_web_relayed": return .hubWebRelayed
        case "direct_unpinned_sas": return .directUnpinnedSas
        default: return .unverified
        }
    }
}

/// The host's report of the route. A request without one comes from an older host.
public struct SecretRouteTrust: Sendable, Hashable, Codable {
    public let tier: SecretRouteTrustTier
    public let targetMachine: String?
    public let hubName: String?
    public let pqNegotiated: Bool

    public init(tier: SecretRouteTrustTier, targetMachine: String? = nil, hubName: String? = nil, pqNegotiated: Bool = false) {
        self.tier = tier
        self.targetMachine = targetMachine
        self.hubName = hubName
        self.pqNegotiated = pqNegotiated
    }
}

/// A saved item the host offers for this request. Metadata only.
public struct VaultChoiceItem: Identifiable, Sendable, Hashable, Codable {
    public static let localVault = "local_vault"

    public let id: String
    public let name: String
    public let origin: String?
    public let username: String?
    public let provider: String

    public init(id: String, name: String, origin: String? = nil, username: String? = nil, provider: String = Self.localVault) {
        self.id = id
        self.name = name
        self.origin = origin
        self.username = username
        self.provider = provider
    }
}

/// Why the host did not fill the field from a vault by itself.
public enum SecretVaultSkipReason: String, Sendable, Hashable, Codable, CaseIterable {
    case idpBlocked = "idp_blocked"
    case originMismatch = "origin_mismatch"
    case insecureOrigin = "insecure_origin"
    case accountChoice = "account_choice"
    case vaultLocked = "vault_locked"
    case otherMachine = "other_machine"
    case sandboxBypass = "sandbox_bypass"
    case noSecret = "no_secret"
    case fieldKind = "field_kind"
    case agentScript = "agent_script"
}

/// What the request asks for. `InboxSecretRequestKind` folds a one-time code into `value`.
public enum SecretFieldKind: String, Sendable, Hashable, Codable, CaseIterable {
    case value, login, code, card
}

/// The vault fields of a secret request. Every field is optional on the wire.
public struct SecretVaultDetails: Sendable, Hashable, Codable {
    public let fieldKind: SecretFieldKind
    public let choices: [VaultChoiceItem]
    public let skip: SecretVaultSkipReason?
    /// Nil when the host reported nothing.
    public let route: SecretRouteTrust?
    public let previewImageDataURL: String?
    public let fileTtlSeconds: Int?
    /// True only when the host confirmed that the value was entered.
    public let filled: Bool
    public let allowsPhoneVaultSave: Bool
    /// Every site address the host named for this request. More than one means they disagree.
    public let origins: Set<String>

    public init(
        fieldKind: SecretFieldKind = .value, choices: [VaultChoiceItem] = [], skip: SecretVaultSkipReason? = nil,
        route: SecretRouteTrust? = nil, previewImageDataURL: String? = nil, fileTtlSeconds: Int? = nil,
        filled: Bool = false, allowsPhoneVaultSave: Bool = false, origins: Set<String> = []
    ) {
        self.fieldKind = fieldKind
        self.choices = choices
        self.skip = skip
        self.route = route
        self.previewImageDataURL = previewImageDataURL
        self.fileTtlSeconds = fileTtlSeconds
        self.filled = filled
        self.allowsPhoneVaultSave = allowsPhoneVaultSave
        self.origins = origins
    }

    /// An older host reports no route, and its request stays usable.
    public var locksInput: Bool {
        switch route?.tier {
        case .unverified, .directUnpinnedSas: true
        default: false
        }
    }

    /// A page update of the same request can carry less than the opening entry did.
    func merged(over older: SecretVaultDetails?) -> SecretVaultDetails {
        guard let older else { return self }
        let skip = skip ?? older.skip
        return SecretVaultDetails(
            // A request keeps its kind. An update without one reads as a plain value.
            fieldKind: fieldKind == .value ? older.fieldKind : fieldKind,
            choices: skip == .sandboxBypass ? [] : choices.isEmpty ? older.choices : choices, skip: skip,
            route: route ?? older.route, previewImageDataURL: previewImageDataURL ?? older.previewImageDataURL,
            fileTtlSeconds: fileTtlSeconds ?? older.fileTtlSeconds, filled: filled || older.filled,
            allowsPhoneVaultSave: allowsPhoneVaultSave, origins: origins.union(older.origins)
        )
    }
}

/// What a finished request may claim. "Entered" needs the host's confirmation.
public enum SecretReceiptKind: Sendable, Equatable {
    /// `isProtected` only when the connection was reported as one nobody in between can read.
    case delivered(machine: String, origin: String?, isProtected: Bool = false)
    case entered(origin: String)
    case vaultItemUsed(name: String, machine: String)
    case fileReadable(ttlSeconds: Int?)
    case skipped(label: String)
}

/// One lock chip above the composer. It never holds the value.
public struct PendingComposerSecretChip: Identifiable, Sendable, Hashable {
    public enum Source: Sendable, Hashable {
        /// Kept in memory by `PendingComposerSecretsStore`.
        case value
        /// A 1Password reference, which is not a secret.
        case reference(String)
    }

    public let id: UUID
    public let name: String
    public let source: Source

    public init(id: UUID = UUID(), name: String, source: Source) {
        self.id = id
        self.name = name
        self.source = source
    }

    /// What the message carries for this chip.
    var messageToken: String {
        switch source {
        case .value: "[secret:\(name)]"
        case .reference(let reference): reference
        }
    }
}

/// Fields 1 to 15 of the sealed envelope draft. Sealing happens in the shared Rust code once the host accepts envelopes.
struct SealedSecretEnvelopePayload: Sendable {
    let fields: [Data?]

    init?(fields: [Data?]) {
        guard fields.count == 15 else { return nil }
        self.fields = fields
    }
}

/// The six digit check of a machine that was reached without a pinned key.
enum DirectSasVerificationState: Sendable, Equatable {
    /// This phone has no key material to derive a code from, so there is nothing to compare.
    case unavailable
    case pending(code: String)
    case confirmed
    case mismatch

    init(code: String?) {
        let digits = code?.filter { $0.isASCII && $0.isNumber } ?? ""
        self = digits.count == 6 ? .pending(code: digits) : .unavailable
    }

    var allowsInput: Bool { self == .confirmed }
}
