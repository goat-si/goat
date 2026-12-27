import SwiftUI

/// One Settings row. Pages build these from the RN screen so the view cannot drift from the tested model.
public struct SettingsDeviceRow: Equatable, Identifiable, Sendable {
    public enum Kind: Equatable, Sendable {
        case toggle(isOn: Bool)
        case choice(selected: Bool)
        case button
        case value
        case destructive
    }

    public var id: String
    public var symbol: String?
    public var title: String
    public var subtitle: String?
    public var trailing: String?
    public var isDisabled: Bool
    public var kind: Kind

    public init(
        id: String, symbol: String? = nil, title: String, subtitle: String? = nil, trailing: String? = nil,
        isDisabled: Bool = false, kind: Kind
    ) {
        self.id = id
        self.symbol = symbol
        self.title = title
        self.subtitle = subtitle
        self.trailing = trailing
        self.isDisabled = isDisabled
        self.kind = kind
    }
}

/// One Settings section. The banner is the host-save error line (HostNotificationSettingsSection.tsx:142-146).
public struct SettingsDeviceSection: Equatable, Identifiable, Sendable {
    public var id: String
    public var title: String?
    public var footer: String?
    public var banner: String?
    public var rows: [SettingsDeviceRow]

    public init(id: String, title: String? = nil, footer: String? = nil, banner: String? = nil, rows: [SettingsDeviceRow]) {
        self.id = id
        self.title = title
        self.footer = footer
        self.banner = banner
        self.rows = rows
    }
}

/// Alert copy shared by notification, about, and storage confirms. RN Dialog.alert and Dialog.confirm.
public struct SettingsDeviceAlert: Equatable, Sendable {
    /// What the confirm button does. It travels with the alert, because closing the alert clears the model's copy first.
    public enum Action: Equatable, Sendable { case clearAllCaches, clearCache(environmentID: String), openSystemSettings }

    public var title: String
    public var message: String
    public var cancel: String?
    public var confirm: String?
    public var confirmIsDestructive: Bool
    public var action: Action?

    public init(title: String, message: String, cancel: String? = nil, confirm: String? = nil, confirmIsDestructive: Bool = false,
                action: Action? = nil) {
        self.title = title
        self.message = message
        self.cancel = cancel
        self.confirm = confirm
        self.confirmIsDestructive = confirmIsDestructive
        self.action = action
    }
}

/// Inset-grouped Settings list. The hub uses the same chrome (SettingsHubView.swift).
struct SettingsDeviceList: View {
    @Environment(\.goatPalette) private var palette
    let sections: [SettingsDeviceSection]
    let perform: (String) -> Void

    var body: some View {
        List {
            ForEach(sections) { section in
                Section {
                    if let banner = section.banner {
                        SettingsSectionErrorBanner(text: banner)
                            .listRowBackground(palette.card.color)
                    }
                    ForEach(section.rows) { row in
                        rowBody(row)
                            .opacity(row.isDisabled ? 0.5 : 1)
                            .listRowBackground(palette.card.color)
                            .disabled(row.isDisabled)
                    }
                } header: {
                    if let title = section.title {
                        Text(title)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .textCase(nil)
                    }
                } footer: {
                    if let footer = section.footer {
                        Text(footer)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func rowBody(_ row: SettingsDeviceRow) -> some View {
        switch row.kind {
        case .toggle(let isOn):
            Toggle(isOn: Binding(get: { isOn }, set: { _ in perform(row.id) })) {
                // P15C-05: RN draws the row icon beside the label (SettingsSwitchRow icon prop).
                HStack(spacing: 12) {
                    symbol(row.symbol)
                    copy(row, destructive: false)
                }
            }
            .tint(palette.primary.color)
        case .choice(let selected):
            Button { perform(row.id) } label: {
                HStack(spacing: 12) {
                    symbol(row.symbol)
                    // RN SettingsChoiceRow draws the description under the label (Alerts from agents).
                    copy(row, destructive: false)
                    Spacer(minLength: 8)
                    if selected {
                        Image(systemName: "checkmark")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(palette.icon.color)
                            .accessibilityHidden(true)
                    }
                }
                // P15C-06: the whole row is the press target, as RN's full-width pressable.
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(selected ? .isSelected : [])
        case .value:
            labeled(row, destructive: false, disclosure: false)
        case .button:
            Button { perform(row.id) } label: { labeled(row, destructive: false, disclosure: true) }
                .buttonStyle(.plain)
        case .destructive:
            Button { perform(row.id) } label: { labeled(row, destructive: true, disclosure: false) }
                .buttonStyle(.plain)
        }
    }

    private func labeled(_ row: SettingsDeviceRow, destructive: Bool, disclosure: Bool) -> some View {
        HStack(spacing: 12) {
            symbol(row.symbol)
            copy(row, destructive: destructive)
            Spacer(minLength: 8)
            if let trailing = row.trailing {
                Text(trailing)
                    .font(.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.trailing)
            }
            if disclosure {
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
        .contentShape(Rectangle())
    }

    private func copy(_ row: SettingsDeviceRow, destructive: Bool) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(row.title)
                .font(.body)
                .foregroundStyle(destructive ? palette.danger.color : palette.foreground.color)
            if let subtitle = row.subtitle {
                Text(subtitle)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
    }

    @ViewBuilder
    private func symbol(_ name: String?) -> some View {
        if let name {
            Image(systemName: name)
                .font(.body)
                .foregroundStyle(palette.icon.color)
                .frame(width: 24)
                .accessibilityHidden(true)
        }
    }
}

struct SettingsDeviceChrome: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let title: String

    func body(content: Content) -> some View {
        content
            .scrollContentBackground(.hidden)
            .background(palette.screen.color)
            .navigationTitle(title)
            .modifier(SettingsDeviceIOSChrome())
    }
}

struct SettingsDeviceIOSChrome: ViewModifier {
    func body(content: Content) -> some View {
        #if os(iOS)
        content
            .listStyle(.insetGrouped)
            .navigationBarTitleDisplayMode(.inline)
        #else
        content
        #endif
    }
}

extension View {
    func settingsDeviceChrome(title: String) -> some View {
        modifier(SettingsDeviceChrome(title: title))
    }

    func settingsDeviceAlert(
        _ presentedAlert: SettingsDeviceAlert?,
        dismiss: @escaping () -> Void,
        accept: @escaping (SettingsDeviceAlert) -> Void
    ) -> some View {
        alert(
            presentedAlert?.title ?? "",
            isPresented: Binding(get: { presentedAlert != nil }, set: { shown in if !shown { dismiss() } }),
            presenting: presentedAlert
        ) { presented in
            if let cancel = presented.cancel {
                Button(cancel, role: .cancel) { dismiss() }
            }
            if let confirm = presented.confirm {
                Button(confirm, role: presented.confirmIsDestructive ? .destructive : nil) { accept(presented) }
            }
            if presented.cancel == nil && presented.confirm == nil {
                Button(GoatL10n.sourceText("OK"), role: .cancel) { dismiss() }
            }
        } message: { presented in
            Text(presented.message)
        }
    }
}
/// A section's save error. RN marks it accessibilityRole="alert" (HostNotificationSettingsSection.tsx:157), so
/// VoiceOver announces it when it appears or changes (P15C-07).
struct SettingsSectionErrorBanner: View {
    @Environment(\.goatPalette) private var palette
    let text: String

    var body: some View {
        Text(text)
            .font(.footnote)
            .foregroundStyle(palette.danger.color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .onChange(of: text, initial: true) { _, message in
                AccessibilityNotification.Announcement(message).post()
            }
    }
}
