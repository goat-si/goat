import Testing
@testable import GoatMobileiOSCore

/// Keeper walk finding 3: Settings > Notifications reads the computer's notification settings through the client.
/// RN reads goat2.notifications.get from the GOAT Bot home machine, else the first connected one, and shows nothing
/// until a read succeeds (HostNotificationSettingsSection.tsx:58-100). The preview demo answers, so "Alerts from
/// agents" shows there; a client without the call hides the sections.
@MainActor
@Suite("Settings host notification settings through the client")
struct SettingsHostNotificationClientTests {
    private let machines = [
        SettingsMachineRecord(id: "mini", label: "Mini", status: .offline),
        SettingsMachineRecord(id: "studio", label: "Studio", status: .online),
    ]

    @Test func thePreviewClientAnswersAndKeepsAnUpdate() async throws {
        let source = ClientHostNotificationSettings(client: PreviewGoatCoreClient(), machines: { machines })
        let first = try #require(await source.read())
        #expect(first.canWrite)
        var next = first.settings
        next.agentScope = .ownedAgentsOnly
        #expect(await source.update(next) == .saved(next))
        #expect(await source.read()?.settings.agentScope == .ownedAgentsOnly)
    }

    @Test func aClientWithoutTheCallHidesTheSectionsAndFailsSaves() async {
        let source = ClientHostNotificationSettings(client: UnconfiguredGoatCoreClient(), machines: { machines })
        #expect(await source.read() == nil)
        #expect(await source.update(HostNotificationSettings()) == .failed(message: nil))
    }

    @Test func theTargetIsTheFirstConnectedMachine() {
        #expect(ClientHostNotificationSettings.target(in: machines) == "studio")
        #expect(ClientHostNotificationSettings.target(in: [SettingsMachineRecord(id: "mini", label: "Mini", status: .offline)]) == nil)
        #expect(ClientHostNotificationSettings.target(in: []) == nil)
    }
}
