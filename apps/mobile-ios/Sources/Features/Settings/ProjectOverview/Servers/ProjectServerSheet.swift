import SwiftUI

/// One server: where it runs, its steps and the end of its output.
struct ProjectServerSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    let model: ProjectServersModel
    let computer: String

    var body: some View {
        NavigationStack {
            ScrollView {
                if let server = model.openServer {
                    ProjectServerDetails(model: model, server: server, computer: computer)
                        .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(model.openServer?.name ?? "")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(ProjectServersText.close()) { dismiss() }
                }
            }
        }
        .modifier(ProjectServerPromptAlert(model: model, place: computer))
    }
}

struct ProjectServerDetails: View {
    @Environment(\.goatPalette) private var palette
    let model: ProjectServersModel
    let server: ProjectServerItem
    let computer: String
    @State private var isCopied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            summary
            if let problem = model.problem { SettingsSectionErrorBanner(text: problem) }
            if let url = server.url, let address = server.address { addressRow(url: url, address: address) }
            steps
            ProjectServerOutputView(model: model)
            if let remove = server.action("remove") {
                GoatSecondaryButton(
                    ProjectServersText.remove(), isDestructive: true, isFullWidth: true, isDisabled: !remove.available || model.isBusy
                ) { Task { await model.choose(remove, for: server) } }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var summary: some View {
        VStack(alignment: .leading, spacing: 4) {
            ProjectServerStatus(server: server)
            if let reason = ProjectServersText.reason(server.reason, exitCode: server.exitCode) {
                Text(reason).font(.body).foregroundStyle(palette.foreground.color)
            }
            Text(server.command).font(.footnote.monospaced()).foregroundStyle(palette.foreground.color).textSelection(.enabled)
            Text(server.cwd).font(.footnote.monospaced()).foregroundStyle(palette.foregroundMuted.color).textSelection(.enabled)
            if let memory = server.memoryMib {
                Text(ProjectServersText.memory(memory)).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    /// The address belongs to the computer, so there is no way to open it here.
    private func addressRow(url: String, address: String) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(address).font(.footnote.monospaced()).foregroundStyle(palette.foreground.color)
                Text(ProjectServersText.onlyThere(computer))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            GoatSecondaryButton(isCopied ? ProjectServersText.copied() : ProjectServersText.copyURL()) {
                GoatSecurePasteboard.copy(url, sensitivity: .standard)
                isCopied = true
            }
        }
        .onChange(of: url) { isCopied = false }
    }

    private var steps: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                step("restart", title: ProjectServersText.restart())
                step("stop", title: ProjectServersText.stop())
            }
            VStack(spacing: 0) {
                keepToggle.padding(.horizontal, 16).padding(.vertical, 10)
                if let reset = server.action("open") {
                    Divider()
                    resetRow(reset)
                }
            }
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            if let footer {
                Text(footer).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    private var footer: String? {
        if model.page?.readOnly == true { return ProjectServersText.readOnly() }
        return server.canKeep ? nil : ProjectServersText.keepNotAllowed()
    }

    @ViewBuilder
    private func step(_ name: String, title: String) -> some View {
        if let action = server.action(name) {
            GoatSecondaryButton(title, isFullWidth: true, isDisabled: !action.available || model.isBusy) {
                Task { await model.choose(action, for: server) }
            }
        }
    }

    private var keepToggle: some View {
        Toggle(isOn: Binding(
            get: { server.keepRunning }, set: { keep in Task { await model.setKeepRunning(keep, for: server) } }
        )) {
            label(ProjectServersText.keepRunning(), detail: ProjectServersText.keepDetail())
        }
        .disabled(!server.canKeep || model.isBusy)
    }

    private func resetRow(_ action: ProjectServerItem.Action) -> some View {
        let isDisabled = !action.available || model.isBusy
        return Button { Task { await model.choose(action, for: server) } } label: {
            label(
                ProjectServersText.resetIdle(),
                detail: model.isIdleReset ? ProjectServersText.idleWasReset() : ProjectServersText.resetIdleDetail()
            )
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .opacity(isDisabled ? 0.5 : 1)
    }

    private func label(_ title: String, detail: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.body).foregroundStyle(palette.foreground.color)
            Text(detail)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

private struct ProjectServerOutputView: View {
    @Environment(\.goatPalette) private var palette
    let model: ProjectServersModel

    private var text: String { model.output?.text ?? "" }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 0) {
                Text(ProjectServersText.output())
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                ProjectServerIconButton(symbol: "doc.on.doc", label: ProjectServersText.copyOutput(), isDisabled: text.isEmpty) {
                    GoatSecurePasteboard.copy(text)
                }
                ProjectServerIconButton(
                    symbol: "arrow.clockwise", label: ProjectServersText.refreshOutput(), isDisabled: model.isReadingOutput
                ) { Task { await model.readOutput() } }
            }
            if let problem = model.outputProblem { SettingsSectionErrorBanner(text: problem) }
            if model.output?.isCut == true {
                Text(ProjectServersText.outputCut()).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
            }
            ScrollView {
                content.frame(maxWidth: .infinity, alignment: .leading).padding(12)
            }
            // The newest line is what a person looks for.
            .defaultScrollAnchor(.bottom, for: .initialOffset)
            .defaultScrollAnchor(.bottom, for: .sizeChanges)
            .frame(height: 240)
            .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .accessibilityIdentifier("project-server-output")
        }
    }

    @ViewBuilder
    private var content: some View {
        if !text.isEmpty {
            Text(text).font(.footnote.monospaced()).foregroundStyle(palette.foreground.color).textSelection(.enabled)
        } else if model.output != nil {
            Text(ProjectServersText.noOutput()).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
        } else if model.isReadingOutput {
            Text(ProjectServersText.readingOutput()).font(.footnote).foregroundStyle(palette.foregroundMuted.color)
        }
    }
}
