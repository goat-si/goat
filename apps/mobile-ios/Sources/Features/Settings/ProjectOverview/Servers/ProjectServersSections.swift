import SwiftUI

/// The local servers of each shown checkout.
struct ProjectServersSections: View {
    @Environment(\.goatPalette) private var palette
    let servers: ProjectServersPageModel

    var body: some View {
        ForEach(servers.entries.filter { !$0.model.isHidden }) { entry in
            Section(ProjectServersText.title(place: servers.entries.count > 1 ? entry.checkout.place : nil)) {
                content(entry).listRowBackground(palette.groupedCard.color)
            }
        }
    }

    @ViewBuilder
    private func content(_ entry: ProjectServersPageModel.Entry) -> some View {
        let model = entry.model
        if let page = model.page {
            if page.servers.isEmpty {
                Text(ProjectServersText.empty()).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            }
            ForEach(page.servers) { server in
                Button { Task { await model.show(server.id) } } label: { ProjectServerRow(server: server) }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("project-server-\(server.id)")
            }
            // The open sheet shows it beside the step that caused it.
            if let problem = model.problem, model.openServer == nil { SettingsSectionErrorBanner(text: problem) }
            footer(entry, page: page)
        } else if let problem = model.problem, !model.isLoading {
            VStack(alignment: .leading, spacing: 8) {
                SettingsSectionErrorBanner(text: problem)
                Button(ProjectServersText.retry()) { Task { await model.refresh() } }.buttonStyle(.settingsRowAction)
            }
        } else {
            Text(ProjectServersText.loading()).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
        }
    }

    private func footer(_ entry: ProjectServersPageModel.Entry, page: ProjectServersPage) -> some View {
        let model = entry.model
        return HStack(spacing: 8) {
            if page.readOnly {
                Text(ProjectServersText.readOnly()).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
            } else {
                GoatSecondaryButton(ProjectServersText.stopAll(), isDisabled: !page.canStopAll || model.isBusy) { model.stopAll() }
                    .accessibilityIdentifier("project-servers-stop-all")
            }
            Spacer(minLength: 8)
            ProjectServerIconButton(symbol: "arrow.clockwise", label: ProjectServersText.refresh(), isDisabled: model.isLoading || model.isBusy) {
                Task { await model.refresh() }
            }
        }
        // Two buttons in one row of a list. Without a style the row itself would press both.
        .buttonStyle(.borderless)
    }
}

private struct ProjectServerRow: View {
    @Environment(\.goatPalette) private var palette
    let server: ProjectServerItem

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(server.name).font(.body.weight(.medium)).foregroundStyle(palette.foreground.color).lineLimit(1)
                ProjectServerStatus(server: server)
                if let address = server.address {
                    Text(address).font(.footnote.monospaced()).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if server.keepRunning {
                Text(ProjectServersText.kept())
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 9)
                    .padding(.vertical, 4)
                    .background(palette.recessedTray.color, in: Capsule())
            }
            Image(systemName: "chevron.right")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// The dot repeats what the word says, so nothing depends on seeing its color.
struct ProjectServerStatus: View {
    @Environment(\.goatPalette) private var palette
    let server: ProjectServerItem

    private var dot: GoatHexColor {
        switch server.tone {
        case "live": palette.statusOnline
        case "busy": palette.attention
        case "failed": palette.danger
        default: palette.iconMuted
        }
    }

    var body: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(dot.color)
                .frame(width: GoatTokens.Layout.attentionDotSize, height: GoatTokens.Layout.attentionDotSize)
                .accessibilityHidden(true)
            Text(ProjectServersText.status(server.status))
                .font(.subheadline)
                .foregroundStyle((server.tone == "failed" ? palette.foreground : palette.foregroundMuted).color)
        }
    }
}

struct ProjectServerIconButton: View {
    @Environment(\.goatPalette) private var palette
    let symbol: String
    let label: String
    let isDisabled: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .foregroundStyle((isDisabled ? palette.iconMuted : palette.foreground).color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .disabled(isDisabled)
        .accessibilityLabel(label)
    }
}

/// Loads the servers of the shown checkouts, and presents the open one and the question before all of them are stopped.
struct ProjectServersPresentation: ViewModifier {
    let overview: SettingsProjectOverviewModel
    let servers: ProjectServersPageModel

    private var checkouts: [ProjectServersPageModel.Checkout] {
        let members = overview.selectedMembers
        return members.map { member -> ProjectServersPageModel.Checkout in
            let environment = overview.environment(for: member.environmentID)
            let computer = environment?.label ?? ""
            let sharesComputer = members.count { $0.environmentID == member.environmentID } > 1
            let isConnected = environment?.isConnected == true
            return ProjectServersPageModel.Checkout(
                environmentID: member.environmentID, projectID: member.projectID, computer: computer,
                place: sharesComputer ? "\(computer) (\(member.workspaceRoot))" : computer,
                access: ProjectServersAccess(
                    canOperate: isConnected && environment?.canOperate == true,
                    canWriteSettings: isConnected && environment?.canWriteSettings == true
                )
            )
        }
    }

    func body(content: Content) -> some View {
        content
            .task(id: checkouts) { await servers.follow(checkouts, client: overview.client) }
            .onReceive(NotificationCenter.default.publisher(for: .goatProjectServersDidChange)) { change in
                guard checkouts.contains(where: { $0.environmentID == change.object as? String }) else { return }
                Task { await servers.follow(checkouts, client: overview.client) }
            }
            .sheet(item: Binding(get: { servers.openEntry }, set: { if $0 == nil { servers.openEntry?.model.close() } })) { entry in
                ProjectServerSheet(model: entry.model, computer: entry.checkout.computer)
            }
            .modifier(ProjectServerPromptAlert(model: stopping?.model, place: stopping?.checkout.place ?? ""))
    }

    /// The other questions belong to the sheet.
    private var stopping: ProjectServersPageModel.Entry? { servers.entries.first { $0.model.prompt == .stopAll } }
}

/// The question before a step. Only the steps that end something are red.
struct ProjectServerPromptAlert: ViewModifier {
    let model: ProjectServersModel?
    /// The computer, and the folder for the question about all servers when one computer holds several checkouts.
    let place: String

    func body(content: Content) -> some View {
        content.alert(
            model?.prompt.map(ProjectServersText.promptTitle) ?? "",
            isPresented: Binding(get: { model?.prompt != nil }, set: { if !$0 { model?.prompt = nil } }),
            presenting: model?.prompt
        ) { prompt in
            Button(ProjectServersText.promptConfirm(prompt), role: isEnd(prompt) ? .destructive : nil) {
                Task { await model?.agree(to: prompt) }
            }
            Button(ProjectServersText.cancel(), role: .cancel) {}
        } message: { prompt in
            Text(ProjectServersText.promptBody(prompt, place: place))
        }
    }

    private func isEnd(_ prompt: ProjectServersModel.Prompt) -> Bool {
        if case .keep = prompt { false } else { true }
    }
}
