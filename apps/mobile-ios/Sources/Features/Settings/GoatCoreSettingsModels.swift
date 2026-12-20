import Foundation
import SwiftUI

/// Lock-screen notification privacy level. Defaults strictly to `safe_generic` so private
/// prompts, file paths, and approval contents never leak onto a locked screen.
public enum NotificationPrivacyMode: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case safeGeneric = "safe_generic"
    case senderAndTitle = "sender_and_title"
    case fullPreview = "full_preview"

    public var id: String { rawValue }

    public var displayTitle: String {
        switch self {
        case .safeGeneric:
            return "Safe generic (Recommended)"
        case .senderAndTitle:
            return "Bot & thread title"
        case .fullPreview:
            return "Full message preview"
        }
    }

    public var explanation: String {
        switch self {
        case .safeGeneric:
            return "Shows \"GOAT needs your attention\" on the lock screen without exposing prompts or repository details."
        case .senderAndTitle:
            return "Shows bot name and thread title while hiding tool commands and message body."
        case .fullPreview:
            return "Shows message excerpts and approval summaries on the lock screen."
        }
    }
}

public enum AppearancePreference: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case system = "System"
    case light = "Light"
    case dark = "Dark"

    public var id: String { rawValue }

    public var colorScheme: ColorScheme? {
        switch self {
        case .system:
            return nil
        case .light:
            return .light
        case .dark:
            return .dark
        }
    }
}

/// Inspection snapshot of volatile caches vs durable metadata preserved across cache clears.
public struct StorageCacheBreakdown: Sendable, Equatable {
    public let volatileRenderCacheBytes: Int64
    public let volatileMediaThumbnailBytes: Int64
    public let volatileOfflineThreadsBytes: Int64
    public let durableMetadataCount: Int
    public let pairedMachineCredentialsCount: Int
    public let lastClearedLabel: String?

    public init(
        volatileRenderCacheBytes: Int64,
        volatileMediaThumbnailBytes: Int64,
        volatileOfflineThreadsBytes: Int64,
        durableMetadataCount: Int,
        pairedMachineCredentialsCount: Int,
        lastClearedLabel: String? = nil
    ) {
        self.volatileRenderCacheBytes = volatileRenderCacheBytes
        self.volatileMediaThumbnailBytes = volatileMediaThumbnailBytes
        self.volatileOfflineThreadsBytes = volatileOfflineThreadsBytes
        self.durableMetadataCount = durableMetadataCount
        self.pairedMachineCredentialsCount = pairedMachineCredentialsCount
        self.lastClearedLabel = lastClearedLabel
    }

    public var totalVolatileBytes: Int64 {
        volatileRenderCacheBytes + volatileMediaThumbnailBytes + volatileOfflineThreadsBytes
    }

    public var formattedTotalVolatile: String {
        Self.formatBytes(totalVolatileBytes)
    }

    public static func formatBytes(_ bytes: Int64) -> String {
        if bytes <= 0 {
            return "0 B"
        }
        let kb = Double(bytes) / 1024.0
        if kb < 1024.0 {
            return String(format: "%.1f KB", kb)
        }
        let mb = kb / 1024.0
        return String(format: "%.1f MB", mb)
    }
}

public struct DiagnosticsSnapshot: Sendable, Equatable {
    public let appVersion: String
    public let buildNumber: String
    public let flavorLabel: String
    public let penChannelLabel: String
    public let bundleIdentifier: String
    public let activeRouteSummary: String
    public let sqliteSuspensionSummary: String

    public init(
        appVersion: String,
        buildNumber: String,
        flavorLabel: String,
        penChannelLabel: String,
        bundleIdentifier: String,
        activeRouteSummary: String,
        sqliteSuspensionSummary: String
    ) {
        self.appVersion = appVersion
        self.buildNumber = buildNumber
        self.flavorLabel = flavorLabel
        self.penChannelLabel = penChannelLabel
        self.bundleIdentifier = bundleIdentifier
        self.activeRouteSummary = activeRouteSummary
        self.sqliteSuspensionSummary = sqliteSuspensionSummary
    }
}

public struct LibrarySettingsSnapshot: Sendable, Equatable {
    public let notificationPrivacy: NotificationPrivacyMode
    public let appearance: AppearancePreference
    public let storage: StorageCacheBreakdown
    public let diagnostics: DiagnosticsSnapshot

    public init(
        notificationPrivacy: NotificationPrivacyMode = .safeGeneric,
        appearance: AppearancePreference = .system,
        storage: StorageCacheBreakdown,
        diagnostics: DiagnosticsSnapshot
    ) {
        self.notificationPrivacy = notificationPrivacy
        self.appearance = appearance
        self.storage = storage
        self.diagnostics = diagnostics
    }
}
