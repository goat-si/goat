import SwiftUI

/// Environment detail (SettingsEnvironmentDetailRouteScreen.tsx:269-400).
/// Title is the machine name (RN :270), falling back to the route title when the id is unknown.
public struct SettingsMachineDetailPage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsMachineDetailViewModel

    public init(model: SettingsMachineDetailViewModel) {
        self.model = model
    }

    public var body: some View {
        List {
            if model.isMissing {
                Section {
                    Text(model.missingCopy).font(.body).foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(Color.clear)
                }
            } else if let connection = model.connection {
                Section {
                    Button(action: model.toggleConnection) {
                        SettingsMachineRowLabel(row: connection)
                    }
                    .accessibilityLabel(connection.accessibilityLabel)
                    .listRowBackground(palette.groupedCard.color)
                    if model.connectionExpanded {
                        SettingsMachineActionRow(title: model.reconnectTitle, systemImage: "arrow.clockwise",
                                                 accessibilityLabel: model.reconnectTitle) { Task { await model.reconnect() } }
                            .listRowBackground(palette.groupedCard.color)
                        SettingsMachineActionRow(title: "Remove", systemImage: "trash", destructive: true,
                                                 accessibilityLabel: model.removeAccessibility) { model.requestRemove() }
                            .listRowBackground(palette.groupedCard.color)
                    }
                } header: {
                    Text("Connection")
                }
                if let role = model.hubRole {
                    Section {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text(role.heading).font(.body.weight(.semibold)).foregroundStyle(palette.foreground.color)
                                Spacer()
                                if role.showsBadge {
                                    Text(SettingsMachineCopy.hubBadge)
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(palette.screen.color)
                                        .padding(.horizontal, 8)
                                        .padding(.vertical, 2)
                                        .background(palette.foreground.color, in: Capsule())
                                }
                            }
                            Text(role.copy).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                            if let sleep = role.sleepNote {
                                Text(sleep).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                            }
                            if let reason = role.disabledReason {
                                Text(reason).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .listRowBackground(palette.groupedCard.color)
                    } header: {
                        Text("Hub role")
                    }
                }
                if model.showsProviders {
                    Section {
                        ForEach(model.providerSignInActions) { action in
                            SettingsMachineActionRow(title: action.title, systemImage: "person.crop.circle",
                                                     accessibilityLabel: action.title) { model.openProviderSignIn(action) }
                                .listRowBackground(palette.groupedCard.color)
                        }
                    } header: {
                        Text("Providers")
                    }
                }
                if model.showsRoutes {
                    Section {
                        ForEach(model.routes) { route in
                            HStack(spacing: 16) {
                                Image(systemName: route.symbol)
                                    .font(.body)
                                    .foregroundStyle(palette.icon.color)
                                    .frame(width: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 8) {
                                        Text(route.label).font(.body).foregroundStyle(palette.foreground.color).lineLimit(1)
                                        if route.inUse {
                                            Text("In use")
                                                .font(.caption2.weight(.semibold))
                                                .foregroundStyle(palette.statusOnline.color)
                                                .padding(.horizontal, 6)
                                                .padding(.vertical, 2)
                                                .background(palette.statusOnline.color.opacity(0.14), in: Capsule())
                                        }
                                    }
                                    if let address = route.address {
                                        Text(address).font(.subheadline).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                                    }
                                }
                            }
                            .accessibilityElement(children: .ignore)
                            .accessibilityLabel(route.accessibilityLabel)
                            .listRowBackground(palette.groupedCard.color)
                        }
                        if model.showsAddRoute {
                            SettingsMachineActionRow(title: model.addRouteTitle, systemImage: "plus",
                                                     accessibilityLabel: model.addRouteTitle, action: model.addRoute)
                                .listRowBackground(palette.groupedCard.color)
                        }
                    } header: {
                        Text("Routes")
                    }
                }
                if let error = model.actionError {
                    Section {
                        Text(error).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                            .listRowBackground(Color.clear)
                    }
                }
                if let note = model.manageNote {
                    Section {
                        Text(note).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                            .listRowBackground(Color.clear)
                    }
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .navigationTitle(model.title)
        .alert(model.removePrompt?.title ?? "", isPresented: promptPresented) {
            Button(model.removePrompt?.cancelTitle ?? "Cancel", role: .cancel) { model.cancelRemove() }
            Button(model.removePrompt?.confirmTitle ?? "Remove", role: .destructive) { Task { await model.confirmRemove() } }
        } message: {
            Text(model.removePrompt?.message ?? "")
        }
        .task(id: model.providerConnected) {
            await model.load()
            if !Task.isCancelled { await model.observeProviders() }
        }
    }

    private var promptPresented: Binding<Bool> {
        Binding(get: { model.removePrompt != nil }, set: { if !$0 { model.cancelRemove() } })
    }
}
