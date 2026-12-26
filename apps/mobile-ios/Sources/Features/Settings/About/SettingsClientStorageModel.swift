import Foundation
import Observation

/// One environment's offline cache (RN EnvironmentClientCacheSummary).
public struct ClientStorageEnvironment: Equatable, Identifiable, Sendable {
    public var id: String
    public var label: String
    public var payloadBytes: Int64
    public var symbol: String

    public init(id: String, label: String, payloadBytes: Int64, symbol: String) {
        self.id = id
        self.label = label
        self.payloadBytes = payloadBytes
        self.symbol = symbol
    }
}

/// RN clientCacheSummaryAtom value.
public struct ClientStorageSnapshot: Equatable, Sendable {
    public var environments: [ClientStorageEnvironment]
    public var payloadBytes: Int64
    public var recordCount: Int

    public init(environments: [ClientStorageEnvironment], payloadBytes: Int64, recordCount: Int) {
        self.environments = environments
        self.payloadBytes = payloadBytes
        self.recordCount = recordCount
    }
}

/// Reads and clears this device's client caches.
@MainActor
public protocol ClientStorageServing: AnyObject {
    func load() async throws -> ClientStorageSnapshot
    func clearAll() async throws -> ClientStorageSnapshot
    func clearEnvironment(_ id: String) async throws -> ClientStorageSnapshot
}

/// The native client reports one device-wide cache breakdown (GoatCoreClientProtocol.loadLibrarySettings), so there are
/// no environment rows. The volatile bytes are measured on disk (GoatClientCacheStorage) and are what a clear can free.
public enum LibraryStorageMapping {
    public static func snapshot(from storage: StorageCacheBreakdown) -> ClientStorageSnapshot {
        ClientStorageSnapshot(
            environments: [],
            payloadBytes: storage.volatileRenderCacheBytes + storage.volatileMediaThumbnailBytes
                + storage.volatileOfflineThreadsBytes,
            recordCount: 0
        )
    }
}

/// Production storage over the client's library settings and clearVolatileCache, which deletes the cache files and
/// measures again, so the size shown after a clear is what is still on disk.
@MainActor
public final class LibraryClientStorageService: ClientStorageServing {
    public struct PerEnvironmentClearUnsupported: Error {}

    private let client: any GoatCoreClientProtocol
    private let identity: GoatAppIdentity

    public init(client: any GoatCoreClientProtocol, identity: GoatAppIdentity) {
        self.client = client
        self.identity = identity
    }

    public func load() async throws -> ClientStorageSnapshot {
        LibraryStorageMapping.snapshot(from: try await client.loadLibrarySettings(identity: identity).storage)
    }

    public func clearAll() async throws -> ClientStorageSnapshot {
        LibraryStorageMapping.snapshot(from: try await client.clearVolatileCache())
    }

    /// The breakdown has no environment rows, so the page never offers this; a caller that tries gets an error.
    public func clearEnvironment(_ id: String) async throws -> ClientStorageSnapshot {
        throw PerEnvironmentClearUnsupported()
    }
}

/// RN formatBytes (SettingsClientStorageRouteScreen.tsx:197-210).
public enum SettingsStorageByteFormat {
    public static func label(_ bytes: Int64) -> String {
        if bytes < 1024 { return "\(number(Double(bytes), digits: 0)) B" }
        if bytes < 1024 * 1024 {
            return "\(number(Double(bytes) / 1024, digits: bytes < 10 * 1024 ? 1 : 0)) KB"
        }
        return "\(number(Double(bytes) / (1024 * 1024), digits: bytes < 10 * 1024 * 1024 ? 1 : 0)) MB"
    }

    private static func number(_ value: Double, digits: Int) -> String {
        let formatter = NumberFormatter()
        formatter.locale = Locale(identifier: "en_US")
        formatter.numberStyle = .decimal
        formatter.minimumFractionDigits = digits
        formatter.maximumFractionDigits = digits
        return formatter.string(from: NSNumber(value: value)) ?? String(value)
    }
}

