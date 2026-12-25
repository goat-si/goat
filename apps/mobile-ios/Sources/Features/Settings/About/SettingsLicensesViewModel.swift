import Foundation
import Observation

public struct OpenSourceLicenseNotice: Equatable, Sendable {
    public var isUnavailable: Bool
    public var title: String
    public var subtitle: String
    public var noticeText: String
    public var projectSource: URL?
    public var unavailableText: String
    public var projectSourceLabel: String
    public var projectSourceHint: String
}

/// Open source licenses and one notice. RN SettingsOpenSourceLicensesRouteScreen.tsx.
/// The list is flat. Bundle names are the groups on the notice subtitle, not list sections.
@Observable
@MainActor
public final class SettingsLicensesViewModel {
    public var query = ""
    public let searchPrompt = "Search packages"
    public let noMatchText = "No licenses match that search."
    public let unavailableText = "License notices are unavailable in this build."

    @ObservationIgnored private let manifest: OpenSourceLicenseManifest?
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    @ObservationIgnored private let onOpenURL: @MainActor (URL) -> Void

    public init(
        provider: any OpenSourceLicenseProviding,
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void,
        onOpenURL: @escaping @MainActor (URL) -> Void = { _ in }
    ) {
        self.manifest = provider.loadManifest()
        self.onOpen = onOpen
        self.onOpenURL = onOpenURL
    }

    public var isUnavailable: Bool { manifest == nil }

    public var filteredEntries: [OpenSourceLicenseEntry] {
        guard let manifest else { return [] }
        return OpenSourceLicenseManifest.filter(manifest.entries, query: query)
    }

    public func open(_ entry: OpenSourceLicenseEntry) {
        onOpen(SettingsRouteRequest(.settingsOpenSourceLicense, params: ["entryKey": entry.key]))
    }

    public func openProjectSource(_ url: URL) { onOpenURL(url) }

    public func notice(for entryKey: String) -> OpenSourceLicenseNotice {
        notice(for: entryKey, locale: nil)
    }

    func notice(for entryKey: String, locale: Locale?) -> OpenSourceLicenseNotice {
        guard let entry = manifest.flatMap({ OpenSourceLicenseManifest.find($0.entries, key: entryKey) }) else {
            return OpenSourceLicenseNotice(
                isUnavailable: true, title: "", subtitle: "", noticeText: "", projectSource: nil,
                unavailableText: "This license notice is unavailable.",
                projectSourceLabel: "Project source", projectSourceHint: "Opens the project website"
            )
        }
        let bundles = locale.map { OpenSourceLicenseManifest.formatBundles(entry.bundles, locale: $0) }
            ?? OpenSourceLicenseManifest.formatBundles(entry.bundles)
        let parts = [entry.version, entry.license, bundles]
            .compactMap { value -> String? in
                guard let value, !value.isEmpty else { return nil }
                return value
            }
        return OpenSourceLicenseNotice(
            isUnavailable: false,
            title: entry.name,
            subtitle: parts.joined(separator: " \u{00B7} "),
            noticeText: entry.noticeText,
            projectSource: projectURL(entry.sourceURL),
            unavailableText: "This license notice is unavailable.",
            projectSourceLabel: "Project source",
            projectSourceHint: "Opens the project website"
        )
    }

    private func projectURL(_ raw: String?) -> URL? {
        guard let raw, let url = URL(string: raw), let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" else {
            return nil
        }
        return url
    }
}
