// Shared native iOS extension identity, App Group contracts, Share handoff envelope,
// and WidgetKit shared activity snapshot models.
// Strictly scoped to `si.goat.goat2.native.*` / `group.si.goat.goat2.native` — never legacy RN `si.goat.goat2.mobile`.

import Foundation

public enum GoatNativeExtensionIdentity {
    public static let appBundleID = "si.goat.goat2.native"
    public static let widgetBundleID = "si.goat.goat2.native.widgets"
    public static let shareBundleID = "si.goat.goat2.native.share"
    public static let notificationServiceBundleID = "si.goat.goat2.native.notifications"
    public static let watchBundleID = "si.goat.goat2.native.watchkitapp"
    public static let appGroupID = "group.si.goat.goat2.native"
    public static let urlScheme = "goat2-native"

    public static let shareInboxDirectoryName = "ShareHandoffInbox"
    public static let widgetSnapshotFileName = "agent-activity-widget.json"
    public static let usageWidgetSnapshotFileName = "subscription-usage-widget.json"

    private static let legacyRNNamespace = "si.goat.goat2.mobile"

    /// Verifies every native extension bundle ID and App Group ID belongs strictly to
    /// `si.goat.goat2.native.*` and never touches legacy RN `si.goat.goat2.mobile`.
    public static func validateIsolation() -> Bool {
        let allIDs = [appBundleID, widgetBundleID, shareBundleID, notificationServiceBundleID, watchBundleID, appGroupID]
        guard allIDs.allSatisfy({ !$0.contains(legacyRNNamespace) }) else {
            return false
        }
        guard widgetBundleID.hasPrefix(appBundleID + "."),
              shareBundleID.hasPrefix(appBundleID + "."),
              notificationServiceBundleID.hasPrefix(appBundleID + "."),
              watchBundleID.hasPrefix(appBundleID + "."),
              appGroupID == "group.\(appBundleID)"
        else {
            return false
        }
        return true
    }

    /// Resolves the App Group container directory for `group.si.goat.goat2.native`, when provisioned.
    public static func sharedContainerURL(fileManager: FileManager = .default) -> URL? {
        fileManager.containerURL(forSecurityApplicationGroupIdentifier: appGroupID)
    }

    /// Builds a validated `goat2-native://share-handoff?id=<id>` deep link for Share Extension handoff.
    public static func shareHandoffURL(handoffID: String) -> URL? {
        let trimmed = handoffID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              trimmed.utf8.count <= 128,
              trimmed.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") })
        else {
            return nil
        }
        var components = URLComponents()
        components.scheme = urlScheme
        components.host = "share-handoff"
        components.queryItems = [URLQueryItem(name: "id", value: trimmed)]
        return components.url
    }

    /// Builds a validated `goat2-native://...` deep link from an in-app relative path (e.g. `/threads/env/thr`).
    /// Rejects protocol-relative `//` paths and arbitrary schemes (parity with RN `AgentActivity.tsx:136`).
    public static func widgetDeepLinkURL(fromPath rawPath: String) -> URL? {
        let trimmed = rawPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("/"), !trimmed.hasPrefix("//"), trimmed.count > 1 else {
            return nil
        }
        let remainder = String(trimmed.dropFirst())
        guard !remainder.contains("://") else { return nil }
        return URL(string: "\(urlScheme)://\(remainder)")
    }
}

// MARK: - Share Extension Handoff Envelope

public struct SharedHandoffAttachment: Codable, Equatable, Hashable, Sendable {
    public var relativeFileName: String
    public var mimeType: String
    public var byteCount: Int64

    public init(relativeFileName: String, mimeType: String, byteCount: Int64) {
        self.relativeFileName = relativeFileName
        self.mimeType = mimeType
        self.byteCount = byteCount
    }
}

/// How many shared files the share sheet left out, and why. `GoatShareViewController` writes it into the envelope.
public struct ShareExtensionOmittedFiles: Codable, Equatable, Hashable, Sendable {
    public var overCount: Int
    public var overSize: Int
    public var unreadable: Int

    public init(overCount: Int = 0, overSize: Int = 0, unreadable: Int = 0) {
        self.overCount = max(0, overCount)
        self.overSize = max(0, overSize)
        self.unreadable = max(0, unreadable)
    }

    public var isEmpty: Bool { overCount + overSize + unreadable <= 0 }

    /// One sentence per reason.
    public func notices(isKorean: Bool) -> [String] {
        notices(locale: Locale(identifier: isKorean ? "ko" : "en"))
    }