/// "Storage on this device" (RN SettingsClientStorageRouteScreen.tsx).
@Observable
@MainActor
public final class SettingsClientStorageViewModel {
    public enum Phase: Equatable { case loading, ready, unavailable }

    public private(set) var phase: Phase = .loading
    public private(set) var summary: ClientStorageSnapshot?
    public private(set) var isClearing = false
    public private(set) var clearFailed = false
    public private(set) var alert: SettingsDeviceAlert?
    @ObservationIgnored private let service: any ClientStorageServing

    public let sectionTitle = "Environment caches"
    public let actionsTitle = "Actions"
    public let loadingText = "Inspecting cached data\u{2026}"
    public let unavailableTitle = "Storage unavailable"
    public let unavailableDetail = "Restart the app and try again."
    public let emptyTitle = "No cached data"
    public let emptyDetail = "Offline cache records will appear here after environments are used."
    public let footer = "Clearing caches never removes environment connections, credentials, account data, or appearance preferences."

    public func localizedSectionTitle(locale: Locale) -> String {
        SettingsL10n.pair(en: "Environment caches", ko: "환경 캐시", locale: locale)
    }
    public func localizedActionsTitle(locale: Locale) -> String {
        GoatL10n.string(.prActions, locale: locale)
    }
    public func localizedLoadingText(locale: Locale) -> String {
        SettingsL10n.pair(en: "Inspecting cached data…", ko: "캐시 데이터를 확인하는 중\u{2026}", locale: locale)
    }
    public func localizedUnavailableTitle(locale: Locale) -> String {
        SettingsL10n.pair(en: "Storage unavailable", ko: "저장 공간을 사용할 수 없음", locale: locale)
    }
    public func localizedUnavailableDetail(locale: Locale) -> String {
        SettingsL10n.pair(en: "Restart the app and try again.", ko: "앱을 다시 시작한 뒤 다시 시도해 주세요.", locale: locale)
    }
    public func localizedEmptyTitle(locale: Locale) -> String {
        SettingsL10n.pair(en: "No cached data", ko: "캐시된 데이터 없음", locale: locale)
    }
    public func localizedEmptyDetail(locale: Locale) -> String {
        SettingsL10n.pair(en: "Offline cache records will appear here after environments are used.", ko: "환경을 사용하면 오프라인 캐시 기록이 여기에 표시됩니다.", locale: locale)
    }
    public func localizedFooter(locale: Locale) -> String {
        SettingsL10n.pair(en: "Clearing caches never removes environment connections, credentials, account data, or appearance preferences.", ko: "캐시를 지워도 환경 연결, 인증 정보, 계정 데이터 및 모양 설정은 삭제되지 않습니다.", locale: locale)
    }
    public func localizedClearTitle(locale: Locale) -> String {
        guard let summary else { return GoatL10n.sourceText("Clear caches", locale: locale) }
        let size = SettingsStorageByteFormat.label(summary.payloadBytes)
        return GoatL10n.sourceText("Clear \(size)", locale: locale)
    }
    public func localizedFailureText(locale: Locale) -> String? {
        guard failureText != nil else { return nil }
        return SettingsL10n.pair(
            en: "Client storage is temporarily unavailable. Try again after restarting the app.",
            ko: "클라이언트 저장 공간을 일시적으로 사용할 수 없습니다. 앱을 다시 시작한 뒤 다시 시도해 주세요.",
            locale: locale
        )
    }

    public init(service: any ClientStorageServing) {
        self.service = service
    }

    public func load() async {
        do {
            summary = try await service.load()
            phase = .ready
        } catch {
            phase = .unavailable
        }
    }

    /// RN sorts environments by their saved label.
    public var environmentRows: [(id: String, label: String, detail: String, symbol: String)] {
        environmentRows(locale: nil)
    }

