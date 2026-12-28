import SwiftUI

/// Account, repository, model and effort, one menu each. A row without a choice stays in its place and says why.
struct CloudStartChoices: View {
    @Environment(\.goatPalette) private var palette
    let model: CloudStartModel
    let form: CloudStartForm

    var body: some View {
        VStack(spacing: 0) {
            accountRow
            divider
            if model.isHandoff {
                CloudStartRow(label: CloudStartText.repository(), value: Self.short(model.place?.repository ?? ""), hasMenu: false)
                divider
                CloudStartRow(label: CloudStartText.branch(), value: model.place?.branch ?? CloudStartText.defaultBranch(), hasMenu: false)
            } else {
                repositoryRow
            }
            divider
            modelRow
            divider
            effortRow
        }
        .modifier(CloudStartCard(padding: 0))
    }

    private var divider: some View {
        Rectangle()
            .fill(palette.border.color)
            .frame(height: GoatTokens.Layout.hairlineWidth)
            .padding(.leading, GoatTokens.Layout.cardPadding)
    }

    private var accountRow: some View {
        Menu {
            ForEach(providers, id: \.self) { provider in
                Section(provider) {
                    ForEach(form.accounts.filter { $0.provider == provider }) { account in
                        choice(account.name, detail: CloudStartText.standing(account.standing), isOn: form.choice.account == account.ref) {
                            .account(account.ref)
                        }
                        .disabled(!account.available)
                    }
                }
            }
        } label: {
            CloudStartRow(
                label: CloudStartText.account(), value: form.account.map { $0.provider + " · " + $0.name } ?? CloudStartText.chooseAccount(),
                glyph: form.account?.driver, isGone: form.problem == "account_gone" || form.problem == "account_closed"
            )
        }
        .accessibilityIdentifier("cloud-start-account")
    }

    /// In the order of the computer.
    private var providers: [String] {
        form.accounts.reduce(into: []) { names, account in
            if !names.contains(account.provider) { names.append(account.provider) }
        }
    }

    private var repositoryRow: some View {
        Menu {
            Toggle(CloudStartText.noRepository(), isOn: Binding(get: { model.place == nil }, set: { _ in work(in: nil) }))
            ForEach(model.projects) { project in
                Toggle(isOn: Binding(get: { model.place?.repository == project.repository }, set: { _ in work(in: project.repository) })) {
                    Text(project.title)
                    Text(Self.short(project.repository))
                }
            }
        } label: {
            CloudStartRow(
                label: CloudStartText.repository(), value: model.place.map { Self.short($0.repository) } ?? CloudStartText.noRepository(),
                isEnabled: !model.projects.isEmpty
            )
        }
        .disabled(model.projects.isEmpty)
        .accessibilityIdentifier("cloud-start-repository")
    }

    private func work(in repository: String?) {
        Task { await model.work(in: repository.map { CloudStartPlace(repository: $0) }) }
    }

    private var modelRow: some View {
        Menu {
            choice(CloudStartText.byDefault(), isOn: form.choice.model == nil) { .model(nil) }
            ForEach(form.models) { entry in
                choice(entry.label, isOn: form.choice.model?.id == entry.id) { .model(entry.id) }
            }
        } label: {
            CloudStartRow(
                label: CloudStartText.model(), value: form.choice.model?.label ?? CloudStartText.byDefault(), isEnabled: form.account != nil,
                isGone: form.problem == "model_gone"
            )
        }
        .disabled(form.account == nil)
        .accessibilityIdentifier("cloud-start-model")
    }

    private var effortRow: some View {
        // An effort that is gone can still be changed back to the default.
        let isOpen = form.effortState == "choose" || form.problem == "effort_gone"
        return Menu {
            choice(CloudStartText.byDefault(), isOn: form.choice.effort == nil) { .effort(nil) }
            ForEach(form.efforts) { effort in
                choice(effort.label, isOn: form.choice.effort == effort.value) { .effort(effort.value) }
            }
        } label: {
            CloudStartRow(label: CloudStartText.effort(), value: effortValue, isEnabled: isOpen, isGone: form.problem == "effort_gone")
        }
        .disabled(!isOpen)
        .accessibilityIdentifier("cloud-start-effort")
    }

    private var effortValue: String {
        if form.problem == "effort_gone" { return form.unavailable ?? "" }
        if form.problem == "model_gone" { return CloudStartText.needsModel() }
        return switch form.effortState {
        case "choose": form.efforts.first { $0.value == form.choice.effort }?.label ?? CloudStartText.byDefault()
        case "needs_model": CloudStartText.needsModel()
        default: CloudStartText.noEfforts()
        }
    }

    /// A menu row with a check mark. Choosing the one that is on keeps it.
    private func choice(_ title: String, detail: String? = nil, isOn: Bool, change: @escaping () -> CloudStartChange) -> some View {
        Toggle(isOn: Binding(get: { isOn }, set: { _ in if !isOn { Task { await model.change(change()) } } })) {
            Text(title)
            if let detail { Text(detail) }
        }
    }

    /// Every repository here is on GitHub or cannot be used, so the host only takes room.
    static func short(_ repository: String) -> String {
        repository.hasPrefix("github.com/") ? String(repository.dropFirst("github.com/".count)) : repository
    }
}

/// The label and the chosen value. With large text the value goes under the label.
struct CloudStartRow: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    let value: String
    var glyph: String?
    var hasMenu = true
    var isEnabled = true
    var isGone = false

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) {
                name
                Spacer(minLength: 0)
                chosen(lines: 1)
            }
            VStack(alignment: .leading, spacing: 4) {
                name
                chosen(lines: 3)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, GoatTokens.Layout.cardPadding)
        .padding(.vertical, 8)
        .frame(minHeight: 50)
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
        .accessibilityValue(value)
    }

    private var name: some View {
        Text(label).font(.body).foregroundStyle(palette.foreground.color).lineLimit(1)
    }

    private func chosen(lines: Int) -> some View {
        HStack(spacing: 6) {
            if let glyph { GoatProviderGlyph(provider: glyph, size: 16).foregroundStyle(palette.foreground.color) }
            Text(value)
                .font(.body)
                .foregroundStyle(isGone ? palette.danger.color : palette.foregroundMuted.color)
                .lineLimit(lines)
                .multilineTextAlignment(.leading)
            if hasMenu {
                Image(systemName: "chevron.up.chevron.down")
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .opacity(isEnabled ? 1 : 0)
            }
        }
    }
}
