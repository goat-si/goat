import Observation
import SwiftUI

/// Observable model for Computer Use app grants (`list_computer_use_apps`, `revoke_computer_use_app`,
/// `resume_computer_use`), Global Skills rescan (`rescan_global_skills`), Bot Notes (`list_bot_notes`,
/// `write_bot_notes`), and Fleet Update Check (`fleet_update_check`).
@Observable
@MainActor
public final class SettingsSecondaryOpsViewModel {
    public let environmentID: String
    public let threadID: String?
    private let client: any GoatSecondarySettingsClientProtocol

    public private(set) var computerUseApps: [String] = []
    public private(set) var computerUseStopped: Bool = false
    public private(set) var globalSkills: [GlobalSkillRecord] = []
    public private(set) var globalSkillsDir: String = ""
    public private(set) var fleetUpdateCheck: FleetUpdateCheckSnapshot?
    public private(set) var isBusy = false
    public private(set) var errorMessage: String?

    public init(
        environmentID: String,
        threadID: String? = nil,
        client: any GoatSecondarySettingsClientProtocol
    ) {
        self.environmentID = environmentID
        self.threadID = threadID
        self.client = client
    }

    public func loadComputerUseApps() async {
        guard let threadID, !threadID.isEmpty else { return }
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let snap = try await client.listComputerUseApps(threadID: threadID)
            computerUseApps = snap.apps
            hydrateJSON(.computerUse, ["threadId": snap.threadID, "apps": snap.apps])
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func revokeComputerUseApp(_ app: String) async {
        guard let threadID, !threadID.isEmpty else { return }
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let snap = try await client.revokeComputerUseApp(threadID: threadID, app: app)
            computerUseApps = snap.apps
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func resumeComputerUse() async {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let state = try await client.resumeComputerUse(environmentID: environmentID)
            computerUseStopped = state.stopped
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func rescanGlobalSkills(cwd: String? = nil, includeBuiltIn: Bool? = true) async {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let inv = try await client.rescanGlobalSkills(
                environmentID: environmentID,
                threadID: threadID,
                cwd: cwd,
                includeBuiltIn: includeBuiltIn
            )
            globalSkillsDir = inv.globalSkillsDir
            globalSkills = inv.skills
            hydrateJSON(.skills, ["globalSkills": ["globalSkillsDir": inv.globalSkillsDir, "skills": inv.skills.map { ["name": $0.name, "path": $0.path, "scope": $0.scope, "enabled": $0.enabled] }]])
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func checkFleetUpdates(includeRuntimes: Bool = true, force: Bool = false) async {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let check = try await client.fleetUpdateCheck(
                environmentID: environmentID,
                includeRuntimes: includeRuntimes,
                force: force,
                hosts: ["local"]
            )
            fleetUpdateCheck = check
            hydrateJSON(.fleetUpdate, ["fleetUpdateCheck": ["checkedAt": check.checkedAt, "checkingMore": check.checkingMore]])
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func hydrateJSON(_ section: RustSettingsSection, _ object: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: object),
              let json = String(data: data, encoding: .utf8) else { return }
        _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(environmentID: environmentID, section: section, payloadJSON: json)
    }
}

/// Recessed-precision Computer Use apps & Global Skills rescan subview inside `SettingsSuite`.
public struct SettingsComputerUseAndSkillsView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: SettingsSecondaryOpsViewModel

    public init(viewModel: SettingsSecondaryOpsViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if let error = viewModel.errorMessage {
                    Text(error)
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                }

                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("COMPUTER USE APPS")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                        Spacer()
                        Button("Resume") {
                            Task { await viewModel.resumeComputerUse() }
                        }
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .disabled(viewModel.isBusy)
                    }
                    if viewModel.computerUseApps.isEmpty {
                        Text("No admitted desktop apps for this thread.")
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    } else {
                        ForEach(viewModel.computerUseApps, id: \.self) { app in
                            HStack {
                                Text(app)
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(palette.foreground.color)
                                Spacer()
                                Button("Revoke", role: .destructive) {
                                    Task { await viewModel.revokeComputerUseApp(app) }
                                }
                                .font(.footnote.weight(.medium))
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .disabled(viewModel.isBusy)
                            }
                            .padding(.horizontal, 12)
                            .background(palette.card.color)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                            )
                        }
                    }
                }

                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("GLOBAL SKILLS")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                        Spacer()
                        Button("Rescan") {
                            Task { await viewModel.rescanGlobalSkills() }
                        }
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .disabled(viewModel.isBusy)
                    }
                    if viewModel.globalSkills.isEmpty {
                        Text("Tap Rescan to load global skills from this host.")
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    } else {
                        ForEach(viewModel.globalSkills) { skill in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(skill.displayName ?? skill.name)
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(palette.foreground.color)
                                if let desc = skill.description, !desc.isEmpty {
                                    Text(desc)
                                        .font(.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .lineLimit(2)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(12)
                            .background(palette.card.color)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                            )
                        }
                    }
                }
            }
            .padding(16)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle("Apps & skills")
        .task(id: viewModel.threadID) {
            await viewModel.loadComputerUseApps()
        }
    }
}
