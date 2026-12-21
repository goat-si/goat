import Foundation
import Observation

/// Filter scope for Settings > Skills (`Built-in` vs `Global` vs `All`).
public enum SettingsSkillsScopeFilter: String, CaseIterable, Sendable, Hashable, Identifiable {
    case all
    case builtIn
    case global

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .all: "All"
        case .builtIn: "Built-in"
        case .global: "Global"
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
        guard let sec = client as? any GoatSecondarySettingsClientProtocol else {
            return GlobalSkillsInventorySnapshot(globalSkillsDir: "", skills: [])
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
    public let environmentLabel: String
    private let service: any SettingsSkillsServing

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

    public func rescan() async {
        guard !environmentID.isEmpty else { return }
        isLoading = true
        errorMessage = nil
        defer {
            isLoading = false
            hasLoadedOnce = true
        }
        do {
            let snapshot = try await service.rescanSkills(environmentID: environmentID, includeBuiltIn: true)
            globalSkillsDir = snapshot.globalSkillsDir
            allSkills = snapshot.skills
        } catch {
            errorMessage = Self.readableError(error, fallback: "Could not load skills from \(environmentLabel).")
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
