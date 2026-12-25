import Foundation
import SwiftUI

/// Lock-screen notification privacy level. Defaults strictly to `safe_generic`.
public enum NotificationPrivacyMode: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case safeGeneric = "safe_generic", senderAndTitle = "sender_and_title", fullPreview = "full_preview"
    public var id: String { rawValue }

    public var displayTitle: String {
        switch self {
        case .safeGeneric: GoatL10n.sourceText("Safe generic (Recommended)")
        case .senderAndTitle: GoatL10n.sourceText("Bot & thread title")
        case .fullPreview: GoatL10n.sourceText("Full message preview")
        }
    }

    public var explanation: String {
        switch self {
        case .safeGeneric: GoatL10n.sourceText("Shows \"GOAT needs your attention\" on the lock screen without exposing prompts or repository details.")
        case .senderAndTitle: GoatL10n.sourceText("Shows bot name and thread title while hiding tool commands and message body.")
        case .fullPreview: GoatL10n.sourceText("Shows message excerpts and approval summaries on the lock screen.")
        }
    }
}

public enum AppearancePreference: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case system = "System", light = "Light", dark = "Dark"
    public var id: String { rawValue }
    public var colorScheme: ColorScheme? {
        switch self { case .system: nil; case .light: .light; case .dark: .dark }
    }
}

public struct StorageCacheBreakdown: Sendable, Equatable {
    public let volatileRenderCacheBytes, volatileMediaThumbnailBytes, volatileOfflineThreadsBytes: Int64
    public let durableMetadataCount, pairedMachineCredentialsCount: Int
    public let lastClearedLabel: String?

    public init(
        volatileRenderCacheBytes: Int64, volatileMediaThumbnailBytes: Int64, volatileOfflineThreadsBytes: Int64,
        durableMetadataCount: Int, pairedMachineCredentialsCount: Int, lastClearedLabel: String? = nil
    ) {
        self.volatileRenderCacheBytes = volatileRenderCacheBytes; self.volatileMediaThumbnailBytes = volatileMediaThumbnailBytes
        self.volatileOfflineThreadsBytes = volatileOfflineThreadsBytes; self.durableMetadataCount = durableMetadataCount
        self.pairedMachineCredentialsCount = pairedMachineCredentialsCount; self.lastClearedLabel = lastClearedLabel
    }

    public var totalVolatileBytes: Int64 { volatileRenderCacheBytes + volatileMediaThumbnailBytes + volatileOfflineThreadsBytes }
    public var formattedTotalVolatile: String { Self.formatBytes(totalVolatileBytes) }

    public static func formatBytes(_ bytes: Int64) -> String {
        guard bytes > 0 else { return "0 B" }
        let kb = Double(bytes) / 1024.0
        return kb < 1024.0 ? String(format: "%.1f KB", kb) : String(format: "%.1f MB", kb / 1024.0)
    }
}

public struct DiagnosticsSnapshot: Sendable, Equatable {
    public let appVersion, buildNumber, flavorLabel, penChannelLabel, bundleIdentifier, activeRouteSummary, sqliteSuspensionSummary: String

    public init(appVersion: String, buildNumber: String, flavorLabel: String, penChannelLabel: String, bundleIdentifier: String, activeRouteSummary: String, sqliteSuspensionSummary: String) {
        self.appVersion = appVersion; self.buildNumber = buildNumber; self.flavorLabel = flavorLabel
        self.penChannelLabel = penChannelLabel; self.bundleIdentifier = bundleIdentifier
        self.activeRouteSummary = activeRouteSummary; self.sqliteSuspensionSummary = sqliteSuspensionSummary
    }
}

public struct LibrarySettingsSnapshot: Sendable, Equatable {
    public let notificationPrivacy: NotificationPrivacyMode
    public let appearance: AppearancePreference
    public let storage: StorageCacheBreakdown
    public let diagnostics: DiagnosticsSnapshot

    public init(notificationPrivacy: NotificationPrivacyMode = .safeGeneric, appearance: AppearancePreference = .system, storage: StorageCacheBreakdown, diagnostics: DiagnosticsSnapshot) {
        self.notificationPrivacy = notificationPrivacy; self.appearance = appearance; self.storage = storage; self.diagnostics = diagnostics
    }
}
