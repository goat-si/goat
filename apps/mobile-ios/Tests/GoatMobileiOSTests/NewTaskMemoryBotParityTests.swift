import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Focused RN 1:1 parity tests for iOS Unowned B:
/// New Task pickers + draft composer, Library Memory + Notes screen, and GoatBot empty chat + composer.
@MainActor
final class NewTaskMemoryBotParityTests: XCTestCase {
    // MARK: - New Task Environment & Draft Parity

    func testPairedEnvironmentShowsConnectedWhileFleetShowsOnline() {
        let paired = NewTaskEnvironmentPickerRow(
            id: "demo-mac",
            label: "Demo Mac",
            kind: .desktop,
            symbolName: "server.rack",
            status: .online,
            isSelected: true,
            isSwitching: false,
            isDisabled: false,
            isFleet: false
        )
        XCTAssertEqual(paired.statusLabel, "Connected")

        let fleet = NewTaskEnvironmentPickerRow(
            id: "fleet-node-1",
            label: "Build Box",
            kind: .server,
            symbolName: "server.rack",
            status: .online,
            isSelected: false,
            isSwitching: false,
            isDisabled: false,
            isFleet: true,
            viaLabel: "Demo Mac"
        )
        XCTAssertEqual(fleet.statusLabel, "Online · via Demo Mac")
    }

    // MARK: - Library Memory Bot Notes Footer & Notes Route Parity

    func testLibraryBotNotesFooterMatchesRNCopy() {
        XCTAssertEqual(
            LibraryBotNotesFooterView.usageCopy,
            "GOAT Bot uses notes from its next conversation session. Notes are shared with Slack and iMessage."
        )
        XCTAssertEqual(LibraryBotNotesFooterView.emptyTitle, "No notes yet")
        XCTAssertEqual(LibraryBotNotesFooterView.emptyDetail(), "Ask GOAT Bot to remember a standing rule.")
        XCTAssertEqual(LibraryBotNotesFooterView.offlineCopy(), "Notes are unavailable while GOAT Bot is offline.")
    }

    func testNotesPathValidationMatchesRNContract() {
        XCTAssertEqual(NotesPathValidator.validate("note.md"), .success("note.md"))
        XCTAssertEqual(NotesPathValidator.validate("  folder/note.md  "), .success("folder/note.md"))
        XCTAssertEqual(
            NotesPathValidator.validate(""),
            .failure(.invalidPath)
        )
        XCTAssertEqual(
            NotesPathValidator.validate(".hidden/note.md"),
            .failure(.invalidPath)
        )
        XCTAssertEqual(
            NotesPathValidator.validate("folder//note.md"),
            .failure(.invalidPath)
        )
        XCTAssertEqual(
            NotesPathValidator.validate("/abs/note.md"),
            .failure(.invalidPath)
        )
        XCTAssertEqual(
            NotesPathValidator.validate("folder/note.txt"),
            .failure(.invalidPath)
        )
        XCTAssertEqual(
            NotesPathValidator.validate("folder/note.MD"),
            .failure(.invalidPath)
        )
        XCTAssertEqual(
            NotesPathValidator.validate("a/b/note.md"),
            .failure(.invalidPath)
        )
        XCTAssertEqual(
            NotesPathValidator.validate(".md"),
            .failure(.invalidPath)
        )
        XCTAssertEqual(
            NotesPathValidator.validate("folder /note.md"),
            .failure(.invalidPath)
        )
        XCTAssertEqual(
            NotesPathValidator.validate("folder/note.md", existingPaths: ["folder/note.md"]),
            .failure(.duplicatePath)
        )
    }

    func testNoteCreationRespectsAccessAndHubBoundaries() {
        let machines = PreviewGoatCoreFixtures.sampleMachines
        XCTAssertFalse(machines.isEmpty)
        XCTAssertTrue(NotesRouteScreen.makeHubs(from: machines, client: PreviewGoatCoreClient()).allSatisfy(\.canEdit))
        XCTAssertFalse(NotesRouteScreen.makeHubs(from: machines, client: UnconfiguredGoatCoreClient()).contains(where: \.canEdit))
        let vm = NotesRouteViewModel(hubs: [
            NotesHubOption(id: "a", label: "First"),
            NotesHubOption(id: "b", label: "Second", canEdit: false)
        ])
        vm.newNotePath = "draft.md"
        XCTAssertEqual(vm.createNote()?.sync.label, "Draft in this session")
        vm.selectHub("b")
        XCTAssertTrue(vm.rows.isEmpty)
        vm.newNotePath = "forbidden.md"
        XCTAssertFalse(vm.canCreateNote)
        XCTAssertNil(vm.createNote())
        XCTAssertEqual(vm.inlineError, "This connection has read-only access.")
        vm.selectHub("a")
        XCTAssertEqual(vm.rows.map(\.path), ["draft.md"])
        vm.hubs = []
        vm.newNotePath = "orphan.md"
        XCTAssertNil(vm.createNote())
    }

