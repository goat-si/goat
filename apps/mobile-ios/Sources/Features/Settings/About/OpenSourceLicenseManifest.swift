import Foundation

public struct OpenSourceLicenseManifestError: Error, Equatable {
    public var message: String
    public init(_ message: String) { self.message = message }
}

/// One third-party notice (packages/goat2-client thirdPartyLicenses.ts).
public struct OpenSourceLicenseEntry: Equatable, Sendable, Identifiable {
    public enum Kind: String, Equatable, Sendable { case custom, package }

    public var bundles: [String]
    public var kind: Kind
    public var license: String
    public var name: String
    public var noticeText: String
    public var sourceURL: String?
    public var version: String?

    public var id: String { key }
    public var key: String { OpenSourceLicenseManifest.entryKey(kind: kind, name: name, version: version) }

    public init(bundles: [String], kind: Kind, license: String, name: String, noticeText: String, sourceURL: String?, version: String?) {
        self.bundles = bundles
        self.kind = kind
        self.license = license
        self.name = name
        self.noticeText = noticeText
        self.sourceURL = sourceURL
        self.version = version
    }
}

public struct OpenSourceLicenseManifest: Equatable, Sendable {
    public var entries: [OpenSourceLicenseEntry]

    public init(entries: [OpenSourceLicenseEntry]) { self.entries = entries }

    public static func decode(_ data: Data) throws -> OpenSourceLicenseManifest {
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              (root["schemaVersion"] as? Int) == 1 || (root["schemaVersion"] as? NSNumber)?.intValue == 1,
              let rawEntries = root["entries"] as? [Any] else {
            throw OpenSourceLicenseManifestError("The open-source license manifest has an unsupported format.")
        }
        var entries: [OpenSourceLicenseEntry] = []
        var seen = Set<String>()
        for (index, raw) in rawEntries.enumerated() {
            let entry = try decodeEntry(raw, index: index)
            if seen.contains(entry.key) {
                throw OpenSourceLicenseManifestError("The open-source license manifest contains a duplicate entry: \(entry.key)")
            }
            seen.insert(entry.key)
            entries.append(entry)
        }
        return OpenSourceLicenseManifest(entries: entries)
    }

    public static func filter(_ entries: [OpenSourceLicenseEntry], query: String) -> [OpenSourceLicenseEntry] {
        let terms = query.trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .split { $0.isWhitespace }
            .map(String.init)
            .filter { !$0.isEmpty }
        if terms.isEmpty { return entries }
        return entries.filter { entry in
            let searchable = ([entry.name, entry.version, entry.license] + entry.bundles)
                .compactMap { $0 }
                .joined(separator: " ")
                .lowercased()
            return terms.allSatisfy { searchable.contains($0) }
        }
    }

    public static func entryKey(kind: OpenSourceLicenseEntry.Kind, name: String, version: String?) -> String {
        let versionJSON = version.map(jsonString) ?? "null"
        return encodeURIComponent("[\(jsonString(kind.rawValue)),\(jsonString(name)),\(versionJSON)]")
    }

    public static func formatBundles(_ bundles: [String]) -> String {
        let labels = [
            "android": "Android", "assets": "Assets", "desktop": "Desktop", "device-tools": "Device tools",
            "ios": "iOS", "mobile": "Mobile", "server": "Server", "web": "Web",
        ]
        return bundles.map { labels[$0] ?? $0 }.joined(separator: ", ")
    }

    static func formatBundles(_ bundles: [String], locale: Locale) -> String {
        bundles.map { bundle in
            switch bundle {
            case "assets": return GoatL10n.sourceText("Assets", locale: locale)
            case "desktop": return GoatL10n.sourceText("Desktop", locale: locale)
            case "device-tools": return GoatL10n.sourceText("Device tools", locale: locale)
            case "mobile": return GoatL10n.sourceText("Mobile", locale: locale)
            case "server": return GoatL10n.sourceText("Server", locale: locale)
            case "web": return GoatL10n.sourceText("Web", locale: locale)
            default: return formatBundles([bundle])
            }
        }.joined(separator: ", ")
    }