    public func notices(locale: Locale = GoatL10n.activeLocale) -> [String] {
        let limit = ShareExtensionHandoffPayload.maxAttachments
        let megabytes = ShareExtensionHandoffPayload.maxAttachmentBytes / (1024 * 1024)
        var notices: [String] = []
        if overCount > 0 {
            notices.append(overCount == 1
                ? GoatL10n.sourceText("1 file was not attached. You can share up to \(limit) at a time.", locale: locale)
                : GoatL10n.sourceText("\(overCount) files were not attached. You can share up to \(limit) at a time.", locale: locale))
        }
        if overSize > 0 {
            notices.append(overSize == 1
                ? GoatL10n.sourceText("1 file was not attached because it is larger than \(megabytes) MB.", locale: locale)
                : GoatL10n.sourceText("\(overSize) files were not attached because they are larger than \(megabytes) MB.", locale: locale))
        }
        if unreadable > 0 {
            notices.append(unreadable == 1
                ? GoatL10n.sourceText("1 file was not attached because it could not be read.", locale: locale)
                : GoatL10n.sourceText("\(unreadable) files were not attached because they could not be read.", locale: locale))
        }
        return notices
    }
}

public struct ShareExtensionHandoffPayload: Codable, Equatable, Hashable, Sendable {
    public static let currentVersion = 1
    public static let maxBytes = 256 * 1024
    public static let maxTextUTF8Bytes = 32 * 1024
    public static let maxAttachments = 10
    public static let maxAttachmentBytes: Int64 = 25 * 1024 * 1024

    public var version: Int
    public var id: String
    public var createdAtMs: Int64
    public var text: String?
    public var urlString: String?
    public var attachments: [SharedHandoffAttachment]
    public var targetThreadID: String?
    /// Missing in envelopes of builds before 24.
    public var omitted: ShareExtensionOmittedFiles?

    public init(
        version: Int = ShareExtensionHandoffPayload.currentVersion,
        id: String,
        createdAtMs: Int64,
        text: String? = nil,
        urlString: String? = nil,
        attachments: [SharedHandoffAttachment] = [],
        targetThreadID: String? = nil,
        omitted: ShareExtensionOmittedFiles? = nil
    ) {
        self.version = version
        self.id = id
        self.createdAtMs = createdAtMs
        self.text = text
        self.urlString = urlString
        self.attachments = attachments
        self.targetThreadID = targetThreadID
        self.omitted = omitted
    }

    public static func normalized(
        id: String,
        createdAtMs: Int64,
        text: String?,
        urlString: String?,
        attachments: [SharedHandoffAttachment],
        targetThreadID: String? = nil,
        omitted: ShareExtensionOmittedFiles? = nil
    ) -> ShareExtensionHandoffPayload {
        let normalizedID = id.trimmingCharacters(in: .whitespacesAndNewlines)
        let safeText = normalizeText(text)
        let safeURL = normalizeAllowedURL(urlString)
        let safeThread = targetThreadID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let validThread = (safeThread?.isEmpty == false) ? safeThread : nil

        var safeAttachments: [SharedHandoffAttachment] = []
        safeAttachments.reserveCapacity(min(attachments.count, maxAttachments))
        for item in attachments {
            guard safeAttachments.count < maxAttachments else { break }
            guard isSafeRelativeFileName(item.relativeFileName),
                  item.byteCount > 0,
                  item.byteCount <= maxAttachmentBytes
            else {
                continue
            }
            let normalizedMime = normalizeMIMEType(item.mimeType)
            safeAttachments.append(
                SharedHandoffAttachment(
                    relativeFileName: item.relativeFileName,
                    mimeType: normalizedMime,
                    byteCount: item.byteCount
                )
            )
        }

        return ShareExtensionHandoffPayload(
            version: currentVersion,
            id: normalizedID,
            createdAtMs: max(0, createdAtMs),
            text: safeText,
            urlString: safeURL,
            attachments: safeAttachments,
            targetThreadID: validThread,
            omitted: omitted.flatMap { $0.isEmpty ? nil : $0 }
        )
    }