    public func environmentRows(locale: Locale? = nil) -> [(id: String, label: String, detail: String, symbol: String)] {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        return (summary?.environments ?? [])
            .sorted { $0.label.localizedCompare($1.label) == .orderedAscending }
            .map {
                let size = SettingsStorageByteFormat.label($0.payloadBytes)
                let detail = GoatL10n.sourceText("Clear \(size) of cached data", locale: effectiveLocale)
                return ($0.id, $0.label, detail, $0.symbol)
            }
    }

    /// The device breakdown can carry bytes with no environment rows; those bytes are not "No cached data".
    public var showsEmptyCache: Bool {
        guard let summary else { return false }
        return summary.environments.isEmpty && summary.payloadBytes == 0
    }

    public var clearTitle: String {
        summary.map { "Clear \(SettingsStorageByteFormat.label($0.payloadBytes))" } ?? "Clear caches"
    }

    public var clearDisabled: Bool {
        guard let summary else { return true }
        return isClearing || (summary.recordCount == 0 && summary.payloadBytes == 0)
    }

    /// RN shows the failure line when the summary or the last clear failed.
    public var failureText: String? {
        phase == .unavailable || clearFailed
            ? "Client storage is temporarily unavailable. Try again after restarting the app." : nil
    }

    public func requestClearAll(locale: Locale? = nil) {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        alert = SettingsDeviceAlert(
            title: SettingsL10n.pair(en: "Clear all client caches?", ko: "모든 클라이언트 캐시를 지울까요?", locale: effectiveLocale),
            message: SettingsL10n.pair(
                en: "This removes offline data for every environment. Connections, credentials, account data, and app preferences stay intact.",
                ko: "모든 환경의 오프라인 데이터를 삭제합니다. 연결, 인증 정보, 계정 데이터 및 앱 설정은 그대로 유지됩니다.",
                locale: effectiveLocale
            ),
            cancel: GoatL10n.string(.actionCancel, locale: effectiveLocale),
            confirm: SettingsL10n.pair(en: "Clear All Caches", ko: "모든 캐시 지우기", locale: effectiveLocale),
            confirmIsDestructive: true,
            action: .clearAllCaches
        )
    }

    public func requestClear(environmentID: String, locale: Locale? = nil) {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        let fallbackLabel = SettingsL10n.pair(en: "Saved machine", ko: "저장된 기기", locale: effectiveLocale)
        let label = summary?.environments.first { $0.id == environmentID }?.label ?? fallbackLabel
        alert = SettingsDeviceAlert(
            title: SettingsL10n.pair(en: "Clear cache for \(label)?", ko: "\(label) 캐시를 지울까요?", locale: effectiveLocale),
            message: SettingsL10n.pair(
                en: "This removes offline threads, server metadata, and cached branches for this environment. The saved connection and credentials stay intact.",
                ko: "이 환경의 오프라인 스레드, 서버 메타데이터 및 캐시된 브랜치를 삭제합니다. 저장된 연결과 인증 정보는 그대로 유지됩니다.",
                locale: effectiveLocale
            ),
            cancel: GoatL10n.string(.actionCancel, locale: effectiveLocale),
            confirm: SettingsL10n.pair(en: "Clear Cache", ko: "캐시 지우기", locale: effectiveLocale),
            confirmIsDestructive: true,
            action: .clearCache(environmentID: environmentID)
        )
    }

    public func dismissAlert() { alert = nil }

    /// Takes the alert that was shown: closing it clears `alert` before its button's task runs.
    public func acceptAlert(_ shown: SettingsDeviceAlert) async {
        guard !isClearing, let action = shown.action else { return }
        dismissAlert()
        isClearing = true
        clearFailed = false
        defer { isClearing = false }
        do {
            switch action {
            case .clearAllCaches: summary = try await service.clearAll()
            case .clearCache(let environmentID): summary = try await service.clearEnvironment(environmentID)
            case .openSystemSettings: break
            }
        } catch {
            clearFailed = true
        }
    }
}