    func testNotesRouteViewModelCreatesNoteAndRegistersDestination() {
        let vm = NotesRouteViewModel(
            hubs: [NotesHubOption(id: "demo-mac", label: "Demo Mac", isConnected: true, canEdit: true)],
            hostError: "SocketReadError: Method \"notes.subscribe\" is not supported by this host"
        )
        XCTAssertFalse(vm.canCreateNote)
        vm.newNotePath = "work/standup.md"
        XCTAssertTrue(vm.canCreateNote)

        let created = vm.createNote()
        XCTAssertEqual(created?.path, "work/standup.md")
        XCTAssertEqual(created?.title, "standup")
        XCTAssertEqual(created?.folder, "work")
        XCTAssertEqual(created?.sync, .pending)
        XCTAssertEqual(vm.newNotePath, "")
        XCTAssertNil(vm.inlineError)

        // Duplicate rejected cleanly.
        vm.newNotePath = "work/standup.md"
        XCTAssertNil(vm.createNote())
        XCTAssertEqual(vm.inlineError, NotesPathValidator.duplicatePathMessage)

        // .notes route is registered in GoatAppDestinations.
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        XCTAssertTrue(workspace.navigator.canOpen(.notes))
        XCTAssertNotNil(workspace.navigator.registry.view(for: .notes))
    }

    // MARK: - GoatBot Empty Chat & Starter Prompts Parity

    func testGoatBotStarterPromptsAndDraftApplication() async {
        XCTAssertEqual(
            GoatBotStarterPrompt.starters(isMember: false).map(\.label),
            ["Research & summarize", "Plan & draft", "Set up a routine", "Start a coding task"]
        )
        XCTAssertEqual(
            GoatBotStarterPrompt.starters(isMember: true).map(\.label),
            ["Check status", "Plan next steps", "Set up a routine", "Run a coding task"]
        )

        let service = await makeEmptyBotService()
        let viewModel = GoatBotFullViewModel(service: service)
        await viewModel.start()
        await viewModel.loadTask?.value
        XCTAssertEqual(viewModel.loadPhase, .loaded)
        XCTAssertTrue(viewModel.rows.isEmpty)
        XCTAssertFalse(viewModel.hasDraft)

        // Starter populates empty composer.
        XCTAssertTrue(viewModel.applyStarterDraft("Research and summarize "))
        XCTAssertEqual(viewModel.composerText, "Research and summarize ")
        XCTAssertTrue(viewModel.hasDraft)

        // Never overwrites existing user draft.
        XCTAssertFalse(viewModel.applyStarterDraft("Help me plan and draft "))
        XCTAssertEqual(viewModel.composerText, "Research and summarize ")
    }

    // MARK: - Headless Render Proofs (Light & Dark)

    func testHeadlessRendersForNotesAndEmptyGoatBotChat() async throws {
        let notesVM = NotesRouteViewModel(
            hubs: [NotesHubOption(id: "demo-mac", label: "Demo Mac", isConnected: true, canEdit: true)],
            hostError: "SocketReadError: Method \"notes.subscribe\" is not supported by this host"
        )
        let botVM = GoatBotFullViewModel(service: await makeEmptyBotService())
        await botVM.start()
        await botVM.loadTask?.value

        for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (.dark, .dark)] {
            let notesImage = renderImage(
                NotesRouteView(viewModel: notesVM)
                    .frame(width: 390, height: 700),
                palette: palette,
                scheme: scheme
            )
            XCTAssertNotNil(notesImage)

            let emptyBotImage = renderImage(
                GoatBotChatView(viewModel: botVM, staticLayout: true)
                    .frame(width: 390)
                    .fixedSize(horizontal: false, vertical: true),
                palette: palette,
                scheme: scheme
            )
            XCTAssertNotNil(emptyBotImage)

            let notesFooterImage = renderImage(
                LibraryBotNotesFooterView(connected: true)
                    .padding(16)
                    .frame(width: 390),
                palette: palette,
                scheme: scheme
            )
            XCTAssertNotNil(notesFooterImage)
        }
    }

    private func makeEmptyBotService() async -> ScriptedGoatBotService {
        let bot = GoatBotFullBot(
            id: "bot-main",
            name: "GOAT",
            machineName: "Demo Mac",
            machineID: "demo-mac",
            isConnected: true,
            chats: [GoatBotChat(id: "chat-1", title: "Main")],
            chatTabsSupported: true,
            isMain: true
        )
        let service = ScriptedGoatBotService(bots: [bot])
        await service.setChat(GoatBotChatSnapshot(botID: bot.id, chatID: "chat-1", rows: []))
        return service
    }

    private func renderImage<V: View>(_ view: V, palette: GoatColorPalette, scheme: ColorScheme) -> CGImage? {
        let content = view
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.goatBotHeadlessRender, true)
        return paritySnapshot(content, scale: 2)
    }
}