    public func encodeJSONData() throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let data = try encoder.encode(self)
        guard data.count <= Self.maxBytes else {
            throw ShareExtensionHandoffError.payloadTooLarge(actual: data.count, limit: Self.maxBytes)
        }
        return data
    }

    public static func decodeJSONData(_ data: Data) throws -> ShareExtensionHandoffPayload {
        guard data.count <= maxBytes else {
            throw ShareExtensionHandoffError.payloadTooLarge(actual: data.count, limit: maxBytes)
        }
        let decoded = try JSONDecoder().decode(ShareExtensionHandoffPayload.self, from: data)
        guard decoded.version == currentVersion else {
            throw ShareExtensionHandoffError.unsupportedVersion(decoded.version)
        }
        let trimmedID = decoded.id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedID.isEmpty, trimmedID.utf8.count <= 128 else {
            throw ShareExtensionHandoffError.invalidIdentifier
        }
        return normalized(
            id: trimmedID,
            createdAtMs: decoded.createdAtMs,
            text: decoded.text,
            urlString: decoded.urlString,
            attachments: decoded.attachments,
            targetThreadID: decoded.targetThreadID,
            omitted: decoded.omitted
        )
    }

    /// Builds a guaranteed `<= 128`-UTF8-byte safe relative filename for staged share attachments
    /// (including multi-byte Korean/emoji names).
    public static func makeSafeRelativeFileName(
        handoffID: String,
        index: Int,
        rawName: String,
        fallback: String = "shared"
    ) -> String {
        let prefix = "\(handoffID)-\(index)-"
        let budget = max(1, 128 - prefix.utf8.count)
        let base = rawName.replacingOccurrences(of: "\\", with: "/").split(separator: "/").last.map(String.init) ?? ""
        let filtered = base.unicodeScalars.filter { scalar in
            scalar.value >= 0x20 && scalar.value != 0x7F && scalar != "/" && scalar != "\\"
        }
        var cleaned = String(String.UnicodeScalarView(filtered)).trimmingCharacters(in: .whitespacesAndNewlines)
        while cleaned.hasPrefix(".") { cleaned.removeFirst() }
        cleaned = cleaned.replacingOccurrences(of: "..", with: "_")
        if cleaned.isEmpty { cleaned = fallback }

        let bounded: String
        if cleaned.utf8.count <= budget {
            bounded = cleaned
        } else if let dot = cleaned.lastIndex(of: "."), dot != cleaned.startIndex,
                  String(cleaned[dot...]).utf8.count < budget
        {
            let ext = String(cleaned[dot...])
            let stem = clampUTF8(String(cleaned[..<dot]), maxBytes: budget - ext.utf8.count)
            bounded = stem.isEmpty ? clampUTF8(cleaned, maxBytes: budget) : (stem + ext)
        } else {
            bounded = clampUTF8(cleaned, maxBytes: budget)
        }
        return prefix + (bounded.isEmpty ? "file" : bounded)
    }

    private static func clampUTF8(_ value: String, maxBytes: Int) -> String {
        guard value.utf8.count > maxBytes else { return value }
        var used = 0
        var kept = ""
        for scalar in value.unicodeScalars {
            let bytes = String(scalar).utf8.count
            if used + bytes > maxBytes { break }
            kept.unicodeScalars.append(scalar)
            used += bytes
        }
        return kept
    }

    private static func normalizeText(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if trimmed.utf8.count <= maxTextUTF8Bytes {
            return trimmed
        }
        var used = 0
        var kept = ""
        for scalar in trimmed.unicodeScalars {
            let bytes = String(scalar).utf8.count
            if used + bytes > maxTextUTF8Bytes {
                break
            }
            kept.unicodeScalars.append(scalar)
            used += bytes
        }
        return kept.isEmpty ? nil : kept
    }

    private static func normalizeAllowedURL(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              let url = URL(string: trimmed),
              let scheme = url.scheme?.lowercased(),
              scheme == "https" || scheme == "http" || scheme == GoatNativeExtensionIdentity.urlScheme
        else {
            return nil
        }
        return url.absoluteString
    }

    private static func isSafeRelativeFileName(_ name: String) -> Bool {
        guard !name.isEmpty,
              name.utf8.count <= 128,
              !name.contains("/"),
              !name.contains("\\"),
              !name.contains(".."),
              !name.contains("\0"),
              !name.hasPrefix(".")
        else {
            return false
        }
        return !name.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7F })
    }

    private static func normalizeMIMEType(_ raw: String) -> String {
        let base = raw
            .split(separator: ";", maxSplits: 1)
            .first
            .map(String.init)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
        return base.contains("/") ? base : "application/octet-stream"
    }
}

public enum ShareExtensionHandoffError: Error, Equatable, Sendable {
    case payloadTooLarge(actual: Int, limit: Int)
    case unsupportedVersion(Int)
    case invalidIdentifier
}

// MARK: - WidgetKit Shared App Group Snapshot

public struct WidgetSharedActivitySnapshot: Codable, Equatable, Hashable, Sendable {
    public static let currentVersion = 1

    public var version: Int
    public var updatedAt: Date
    public var expiresAt: Date
    public var activity: AgentActivityContent?

    public init(
        version: Int = WidgetSharedActivitySnapshot.currentVersion,
        updatedAt: Date,
        expiresAt: Date,
        activity: AgentActivityContent?
    ) {
        self.version = version
        self.updatedAt = updatedAt
        self.expiresAt = expiresAt
        self.activity = activity
    }

    public func isExpired(at now: Date) -> Bool {
        // Date <= and >= can be missing from the Foundation of an iOS 27.2 beta, and < is safe (TrunkDateComparisonTests).
        !(now < expiresAt)
    }

    /// Returns the activity content with in-flight rows projected to `.stale` once expired.
    public func resolvedActivity(at now: Date) -> AgentActivityContent? {
        guard let activity else { return nil }
        return isExpired(at: now) ? activity.staleProjection() : activity
    }

    public func encodeJSONData() throws -> Data {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try encoder.encode(self)
    }

    public static func decodeJSONData(_ data: Data) throws -> WidgetSharedActivitySnapshot {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return try decoder.decode(WidgetSharedActivitySnapshot.self, from: data)
    }
}
