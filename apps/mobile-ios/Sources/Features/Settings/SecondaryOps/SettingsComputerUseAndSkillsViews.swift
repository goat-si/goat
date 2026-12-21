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
    public private(set) var isLoadingComputerUseApps = false
    public private(set) var isLoadingGlobalSkills = false
    public private(set) var isResumingComputerUse = false
    public private(set) var isCheckingFleetUpdates = false
    public private(set) var revokingApps: Set<String> = []
    public private(set) var computerUseError: String?
    public private(set) var globalSkillsError: String?
    public private(set) var fleetUpdateError: String?

    public var isBusy: Bool {
        isLoadingComputerUseApps || isLoadingGlobalSkills || isResumingComputerUse
            || isCheckingFleetUpdates || !revokingApps.isEmpty
    }

    public var errorMessage: String? {
        computerUseError ?? globalSkillsError ?? fleetUpdateError
    }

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
        isLoadingComputerUseApps = true
        computerUseError = nil
        defer { isLoadingComputerUseApps = false }
        do {
            let snap = try await client.listComputerUseApps(threadID: threadID)
            computerUseApps = snap.apps
            hydrateJSON(.computerUse, ["threadId": snap.threadID, "apps": snap.apps])
        } catch {
            computerUseError = error.localizedDescription
        }
    }

    public func revokeComputerUseApp(_ app: String) async {
        guard let threadID, !threadID.isEmpty else { return }
        guard revokingApps.insert(app).inserted else { return }
        computerUseError = nil
        defer { revokingApps.remove(app) }
        do {
            let snap = try await client.revokeComputerUseApp(threadID: threadID, app: app)
            computerUseApps = snap.apps
        } catch {
            computerUseError = error.localizedDescription
        }
    }

    public func resumeComputerUse() async {
        guard !isResumingComputerUse else { return }
        isResumingComputerUse = true
        computerUseError = nil
        defer { isResumingComputerUse = false }
        do {
            let state = try await client.resumeComputerUse(environmentID: environmentID)
            computerUseStopped = state.stopped
        } catch {
            computerUseError = error.localizedDescription
        }
    }

    public func rescanGlobalSkills(cwd: String? = nil, includeBuiltIn: Bool? = true) async {
        isLoadingGlobalSkills = true
        globalSkillsError = nil
        defer { isLoadingGlobalSkills = false }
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
            globalSkillsError = error.localizedDescription
        }
    }

    public func checkFleetUpdates(includeRuntimes: Bool = true, force: Bool = false) async {
        isCheckingFleetUpdates = true
        fleetUpdateError = nil
        defer { isCheckingFleetUpdates = false }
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
            fleetUpdateError = error.localizedDescription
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
    @Environment(\.locale) private var locale
    @Bindable public var viewModel: SettingsSecondaryOpsViewModel

    public init(viewModel: SettingsSecondaryOpsViewModel) {
        self.viewModel = viewModel
    }

    private var isKorean: Bool {
        GoatL10n.isKoreanLocale(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                computerUseSection
                globalSkillsSection
            }
            .padding(16)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle(isKorean ? "앱 및 스킬" : "Apps & skills")
        .task(id: "\(viewModel.environmentID)|\(viewModel.threadID ?? "")") {
            async let appsTask: Void = viewModel.loadComputerUseApps()
            async let skillsTask: Void = viewModel.rescanGlobalSkills()
            _ = await (appsTask, skillsTask)
        }
    }

    private var computerUseSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(isKorean ? "컴퓨터 조작 앱" : "COMPUTER USE APPS")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer()
                Button(isKorean ? "재개" : "Resume") {
                    Task { await viewModel.resumeComputerUse() }
                }
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .trailing)
                .contentShape(Rectangle())
                .disabled(viewModel.isResumingComputerUse)
            }

            if viewModel.computerUseStopped {
                Text(isKorean ? "컴퓨터 조작이 일시 중지되었습니다. 재개하여 다시 허용할 수 있습니다." : "Computer use is currently paused. Tap Resume to allow it again.")
                    .font(.footnote)
                    .foregroundStyle(palette.warning.color)
            }

            if let error = viewModel.computerUseError {
                sectionErrorRow(message: error) {
                    Task { await viewModel.loadComputerUseApps() }
                }
            }

            if viewModel.threadID == nil {
                Text(isKorean ? "스레드별 허용 앱은 스레드 메뉴에서 확인할 수 있습니다." : "Open Computer use history from a thread to review admitted apps.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else if viewModel.isLoadingComputerUseApps && viewModel.computerUseApps.isEmpty {
                HStack(spacing: 8) {
                    ProgressView()
                    Text(isKorean ? "허용된 앱 불러오는 중…" : "Loading admitted apps…")
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            } else if viewModel.computerUseApps.isEmpty {
                Text(isKorean ? "이 스레드에 허용된 데스크톱 앱이 없습니다." : "No admitted desktop apps for this thread.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                ForEach(viewModel.computerUseApps, id: \.self) { app in
                    HStack {
                        Text(app)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                        Spacer()
                        Button(isKorean ? "해제" : "Revoke", role: .destructive) {
                            Task { await viewModel.revokeComputerUseApp(app) }
                        }
                        .font(.footnote.weight(.medium))
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .trailing)
                        .contentShape(Rectangle())
                        .disabled(viewModel.revokingApps.contains(app))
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
    }

    private var globalSkillsSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(isKorean ? "전역 스킬" : "GLOBAL SKILLS")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer()
                Button(isKorean ? "다시 스캔" : "Rescan") {
                    Task { await viewModel.rescanGlobalSkills() }
                }
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .trailing)
                .contentShape(Rectangle())
                .disabled(viewModel.isLoadingGlobalSkills)
            }

            if let error = viewModel.globalSkillsError {
                sectionErrorRow(message: error) {
                    Task { await viewModel.rescanGlobalSkills() }
                }
            }

            if viewModel.isLoadingGlobalSkills && viewModel.globalSkills.isEmpty {
                HStack(spacing: 8) {
                    ProgressView()
                    Text(isKorean ? "전역 스킬 스캔 중…" : "Scanning global skills…")
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            } else if viewModel.globalSkills.isEmpty {
                Text(isKorean ? "다시 스캔을 눌러 호스트의 전역 스킬을 불러오세요." : "Tap Rescan to load global skills from this host.")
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

    private func sectionErrorRow(message: String, onRetry: @escaping () -> Void) -> some View {
        HStack(spacing: 8) {
            Text(message)
                .font(.footnote)
                .foregroundStyle(palette.danger.color)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(isKorean ? "다시 시도" : "Retry", action: onRetry)
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .trailing)
                .contentShape(Rectangle())
        }
    }
}
