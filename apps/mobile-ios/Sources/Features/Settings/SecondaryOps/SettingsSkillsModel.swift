import Foundation
import Observation

/// Filter scope for Settings > Skills (`Built-in` vs `Global` vs `All`).
public enum SettingsSkillsScopeFilter: String, CaseIterable, Sendable, Hashable, Identifiable {
    case all
    case builtIn
    case global

    public var id: String { rawValue }

    public var label: String { label(locale: nil) }

    func label(locale: Locale?) -> String {
        switch self {
        case .all: GoatL10n.sourceText("All", locale: locale)
        case .builtIn: GoatL10n.sourceText("Built-in", locale: locale)
        case .global: GoatL10n.sourceText("Global", locale: locale)
        }
    }
}

/// Service boundary for listing & rescanning Built-in and Global skills on a paired host.
@MainActor
public protocol SettingsSkillsServing: AnyObject {
    func rescanSkills(environmentID: String, includeBuiltIn: Bool) async throws -> GlobalSkillsInventorySnapshot
}

/// Live `SettingsSkillsServing` backed by `GoatSecondarySettingsClientProtocol.rescanGlobalSkills`
/// and mirrored into Rust `SettingsSuiteStoreHandle`.
@MainActor
public final class LiveSettingsSkillsService: SettingsSkillsServing {
    private let client: any GoatCoreClientProtocol

    public init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    public func rescanSkills(environmentID: String, includeBuiltIn: Bool) async throws -> GlobalSkillsInventorySnapshot {
        if client is PreviewGoatCoreClient {
            return GlobalSkillsInventorySnapshot(globalSkillsDir: "", skills: [])
        }
        guard let sec = client as? any GoatSecondarySettingsClientProtocol else {
            throw GoatCoreError.rpcFailure(message: "Skills rescan is unavailable on this client.")
        }
        let inv = try await sec.rescanGlobalSkills(
            environmentID: environmentID,
            threadID: nil,
            cwd: nil,
            includeBuiltIn: includeBuiltIn
        )
        let payload: [String: Any] = [
            "globalSkills": [
                "globalSkillsDir": inv.globalSkillsDir,
                "skills": inv.skills.map {
                    ["name": $0.name, "path": $0.path, "scope": $0.scope, "enabled": $0.enabled]
                },
            ],
        ]
        if let data = try? JSONSerialization.data(withJSONObject: payload),
           let json = String(data: data, encoding: .utf8) {
            _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(
                environmentID: environmentID,
                section: .skills,
                payloadJSON: json
            )
        }
        return inv
    }
}

/// Observable state for Built-in & Global Skills listing, filtering, rescanning, and inspection.
@Observable
@MainActor
public final class SettingsSkillsModel {
    public let environmentID: String
    public private(set) var environmentLabel: String
    private let service: any SettingsSkillsServing
    private var rescanGeneration: UInt64 = 0

    public private(set) var globalSkillsDir: String = ""
    public private(set) var allSkills: [GlobalSkillRecord] = []
    public private(set) var isLoading = false
    public private(set) var hasLoadedOnce = false
    public private(set) var errorMessage: String?
    public var scopeFilter: SettingsSkillsScopeFilter = .all
    public var searchQuery: String = ""
    public private(set) var inspectedSkill: GlobalSkillRecord?

    public init(
        environmentID: String,
        environmentLabel: String,
        service: any SettingsSkillsServing
    ) {
        self.environmentID = environmentID
        self.environmentLabel = environmentLabel
        self.service = service
    }

    public static func isBuiltInScope(_ scope: String) -> Bool {
        let normalized = scope.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return normalized == "built_in" || normalized == "builtin" || normalized == "built-in"
    }

    public var builtInSkills: [GlobalSkillRecord] {
        allSkills.filter { Self.isBuiltInScope($0.scope) }
    }

    public var globalSkills: [GlobalSkillRecord] {
        allSkills.filter { !Self.isBuiltInScope($0.scope) }
    }

    public var filteredSkills: [GlobalSkillRecord] {
        let scoped: [GlobalSkillRecord] = switch scopeFilter {
        case .all: allSkills
        case .builtIn: builtInSkills
        case .global: globalSkills
        }
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return scoped }
        return scoped.filter { skill in
            let haystack = [
                skill.displayName,
                skill.name,
                skill.slug,
                skill.description,
                skill.pluginName,
                skill.scope,
                skill.path,
            ]
                .compactMap { $0 }
                .joined(separator: " ")
            return haystack.localizedStandardContains(query)
        }
    }

    public func updateEnvironmentLabel(_ label: String) {
        let trimmed = label.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        environmentLabel = trimmed
    }

    public func rescan() async {
        guard !environmentID.isEmpty else { return }
        rescanGeneration &+= 1
        let generation = rescanGeneration
        isLoading = true
        errorMessage = nil
        do {
            let snapshot = try await service.rescanSkills(environmentID: environmentID, includeBuiltIn: true)
            guard generation == rescanGeneration else { return }
            globalSkillsDir = snapshot.globalSkillsDir
            allSkills = snapshot.skills
        } catch {
            guard generation == rescanGeneration else { return }
            errorMessage = Self.readableError(error, fallback: "Could not load skills from \(environmentLabel).")
        }
        if generation == rescanGeneration {
            isLoading = false
            hasLoadedOnce = true
        }
    }

    public func inspect(_ skill: GlobalSkillRecord) {
        inspectedSkill = skill
    }

    public func dismissInspection() {
        inspectedSkill = nil
    }

    private static func readableError(_ error: any Error, fallback: String) -> String {
        if case let .rpcFailure(message) = error as? GoatCoreError {
            let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return trimmed }
        }
        let desc = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return desc.isEmpty ? fallback : desc
    }
}
