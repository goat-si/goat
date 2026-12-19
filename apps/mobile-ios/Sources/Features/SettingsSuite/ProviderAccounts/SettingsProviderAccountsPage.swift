import SwiftUI

/// RN apps/mobile/src/features/settings/SettingsProviderAccountsRouteScreen.tsx:57-207, origin/goat2.
struct SettingsProviderAccountsPage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsProviderAccountsPageModel
    let driver: String?
    let instanceID: String?
    let client: any GoatCoreClientProtocol
    let canOpen: @MainActor (SettingsRouteName) -> Bool
    let onOpen: @MainActor (SettingsRouteRequest) -> Void

    var body: some View {
        ScrollViewReader { proxy in
            List {
                if model.environmentMissing {
                    Section { state("Machine not connected", "Connect this environment to finish provider setup.") }
                }
                if model.orderedIDs.isEmpty {
                    Section { state("No connected environment", "Select a connected environment.") }
                }
                if model.loading && model.environments.isEmpty { Section { ProgressView() } }
                if let error = model.errorMessage {
                    Section { Text(error).foregroundStyle(palette.danger.color); Button("Try again") { Task { await model.load() } } }
                }
                ForEach(model.environments) { environment in
                    Section(environment.label) {
                        if !environment.canManageProviders {
                            VStack(alignment: .leading) {
                                Text("Limited permissions")
                                Text("This session can view \(environment.label)'s providers but can't change their settings.")
                                    .font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                            }
                        } else {
                            environmentContent(environment)
                        }
                    }.listRowBackground(palette.groupedCard.color).id(environment.id)
                }
            }
            #if os(iOS)
            .listStyle(.insetGrouped)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .scrollContentBackground(.hidden)
            .background(palette.screen.color)
            .navigationTitle(SettingsRouteName.settingsProviderAccounts.title)
            .refreshable { await model.load() }
            .task {
                await model.load()
                await Task.yield()
                if let requested = model.requested { proxy.scrollTo(requested, anchor: .top) }
            }
        }
    }
    private func state(_ title: String, _ detail: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.headline)
            Text(detail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
        }
    }
    @ViewBuilder private func environmentContent(_ environment: SettingsProviderEnvironment) -> some View {
        let applies = model.requested == environment.id
        let candidates = environment.providers.map { provider in
            SettingsProviderSelectionCandidate(instanceID: provider.instanceID, driver: provider.driver,
                authenticated: provider.authStatus == "authenticated", included: SettingsProviderAccountInclusion.includes(
                    driver: provider.driver, installed: provider.installed, canAuthenticate: provider.canAuthenticate))
        }
        let selection = SettingsProviderAccountsSelection.select(candidates, driver: applies ? driver : nil, instanceID: applies ? instanceID : nil)
        let selected = selection.accounts.compactMap { candidate in environment.providers.first { $0.instanceID == candidate.instanceID } }
        if applies {
            let highlighted = environment.providers.first { $0.instanceID == selection.highlighted?.instanceID }
            Text(SettingsProviderAccountsSelection.prompt(foundLabel: highlighted.map { SettingsProviderAccountsSelection.displayName(driver: $0.driver, instanceID: $0.instanceID, displayName: $0.displayName, modelRoute: $0.modelRoute) }, requestedLabel: SettingsProviderAccountsSelection.label(driver: driver, instanceID: instanceID)))
                .font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
        }
        ForEach(selected) { provider in
            VStack(alignment: .leading, spacing: 12) {
                if provider.modelRoute != "opencodex" && SettingsProviderAccountInclusion.signsInHere(driver: provider.driver, installed: provider.installed, canAuthenticate: provider.canAuthenticate) {
                    SettingsProviderAccountAuthView(environment: environment, provider: provider, client: client, onChange: { await model.load() })
                }
                if provider.driver == "claudeAgent" {
                    SettingsClaudeAccountControls(environment: environment, provider: provider, client: client, onChange: { await model.load() })
                }
                if SettingsProviderAccountInclusion.supportsHome(driver: provider.driver) {
                    SettingsProviderHomeControls(environment: environment, provider: provider, client: client,
                                                 canOpen: canOpen, onOpen: onOpen, onChange: { await model.load() })
                }
            }
            .buttonStyle(.settingsRowAction)
            .listRowBackground(selection.highlighted?.instanceID == provider.instanceID ? palette.rowSelected.color : palette.groupedCard.color)
            .accessibilityValue(selection.highlighted?.instanceID == provider.instanceID ? "Requested provider setup" : "")
            .accessibilityAddTraits(selection.highlighted?.instanceID == provider.instanceID ? .isSelected : [])
        }
        SettingsAddClaudeAccount(environment: environment, client: client, onChange: { await model.load() })
        if selected.isEmpty && !applies {
            Text("Other providers can be configured in web or desktop Settings.").foregroundStyle(palette.foregroundMuted.color)
        }
    }
}

extension SettingsPageDestinations {
    @MainActor public static func providerAccountsBuilders(_ context: SettingsPageContext) -> [SettingsRouteName: Builder] {
        [.settingsProviderAccounts: { request, open in
            let available = context.machines().filter(\.isOnline).map(\.id)
            return AnyView(SettingsStatefulPage(SettingsProviderAccountsPageModel(
                available: available, selected: available, requested: request.params["environmentId"],
                source: SettingsProviderEnvironmentClient(client: context.client)
            )) { model in
                SettingsProviderAccountsPage(model: model, driver: request.params["driver"], instanceID: request.params["instanceId"],
                                             client: context.client, canOpen: context.canOpenExternal, onOpen: open)
            })
        }]
    }
}
