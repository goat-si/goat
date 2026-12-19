import SwiftUI

/// apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:198-310 and MemoryV2Screen.tsx:260-262,974-991.
public struct SettingsMemoryRouteView: View {
    @Bindable var model: SettingsMemoryRouteViewModel
    let canOpen: @MainActor (SettingsRouteName) -> Bool
    let onOpen: @MainActor (SettingsRouteRequest) -> Void
    let machines: (@MainActor () -> [SettingsMachineRecord])?

    public init(model: SettingsMemoryRouteViewModel, canOpen: @escaping @MainActor (SettingsRouteName) -> Bool,
                onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void,
                machines: (@MainActor () -> [SettingsMachineRecord])? = nil) {
        self.model = model
        self.canOpen = canOpen
        self.onOpen = onOpen
        self.machines = machines
    }

    public var body: some View {
        snapshotContent
            .task { await model.load() }
            .onChange(of: machines?() ?? model.machines) { _, updated in
                Task { await model.updateMachines(updated) }
            }
            .onDisappear { model.stop() }
    }

    /// The stable page content is also used by the opt-in snapshot harness.
    var snapshotContent: some View {
        SettingsInsetList(title: "Memory") {
            switch model.state {
            case .chooser:
                Section {
                    ForEach(model.chooserMachines) { machine in
                        Button { onOpen(SettingsMemoryRouteActions.openMemory(environmentID: machine.id)) } label: {
                            Label("Memory · \(machine.label)", systemImage: "book")
                        }
                    }
                    if let message = model.errorMessage {
                        Text(message)
                        Button("Try again") { Task { await model.load() } }
                    }
                } header: {
                    Text("Choose the environment whose memory you want to manage.")
                } footer: {
                    Text("Missing an environment? Connect it or update its server to use Memory.")
                }
            case .invalidLink:
                Text("This memory link is invalid. Open Memory from Settings.")
            case .offline:
                Text("Reconnect this environment to manage its memory.")
                if model.showsOfflineConnectionActions {
                    ForEach(SettingsMemoryRouteActions.offline(environmentID: model.environmentID, canOpen: canOpen)) { action in
                        Button { onOpen(action.request) } label: {
                            Label(action.title, systemImage: "desktopcomputer")
                        }
                    }
                }
            case .loading:
                ProgressView("Loading memory from \(model.deviceLabel)…")
            case .failure:
                Text("Memory could not be loaded from \(model.deviceLabel)")
                if let message = model.errorMessage { Text(message) }
                Button("Try again") { Task { await model.load() } }
            case .connected:
                if let message = model.errorMessage {
                    Section {
                        Text(message)
                        Button("Try again") { model.stop(); Task { await model.load() } }
                    }
                }
                if model.showsTabs {
                    Section {
                        Text("Memory · \(model.deviceLabel)")
                        Text("Plain Markdown files that GOAT remembers across conversations.")
                        Picker("Memory", selection: $model.selectedTab) {
                            ForEach(SettingsMemoryRouteViewModel.Tab.allCases) { tab in Text(tab.rawValue).tag(tab) }
                        }.pickerStyle(.segmented)
                    }
                    if model.selectedTab == .overview, let snapshot = model.snapshot {
                        Section {
                            ForEach(snapshot.files, id: \.path) { file in Text(file.title ?? file.path) }
                        }
                    }
                }
            }
        }
    }
}

extension SettingsPageDestinations {
    @MainActor public static func memoryBuilders(_ context: SettingsPageContext) -> [SettingsRouteName: Builder] {
        [.settingsMemory: { request, open in
            AnyView(SettingsStatefulPage(SettingsMemoryRouteViewModel(params: request.params, machines: context.machines(), client: context.client)) {
                SettingsMemoryRouteView(model: $0, canOpen: context.canOpenExternal, onOpen: open, machines: context.machines)
            })
        }]
    }
}