    public static func find(_ entries: [OpenSourceLicenseEntry], key: String) -> OpenSourceLicenseEntry? {
        entries.first { $0.key == key }
    }

    private static func decodeEntry(_ raw: Any, index: Int) throws -> OpenSourceLicenseEntry {
        guard let object = raw as? [String: Any] else {
            throw OpenSourceLicenseManifestError("License entry \(index + 1) is not an object.")
        }
        let bundles = object["bundles"] as? [String]
        let kind = (object["kind"] as? String).flatMap(OpenSourceLicenseEntry.Kind.init(rawValue:))
        let license = object["license"] as? String
        let name = object["name"] as? String
        let notice = object["noticeText"] as? String
        let versionOK = object["version"] is NSNull || object["version"] is String
        let sourceOK = object["sourceUrl"] is NSNull || (object["sourceUrl"] as? String).map(isHTTP) == true
        guard let bundles, !bundles.isEmpty, let kind, let license, let name, let notice, versionOK, sourceOK else {
            throw OpenSourceLicenseManifestError("License entry \(index + 1) has an invalid shape.")
        }
        let version = object["version"] as? String
        let source = object["sourceUrl"] as? String
        return OpenSourceLicenseEntry(
            bundles: bundles, kind: kind, license: license, name: name, noticeText: notice, sourceURL: source, version: version
        )
    }

    private static func isHTTP(_ value: String) -> Bool {
        guard let url = URL(string: value), let scheme = url.scheme?.lowercased() else { return false }
        return scheme == "http" || scheme == "https"
    }

    private static func jsonString(_ value: String) -> String {
        var out = "\""
        for scalar in value.unicodeScalars {
            switch scalar {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\r": out += "\\r"
            case "\t": out += "\\t"
            default:
                if scalar.value < 0x20 {
                    out += String(format: "\\u%04x", scalar.value)
                } else {
                    out.append(Character(scalar))
                }
            }
        }
        out += "\""
        return out
    }

    /// encodeURIComponent: leave A-Z a-z 0-9 and - _ . ! ~ * ' ( ) unescaped.
    private static func encodeURIComponent(_ value: String) -> String {
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'()")
        var out = ""
        for byte in value.utf8 {
            let scalar = Unicode.Scalar(byte)
            if allowed.contains(scalar) {
                out.append(Character(scalar))
            } else {
                out += String(format: "%%%02X", byte)
            }
        }
        return out
    }
}

@MainActor
public protocol OpenSourceLicenseProviding: AnyObject {
    func loadManifest() -> OpenSourceLicenseManifest?
}

/// Loads a bundled open-source license manifest JSON from app/module resources, falling back to
/// bundled TerminalThirdPartyNotices.md when no full generated JSON manifest is packaged yet.
public final class BundledOpenSourceLicenseProvider: OpenSourceLicenseProviding {
    public init() {}

    public func loadManifest() -> OpenSourceLicenseManifest? {
        for bundle in [Bundle.main, Bundle.module] {
            for resource in ["open-source-licenses", "third-party-licenses", "mobile-third-party-licenses"] {
                if let url = bundle.url(forResource: resource, withExtension: "json"),
                   let data = try? Data(contentsOf: url),
                   let manifest = try? OpenSourceLicenseManifest.decode(data) {
                    return manifest
                }
            }
        }
        if let url = Bundle.module.url(forResource: "TerminalThirdPartyNotices", withExtension: "md"),
           let text = try? String(contentsOf: url, encoding: .utf8),
           !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return OpenSourceLicenseManifest(entries: [
                OpenSourceLicenseEntry(
                    bundles: ["ios"],
                    kind: .custom,
                    license: "MIT",
                    name: "libghostty",
                    noticeText: text,
                    sourceURL: "https://github.com/ghostty-org/ghostty",
                    version: nil
                ),
            ])
        }
        return nil
    }
}
