import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Connected upstream model source advertised by a multi-source provider runtime (e.g., Aside).
public struct ComposerProviderModelSource: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let status: String?
    public let remainingPercent: Int?
    public let available: Bool

    public init(
        id: String,
        label: String,
        status: String? = nil,
        remainingPercent: Int? = nil,
        available: Bool = true
    ) {
        self.id = id
        self.label = label
        self.status = status
        self.remainingPercent = remainingPercent
        self.available = available
    }
}

/// Thin Swift bridge over `goat2_client_core::thread_control::provider_sources` (via UniFFI when linked,
/// with a 1:1 deterministic fallback for host-only SwiftPM test targets without the xcframework).
public enum ComposerProviderSourceResolver {
    private static let maxSources = 64

    /// Parses wire `probe["providerSources"]`, dropping malformed entries and deduplicating case-insensitively.
    public static func parse(_ raw: Any?) -> [ComposerProviderModelSource] {
        guard let list = raw as? [[String: Any]], !list.isEmpty else { return [] }
        var out: [ComposerProviderModelSource] = []
        var seen = Set<String>()
        for item in list {
            guard out.count < maxSources else { break }
            guard let id = trimmed(item["id"] as? String),
                  let label = trimmed(item["label"] as? String),
                  seen.insert(id.lowercased()).inserted else { continue }
            let status = trimmed(item["status"] as? String)
            let percent = parsePercent(item["remainingPercent"])
            let available = (item["available"] as? Bool) ?? true
            out.append(ComposerProviderModelSource(
                id: id,
                label: label,
                status: status,
                remainingPercent: percent,
                available: available
            ))
        }
        return out
    }

    public static func brandDriver(for source: ComposerProviderModelSource) -> String? {
        #if canImport(GoatClientCore)
        do {
            return try GoatClientCore.providerSourceBrandDriver(sourceId: source.id, sourceLabel: source.label)
        } catch {}
        #endif
        for raw in [source.id, source.label] {
            let token = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            guard !token.isEmpty else { continue }
            if token == "aside" || token.hasPrefix("aside ") || token.hasPrefix("aside-") { return "aside" }
            if token == "anthropic" || token == "claude" || token == "claude-code" || token.contains("claude") { return "claudeAgent" }
            if token == "openai" || token == "openai-codex" || token == "opencodex" || token == "chatgpt" || token == "codex" { return "codex" }
            if token == "google" || token == "gemini" || token == "antigravity" || token.contains("gemini") { return "antigravity" }
            if token == "grok" || token == "xai" || token == "x.ai" { return "grok" }
            if token == "cursor" { return "cursor" }
            if token == "opencode" { return "opencode" }
        }
        return nil
    }

    public static func source(
        for model: ComposerModelOption,
        in sources: [ComposerProviderModelSource]
    ) -> ComposerProviderModelSource? {
        guard !sources.isEmpty else { return nil }
        #if canImport(GoatClientCore)
        let ffiSources = sources.map(toFFI)
        let ffiModel = FfiProviderSourceModelRef(id: model.id, subProvider: model.subProvider)
        do {
            return try GoatClientCore.providerSourceForModel(sources: ffiSources, model: ffiModel).map(fromFFI)
        } catch {}
        #endif
        return sources.first { matches(model: model, source: $0) }
    }

    public static func resolveAndFilter(
        sources: [ComposerProviderModelSource],
        models: [ComposerModelOption],
        selectedModelID: String?,
        selectedSourceID: String?
    ) -> (activeSource: ComposerProviderModelSource?, visibleModels: [ComposerModelOption]) {
        guard !sources.isEmpty else { return (nil, models) }
        #if canImport(GoatClientCore)
        let ffiSources = sources.map(toFFI)
        let ffiModels = models.map { FfiProviderSourceModelRef(id: $0.id, subProvider: $0.subProvider) }
        if let selection = try? GoatClientCore.providerSourceResolveAndFilter(
            sources: ffiSources,
            models: ffiModels,
            selectedModelId: selectedModelID,
            selectedSourceId: selectedSourceID
        ) {
            let visibleIDs = Set(selection.visibleModelIds)
            let filtered = models.filter { visibleIDs.contains($0.id) }
            return (selection.activeSource.map(fromFFI), filtered)
        }
        #endif
        guard let active = resolveActiveSource(
            sources: sources,
            models: models,
            selectedModelID: selectedModelID,
            selectedSourceID: selectedSourceID
        ) else {
            return (nil, models)
        }
        let filtered = models.filter { matches(model: $0, source: active) }
        let hasMetadata = models.contains { model in
            trimmed(model.subProvider) != nil || sources.contains { matches(model: model, source: $0) }
        }
        let visible = (!filtered.isEmpty || !active.available || hasMetadata) ? filtered : models
        return (active, visible)
    }

    // MARK: - Private helpers

    private static func matches(model: ComposerModelOption, source: ComposerProviderModelSource) -> Bool {
        let sourceID = source.id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let sourceLabel = source.label.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if let sub = trimmed(model.subProvider)?.lowercased(),
           (!sourceLabel.isEmpty && sub == sourceLabel) || (!sourceID.isEmpty && sub == sourceID) {
            return true
        }
        guard !sourceID.isEmpty else { return false }
        return model.id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().hasPrefix("\(sourceID)/")
    }

    private static func resolveActiveSource(
        sources: [ComposerProviderModelSource],
        models: [ComposerModelOption],
        selectedModelID: String?,
        selectedSourceID: String?
    ) -> ComposerProviderModelSource? {
        let hasAnyAvailable = sources.contains(where: \.available)
        if let wanted = trimmed(selectedSourceID),
           let explicit = sources.first(where: { $0.id.trimmingCharacters(in: .whitespacesAndNewlines) == wanted }),
           explicit.available || !hasAnyAvailable {
            return explicit
        }
        if let selectedSlug = trimmed(selectedModelID) {
            if let model = models.first(where: { $0.id.trimmingCharacters(in: .whitespacesAndNewlines) == selectedSlug }),
               let matched = sources.first(where: { matches(model: model, source: $0) }),
               matched.available || !hasAnyAvailable {
                return matched
            }
            let slugLower = selectedSlug.lowercased()
            if let byPrefix = sources.first(where: {
                let id = $0.id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                return !id.isEmpty && slugLower.hasPrefix("\(id)/")
            }), byPrefix.available || !hasAnyAvailable {
                return byPrefix
            }
        }
        return sources.first(where: \.available) ?? sources.first
    }

    private static func trimmed(_ raw: String?) -> String? {
        guard let value = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
        return value
    }

    private static func parsePercent(_ raw: Any?) -> Int? {
        guard let num = raw as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID() else { return nil }
        let value = num.doubleValue
        guard value.isFinite else { return nil }
        return min(100, max(0, Int(value.rounded())))
    }

    #if canImport(GoatClientCore)
    private static func toFFI(_ source: ComposerProviderModelSource) -> FfiProviderModelSource {
        FfiProviderModelSource(
            id: source.id,
            label: source.label,
            status: source.status,
            remainingPercent: source.remainingPercent.map { UInt8(min(100, max(0, $0))) },
            available: source.available
        )
    }

    private static func fromFFI(_ source: FfiProviderModelSource) -> ComposerProviderModelSource {
        ComposerProviderModelSource(
            id: source.id,
            label: source.label,
            status: source.status,
            remainingPercent: source.remainingPercent.map(Int.init),
            available: source.available
        )
    }
    #endif
}
