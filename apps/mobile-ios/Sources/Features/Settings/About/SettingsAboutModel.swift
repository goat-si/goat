import Foundation
#if os(iOS)
import UIKit
#elseif os(macOS)
import AppKit
#endif
import Observation

/// Installed build identity for the About version row (SettingsAboutRouteScreen.tsx:75-81).
/// Channel labels are BRAND_CHANNEL_LABEL. GoatAppIdentity only exposes dev and release, so a release
/// build has no channel word (stable's label is null) and a dev build says Dev.
public struct SettingsAboutBuildInfo: Equatable, Sendable {
    public static let betaURL = URL(string: "https://testflight.apple.com/join/zJ5YWq8h")!
    public static let betaLabel = "TestFlight"

    public var version: String
    public var build: String?
    public var bundleIdentifier: String
    public var penChannel: GoatPenChannel

    public init(version: String, build: String?, bundleIdentifier: String, penChannel: GoatPenChannel) {
        self.version = version
        self.build = build
        self.bundleIdentifier = bundleIdentifier
        self.penChannel = penChannel
    }

    public var versionValue: String {
        let installed = build.map { "\(version) (\($0))" } ?? version
        guard let channel = Self.channelLabel(penChannel) else { return installed }
        return "\(installed) \u{00B7} \(channel)"
    }

    /// Check beta builds only when the bundle id is the production iOS id (tsx:182-184).
    public var showsBetaBuilds: Bool {
        bundleIdentifier == GoatAppIdentity.productionCutover.bundleIdentifier
    }

    public static func channelLabel(_ channel: GoatPenChannel) -> String? {
        switch channel {
        case .dev: "Dev"
        case .release: nil
        }
    }

    public static func current(bundle: Bundle = .main) -> SettingsAboutBuildInfo {
        let info = bundle.infoDictionary
        let version = nonEmpty(info?["CFBundleShortVersionString"]) ?? "0.0.0"
        let build = nonEmpty(info?["CFBundleVersion"])
        let identity = GoatAppIdentity.from(infoDictionary: info, bundleIdentifier: bundle.bundleIdentifier)
        return SettingsAboutBuildInfo(
            version: version, build: build, bundleIdentifier: identity.bundleIdentifier, penChannel: identity.penChannel
        )
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let value = raw as? String else { return nil }
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

public enum SettingsExternalURL {
    @MainActor
    public static func open(_ url: URL) async -> Bool {
        #if os(iOS)
        await withCheckedContinuation { continuation in
            UIApplication.shared.open(url, options: [:]) { success in
                continuation.resume(returning: success)
            }
        }
        #elseif os(macOS)
        NSWorkspace.shared.open(url)
        #else
        false
        #endif
    }
}

/// About GOAT 2, App section only (SettingsAboutRouteScreen.tsx:52-196).
/// Check for app updates and Install app update (SettingsAboutRouteScreen.tsx:166-180, app-updates.ts:95-97) are left
/// out: owner-approved exception (JUN, 2026-12-19). The native apps update through the stores (TestFlight / App Store).
@Observable
@MainActor
public final class SettingsAboutViewModel {
    public let build: SettingsAboutBuildInfo
    public private(set) var alert: SettingsDeviceAlert?

    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void
    @ObservationIgnored private let onOpenURL: @MainActor (URL) async -> Bool

    public init(
        build: SettingsAboutBuildInfo,
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void,
        onOpenURL: @escaping @MainActor (URL) async -> Bool
    ) {
        self.build = build
        self.onOpen = onOpen
        self.onOpenURL = onOpenURL
    }

    public var sections: [SettingsDeviceSection] {
        sections(locale: nil)
    }

    public func sections(locale: Locale? = nil) -> [SettingsDeviceSection] {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        var rows = [
            SettingsDeviceRow(
                id: "storage", symbol: "internaldrive",
                title: SettingsRouteName.settingsClientStorage.localizedTitle(locale: effectiveLocale),
                kind: .button
            ),
            SettingsDeviceRow(
                id: "diagnostics", symbol: "stethoscope",
                title: SettingsRouteName.settingsDiagnostics.localizedTitle(locale: effectiveLocale),
                kind: .button
            ),
            SettingsDeviceRow(
                id: "licenses", symbol: "doc.on.doc",
                title: SettingsRouteName.settingsOpenSourceLicenses.localizedTitle(locale: effectiveLocale),
                kind: .button
            ),
            SettingsDeviceRow(
                id: "legal", symbol: "doc.text",
                title: SettingsRouteName.settingsLegal.localizedTitle(locale: effectiveLocale),
                kind: .button
            ),
            SettingsDeviceRow(
                id: "version", symbol: "info.circle",
                title: GoatL10n.string(.diagnosticsVersion, locale: effectiveLocale),
                trailing: build.versionValue, kind: .value
            ),
        ]
        if build.showsBetaBuilds {
            rows.append(SettingsDeviceRow(
                id: "beta", symbol: "arrow.up.right",
                title: SettingsL10n.pair(en: "Check beta builds", ko: "베타 빌드 확인", locale: effectiveLocale),
                trailing: SettingsAboutBuildInfo.betaLabel, kind: .button
            ))
        }
        return [SettingsDeviceSection(
            id: "app",
            title: SettingsL10n.pair(en: "App", ko: "앱", locale: effectiveLocale),
            rows: rows
        )]
    }

    public func perform(_ id: String) async {
        switch id {
        case "storage": onOpen(SettingsRouteRequest(.settingsClientStorage))
        case "diagnostics": onOpen(SettingsRouteRequest(.settingsDiagnostics))
        case "licenses": onOpen(SettingsRouteRequest(.settingsOpenSourceLicenses))
        case "legal": onOpen(SettingsRouteRequest(.settingsLegal))
        case "beta": await openBeta()
        default: break
        }
    }

    public func dismissAlert() { alert = nil }
    public func acceptAlert() async { alert = nil }

    private func openBeta() async {
        let url = SettingsAboutBuildInfo.betaURL
        if await onOpenURL(url) == false {
            alert = SettingsDeviceAlert(
                title: SettingsL10n.pair(en: "Could not open beta builds", ko: "베타 빌드를 열 수 없습니다"),
                message: url.absoluteString
            )
        }
    }
}
