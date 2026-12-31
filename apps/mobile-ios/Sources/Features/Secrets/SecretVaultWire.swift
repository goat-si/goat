import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// A reference to a 1Password item. It names a value and is not one.
enum OnePasswordReference {
    static func isValid(_ raw: String) -> Bool {
        #if canImport(GoatClientCore)
        return isOnePasswordReference(text: raw.trimmingCharacters(in: .whitespacesAndNewlines))
        #else
        return false
        #endif
    }

    /// Also a damaged one, which must not pass as a plain value.
    static func looksLikeOne(_ raw: String) -> Bool { raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().hasPrefix("op://") }
}

extension SecretVaultDetails {
    static let maxChoices = 20
    static let maxPreviewCharacters = 2_800_000

    /// Reads the vault fields of a `secret` object. Nil when the host sent none of them, as every host before SV-2 does.
    static func parse(_ object: [String: Any]?) -> SecretVaultDetails? {
        guard let object else { return nil }
        let kind = fieldKind(object["kind"] as? String ?? object["requestKind"] as? String)
        let keys = ["vaultChoices", "vaultSkip", "routeTrust", "previewImageDataUrl", "fileTtlSeconds", "filled", "phoneVaultCreate", "siteOrigin", "origin"]
        guard kind == .code || keys.contains(where: { object[$0] != nil && !(object[$0] is NSNull) }) else { return nil }
        let ttl = (object["fileTtlSeconds"] as? NSNumber)?.intValue
        let skip = (object["vaultSkip"] as? String).flatMap(SecretVaultSkipReason.init(rawValue:))
        return SecretVaultDetails(
            fieldKind: kind,
            // The host refuses saved items while the sandbox is off, even when a person picks one.
            choices: kind == .card || skip == .sandboxBypass ? [] : parseChoices(object["vaultChoices"]),
            skip: skip,
            route: parseRoute(object["routeTrust"]),
            previewImageDataURL: (object["previewImageDataUrl"] as? String).flatMap(acceptedPreview),
            fileTtlSeconds: ttl.flatMap { $0 > 0 ? $0 : nil },
            filled: isTrue(object["filled"]),
            allowsPhoneVaultSave: kind == .value && isTrue(object["phoneVaultCreate"]),
            origins: Set([object["siteOrigin"], object["origin"]].compactMap { canonicalOrigin($0 as? String) })
        )
    }

    /// Scheme, host and port in one spelling, so that only a real difference counts as one.
    static func canonicalOrigin(_ raw: String?) -> String? {
        let text = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !text.isEmpty else { return nil }
        guard let parts = URLComponents(string: text), let scheme = parts.scheme?.lowercased(), let host = parts.encodedHost?.lowercased(),
              !host.isEmpty, parts.user == nil else { return text }
        let isDefaultPort = parts.port == nil || (scheme == "https" && parts.port == 443) || (scheme == "http" && parts.port == 80)
        return "\(scheme)://\(host)" + (isDefaultPort ? "" : ":\(parts.port ?? 0)")
    }

    static func fieldKind(_ raw: String?) -> SecretFieldKind {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "login": .login
        case "code": .code
        case "card": .card
        default: .value
        }
    }

    /// A JSON `true`, never a number.
    private static func isTrue(_ value: Any?) -> Bool {
        guard let number = value as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() else { return false }
        return number.boolValue
    }

    /// An absent route is an older host. A present one that cannot be read is unverified.
    private static func parseRoute(_ value: Any?) -> SecretRouteTrust? {
        guard let value, !(value is NSNull) else { return nil }
        guard let object = value as? [String: Any] else { return SecretRouteTrust(tier: .unverified) }
        let lock: Bool? = object["penLockEnabled"].flatMap { $0 is NSNull ? nil : isTrue($0) }
        return SecretRouteTrust(
            tier: .resolve(kind: object["kind"] as? String, penLockRequired: isTrue(object["penLockRequired"]), penLockEnabled: lock),
            targetMachine: label(object["targetMachine"]),
            hubName: label(object["hubName"]),
            pqNegotiated: isTrue(object["pqNegotiated"])
        )
    }

    private static func parseChoices(_ value: Any?) -> [VaultChoiceItem] {
        var seen: Set<String> = []
        return ((value as? [Any]) ?? []).prefix(maxChoices).compactMap { entry in
            guard let object = entry as? [String: Any],
                  let id = object["id"] as? String, isReference(id),
                  let name = label(object["name"]) else { return nil }
            // Only a missing one means the vault of the machine.
            let provider: String
            switch object["provider"] {
            case nil, is NSNull: provider = VaultChoiceItem.localVault
            case let named as String: provider = named
            default: return nil
            }
            guard isProviderSlug(provider), seen.insert("\(provider)\n\(id)").inserted else { return nil }
            return VaultChoiceItem(
                id: id, name: name, origin: label(object["origin"]), username: label(object["username"]), provider: provider
            )
        }
    }

    /// The host's `SecretReference` checks (crates/goat2-contracts/src/secret.rs).
    static func isReference(_ value: String) -> Bool {
        value == value.trimmingCharacters(in: .whitespacesAndNewlines) && (1...1024).contains(value.utf16.count)
            && !value.contains(where: \.isNewline)
    }

    static func isProviderSlug(_ value: String) -> Bool {
        guard (1...64).contains(value.utf8.count), let first = value.utf8.first else { return false }
        func alphanumeric(_ byte: UInt8) -> Bool {
            (48...57).contains(byte) || (65...90).contains(byte) || (97...122).contains(byte)
        }
        return alphanumeric(first) && value.utf8.allSatisfy { alphanumeric($0) || $0 == 95 || $0 == 45 }
    }

    /// One line of display text without control or direction characters, which could make one site read like another.
    private static func label(_ value: Any?) -> String? {
        guard let raw = value as? String else { return nil }
        let clean = raw.unicodeScalars.filter { scalar in
            ![.control, .format, .lineSeparator, .paragraphSeparator].contains(scalar.properties.generalCategory)
        }
        let text = String(String.UnicodeScalarView(clean)).trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? nil : String(text.prefix(256))
    }

    private static func acceptedPreview(_ url: String) -> String? {
        let types = ["data:image/png;base64,", "data:image/jpeg;base64,", "data:image/webp;base64,"]
        return url.utf8.count <= maxPreviewCharacters && types.contains(where: url.hasPrefix) ? url : nil
    }

    /// The picture's bytes, decoded when the sheet draws it.
    var previewImageData: Data? {
        guard let url = previewImageDataURL, let comma = url.firstIndex(of: ",") else { return nil }
        return Data(base64Encoded: String(url[url.index(after: comma)...]))
    }
}
