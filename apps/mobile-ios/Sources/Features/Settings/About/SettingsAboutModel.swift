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
/// Check beta builds (tsx:182-184) is left out: an app in the store must not link to a beta (App Store Guideline 2.2).
/// Check for app updates and Install app update (SettingsAboutRouteScreen.tsx:166-180, app-updates.ts:95-97) are left
/// out: owner-approved exception (JUN, 2026-12-19). The native apps update through the stores (TestFlight / App Store).
@Observable
@MainActor
public final class SettingsAboutViewModel {
    public let build: SettingsAboutBuildInfo
    let reporter: ProblemReporter
    @ObservationIgnored private let consent: AIDataConsentStore
    @ObservationIgnored private let voiceConsent: LiveVoiceConsentStore

    @ObservationIgnored private let canOpen: @MainActor (SettingsRouteName) -> Bool
    @ObservationIgnored private let onOpen: @MainActor (SettingsRouteRequest) -> Void

    /// Rows whose page `canOpen` refuses are left out.
    public convenience init(
        build: SettingsAboutBuildInfo,
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in true },
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void
    ) {
        self.init(
            build: build, consent: .shared, voiceConsent: .shared, reporter: ProblemReporter(), canOpen: canOpen, onOpen: onOpen
        )
    }

    init(
        build: SettingsAboutBuildInfo, consent: AIDataConsentStore, voiceConsent: LiveVoiceConsentStore, reporter: ProblemReporter,
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in true },
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void
    ) {
        self.build = build
        self.consent = consent
        self.voiceConsent = voiceConsent
        self.reporter = reporter
        self.canOpen = canOpen
        self.onOpen = onOpen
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
            SettingsDeviceRow(id: "report", symbol: "flag", title: AppStoreComplianceL10n.report(effectiveLocale), kind: .button),
            SettingsDeviceRow(
                id: "version", symbol: "info.circle",
                title: GoatL10n.string(.diagnosticsVersion, locale: effectiveLocale),
                trailing: build.versionValue, kind: .value
            ),
        ]
        // The way back from Agree. Nothing to take back shows nothing. Leaving Demo Mode would undo it, so the row waits for the real app.
        if consent.hasAgreements || voiceConsent.hasAccepted, !AIDataConsentGate.shared.showsSampleData(),
           let version = rows.firstIndex(where: { $0.id == "version" }) {
            rows.insert(SettingsDeviceRow(
                id: "ai-consent", symbol: "hand.raised", title: AppStoreComplianceL10n.withdrawConsent(effectiveLocale),
                subtitle: AppStoreComplianceL10n.withdrawConsentDetail(effectiveLocale), kind: .button
            ), at: version)
        }
        return [SettingsDeviceSection(
            id: "app",
            title: SettingsL10n.pair(en: "App", ko: "앱", locale: effectiveLocale),
            rows: rows.filter { row in Self.pages[row.id].map(canOpen) ?? true }
        )]
    }

    public func perform(_ id: String) {
        switch id {
        case "report": Task { await reporter.start(.app, locale: GoatL10n.activeLocale) }
        case "ai-consent":
            consent.withdrawAll()
            voiceConsent.withdrawAll()
        default:
            if let page = Self.pages[id] { onOpen(SettingsRouteRequest(page)) }
        }
    }

    private static let pages: [String: SettingsRouteName] = [
        "storage": .settingsClientStorage, "diagnostics": .settingsDiagnostics,
        "licenses": .settingsOpenSourceLicenses, "legal": .settingsLegal,
    ]
}
