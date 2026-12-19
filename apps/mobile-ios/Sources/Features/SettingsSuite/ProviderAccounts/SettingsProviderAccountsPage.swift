import SwiftUI

/// The lead can supply the existing shared Settings scope and its menu when registering this page.
public struct SettingsProviderAccountsScope {
    let selectedEnvironmentIDs: @MainActor () -> Set<String>?
    let menu: @MainActor () -> AnyView
    public init(selectedEnvironmentIDs: @escaping @MainActor () -> Set<String>?, menu: @escaping @MainActor () -> AnyView) {
        self.selectedEnvironmentIDs = selectedEnvironmentIDs; self.menu = menu
    }

    /// The one Settings filter the hub and every Settings page share (RN settings-environment-filter.tsx), with its menu.
    @MainActor static func shared(_ context: SettingsPageContext) -> SettingsProviderAccountsScope {
        let source = SettingsPageScopeSource(store: context.scope, machines: context.machines)
        return SettingsProviderAccountsScope(selectedEnvironmentIDs: { context.scope.selection.selectedIDs },
                                             menu: { AnyView(SettingsScopeMenu(model: source)) })
    }
}

private struct ProviderWatchToken: Equatable {
    let environmentID: String
    let retry: Int
}

private struct ProviderTargetState: Equatable {
    let available: [String]
    let selected: [String]
}

/// RN apps/mobile/src/features/settings/SettingsProviderAccountsRouteScreen.tsx:57-207, origin/goat2.
struct SettingsProviderAccountsPage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsProviderAccountsPageModel
    @State private var scrolledToken: String?
    @State private var retryGeneration = 0
    let driver: String?
    let instanceID: String?
    let client: any GoatCoreClientProtocol
    let canOpen: @MainActor (SettingsRouteName) -> Bool
    let onOpen: @MainActor (SettingsRouteRequest) -> Void
    var targetSource: (@MainActor () -> [String])? = nil
    var scope: SettingsProviderAccountsScope? = nil
    @MainActor init(model: SettingsProviderAccountsPageModel, driver: String?, instanceID: String?,
                    client: any GoatCoreClientProtocol, canOpen: @escaping @MainActor (SettingsRouteName) -> Bool,
                    onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void,
                    targetSource: (@MainActor () -> [String])? = nil, scope: SettingsProviderAccountsScope? = nil) {
        self.model = model; self.driver = driver; self.instanceID = instanceID; self.client = client
        self.canOpen = canOpen; self.onOpen = onOpen; self.targetSource = targetSource; self.scope = scope
    }
    private var targetState: ProviderTargetState {
        let available = targetSource?() ?? model.available
        guard let scope else { return ProviderTargetState(available: available, selected: available) }
        let selected = scope.selectedEnvironmentIDs()
        return ProviderTargetState(available: available, selected: available.filter { selected?.contains($0) ?? true })
    }

    var body: some View {
        ScrollViewReader { proxy in
            List {
                if model.environmentMissing {
                    Section { state("Machine not connected", "Connect this environment to finish provider setup.") }
                }
                if model.orderedIDs.isEmpty {
                    Section { state("No connected environment", "Select a connected environment.") }
                }
                if model.loading && !model.orderedIDs.contains(where: { id in model.environments.contains(where: { $0.id == id }) }) { Section { ProgressView() } }
                if let error = model.errorMessage {
                    Section { Text(error).foregroundStyle(palette.danger.color); Button("Try again") { retryGeneration += 1; Task { await model.load() } } }
                }
                ForEach(model.orderedIDs.compactMap { id in model.environments.first { $0.id == id } }) { environment in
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
                    }
                    .listRowBackground(palette.groupedCard.color)
                    .task(id: ProviderWatchToken(environmentID: environment.id, retry: retryGeneration)) { await model.watch(environmentID: environment.id) }
                    .id(environment.id)
                }
            }
            #if os(iOS)
            .listStyle(.insetGrouped)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .scrollContentBackground(.hidden)
            .background(palette.screen.color)
            .foregroundStyle(palette.foreground.color)
            .navigationTitle(SettingsRouteName.settingsProviderAccounts.title)
            .toolbar {
                if let scope { ToolbarItem(placement: .primaryAction) { scope.menu() } }
            }
            .onChange(of: targetState) { _, targets in
                model.updateTargets(available: targets.available, selected: targets.selected)
                Task {
                    await model.load()
                    await Task.yield()
                    if let requested = model.requested, scrolledToken != [requested, driver ?? "", instanceID ?? ""].joined(separator: ":"),
                       model.environments.contains(where: { $0.id == requested }) {
                        proxy.scrollTo(requested, anchor: .top); scrolledToken = [requested, driver ?? "", instanceID ?? ""].joined(separator: ":")
                    }
                }
            }
            .onChange(of: model.environments) { _, environments in
                guard let requested = model.requested,
                      scrolledToken != [requested, driver ?? "", instanceID ?? ""].joined(separator: ":"),
                      environments.contains(where: { $0.id == requested }) else { return }
                proxy.scrollTo(requested, anchor: .top)
                scrolledToken = [requested, driver ?? "", instanceID ?? ""].joined(separator: ":")
            }
            .task {
                let targets = targetState
                model.updateTargets(available: targets.available, selected: targets.selected)
                await model.load()
                await Task.yield()
                if let requested = model.requested, scrolledToken != [requested, driver ?? "", instanceID ?? ""].joined(separator: ":"),
                   model.environments.contains(where: { $0.id == requested }) {
                    proxy.scrollTo(requested, anchor: .top); scrolledToken = [requested, driver ?? "", instanceID ?? ""].joined(separator: ":")
                }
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
        providerAccountsBuilders(context, scope: .shared(context))
    }
    @MainActor public static func providerAccountsBuilders(_ context: SettingsPageContext, scope: SettingsProviderAccountsScope?) -> [SettingsRouteName: Builder] {
        // P16M-02: no route while the client cannot serve these calls, so Media Studio's setup link and other entries
        // stay hidden (RN only reaches this screen on a host that answers it).
        guard context.client.canLoadProviderAccounts else { return [:] }
        return [.settingsProviderAccounts: { request, open in
            let targetSource: @MainActor () -> [String] = { context.machines().filter(\.isOnline).map(\.id) }
            let available = targetSource()
            let ids = scope?.selectedEnvironmentIDs()
            let selected = available.filter { ids?.contains($0) ?? true }
            return AnyView(SettingsStatefulPage(SettingsProviderAccountsPageModel(
                available: available, selected: selected, requested: request.params["environmentId"],
                source: SettingsProviderEnvironmentClient(client: context.client)
            )) { model in
                SettingsProviderAccountsPage(model: model, driver: request.params["driver"], instanceID: request.params["instanceId"],
                    client: context.client, canOpen: context.canOpenExternal, onOpen: open, targetSource: targetSource, scope: scope)
            })
        }]
    }
}
