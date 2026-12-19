import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import XCTest

@testable import GoatMobileiOSCore

@MainActor
final class Wave12BAgentAwarenessSnapshotTests: XCTestCase {
    private func outputDirectory() throws -> URL {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write evidence PNGs")
        }
        let url = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func actions() -> FloatingControlActions {
        FloatingControlActions(
            openDevicePreview: {},
            openBrowserPreview: {},
            openAgents: {},
            openQueue: {},
            stop: {},
            scrollToEnd: {}
        )
    }

    private func agent(
        id: String,
        title: String,
        status: AgentStatus,
        prompt: String = "Inspect the parser",
        result: String? = nil,
        child: String? = "child",
        remoteHost: String? = nil,
        remoteThread: String? = nil,
        origin: AgentOrigin = .appOwned
    ) -> AgentSnapshot {
        AgentSnapshot(
            id: id,
            threadID: "parent",
            runID: "run",
            title: title,
            prompt: prompt,
            status: status,
            progress: nil,
            result: result,
            childThreadID: child,
            remoteHost: remoteHost,
            remoteThreadID: remoteThread,
            workflowName: nil,
            isWorkflow: false,
            origin: origin,
            driver: nil,
            nativeTaskID: nil,
            nativeRefStrong: false,
            startedAt: Date(timeIntervalSince1970: 1),
            completedAt: status.isTerminal ? Date(timeIntervalSince1970: 4) : nil,
            updatedAt: Date(timeIntervalSince1970: 4)
        )
    }

    func testWriteWave12BAgentAwarenessSnapshots() throws {
        let directory = try outputDirectory()
        let themes: [(String, GoatColorPalette, ColorScheme)] = [
            ("light", .light, .light),
            ("dark", .dark, .dark),
        ]
        for (name, palette, scheme) in themes {
            try render(shot("capsule-agents-stop", palette, scheme) { self.capsuleAgentsStop }, directory: directory, name: "wave12b-capsule-agents-stop-\(name)@2x.png", size: CGSize(width: 420, height: 180))
            try render(shot("capsule-full", palette, scheme) { self.capsuleFull }, directory: directory, name: "wave12b-capsule-full-\(name)@2x.png", size: CGSize(width: 560, height: 180))
            try render(shot("capsule-done", palette, scheme) { self.capsuleDone }, directory: directory, name: "wave12b-capsule-done-\(name)@2x.png", size: CGSize(width: 420, height: 180))
            try render(shot("agents-sheet", palette, scheme, align: .top) { self.agentsSheet }, directory: directory, name: "wave12b-agents-sheet-\(name)@2x.png", size: CGSize(width: 390, height: 640))
            try render(shot("launch-rows", palette, scheme, align: .top) { self.launchRows }, directory: directory, name: "wave12b-launch-rows-\(name)@2x.png", size: CGSize(width: 390, height: 280))
            try render(shot("trigger-mention-bare", palette, scheme) { self.mentionBare }, directory: directory, name: "wave12b-trigger-mention-bare-\(name)@2x.png", size: CGSize(width: 390, height: 760))
            try render(shot("trigger-slash", palette, scheme) { self.slashMenu }, directory: directory, name: "wave12b-trigger-slash-\(name)@2x.png", size: CGSize(width: 390, height: 640))
            try render(shot("trigger-skill", palette, scheme) { self.skillMenu }, directory: directory, name: "wave12b-trigger-skill-\(name)@2x.png", size: CGSize(width: 390, height: 420))
            try render(shot("trigger-empty", palette, scheme) { self.emptyMenu }, directory: directory, name: "wave12b-trigger-empty-\(name)@2x.png", size: CGSize(width: 390, height: 180))
        }
    }

    private func shot<Content: View>(_ label: String, _ palette: GoatColorPalette, _ scheme: ColorScheme, align: Alignment = .bottom, @ViewBuilder content: () -> Content) -> some View {
        Group {
            if align == .top {
                VStack(alignment: .leading, spacing: 12) {
                    backdropCopy(label, palette)
                    content()
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Spacer(minLength: 0)
                }
                .padding(16)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .background(palette.screen.color)
            } else {
                ZStack(alignment: align) {
                    palette.screen.color
                    VStack(alignment: .leading, spacing: 8) {
                        backdropCopy(label, palette)
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .fill(palette.card.color)
                            .frame(height: 36)
                        Spacer(minLength: 0)
                    }
                    .padding(16)
                    content()
                        .padding(16)
                }
            }
        }
        .environment(\.goatPalette, palette)
        .environment(\.colorScheme, scheme)
    }

    private func backdropCopy(_ label: String, _ palette: GoatColorPalette) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label)
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
            Text("Draft behind the chrome")
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }

    private var capsuleAgentsStop: some View {
        SubagentFloatingCapsuleView(
            state: FloatingControlState(
                agents: AgentPillSegment(label: "1/1", accessibilityLabel: "1 of 1 agent working"),
                stop: FloatingStopAction(label: "Stop", accessibilityLabel: "Stop working", disabled: false),
                showsScrollToEnd: true
            ),
            actions: actions()
        )
    }

    private var capsuleFull: some View {
        SubagentFloatingCapsuleView(
            state: FloatingControlState(
                devicePreviewCount: 1,
                browserTabCount: 3,
                agents: AgentPillSegment(label: "2/4", accessibilityLabel: "2 of 4 agents working"),
                queuedCount: 2,
                stop: FloatingStopAction(label: "Stop", accessibilityLabel: "Stop working", disabled: false)
            ),
            actions: actions()
        )
    }

    private var capsuleDone: some View {
        SubagentFloatingCapsuleView(
            state: FloatingControlState(
                agents: AgentPillSegment(label: "3 done", accessibilityLabel: "3 agents done")
            ),
            actions: actions()
        )
    }

    private var agentsSheet: some View {
        let rows = [
            agent(id: "run", title: "Parse the fold", status: .running),
            agent(id: "wait", title: "Index symbols", status: .waiting, child: nil, origin: .providerNative),
            agent(id: "done", title: "Write the summary", status: .completed, result: "Shipped the parser and left the public names unchanged.", child: "child-done"),
            agent(id: "fail", title: "Reach the remote", status: .failed, result: "The host did not answer.", child: nil, remoteHost: "pen-cc", origin: .providerNative),
        ].map {
            resolveAgentSheetRow($0, environmentID: "env", resolveHost: { _ in nil }, nowMs: 9_000, metadata: nil)
        }
        return ThreadAgentsSheetView(rows: rows, onClose: {}, onOpen: { _ in }, onStop: { _ in })
    }

    private var launchRows: some View {
        let states: [LaunchChildState] = [.attention, .working, .working, .finished, .finished]
        let summary = summarizeLaunchGroup(states)
        return VStack(spacing: 0) {
            ThreadLaunchGroupRowView(label: summary.text, states: summary.dots, depth: 0, expanded: false, onToggle: {})
            ThreadLaunchGroupRowView(label: summary.text, states: summary.dots, depth: 0, expanded: true, onToggle: {})
            ThreadLaunchMoreRowView(hidden: 5, depth: 0, onShowMore: {})
        }
        .background(paletteCard)
    }

    private var paletteCard: some View {
        Color.clear
    }

    private var mentionBare: some View {
        let trigger = ComposerTrigger(kind: .path, query: "", rangeStart: 0, rangeEnd: 1)
        let caps = [
            ComposerTriggerCandidate(id: "capability:computer", kind: .capability, title: "Computer", subtitle: "See and use apps on this computer for this turn", symbol: "desktopcomputer", aliases: [], action: .insert("@computer")),
            ComposerTriggerCandidate(id: "capability:browser", kind: .capability, title: "Browser", subtitle: "Use the built-in browser for this turn", symbol: "globe", aliases: [], action: .insert("@browser")),
            ComposerTriggerCandidate(id: "capability:phone", kind: .capability, title: "Phone", subtitle: "See and operate a connected device or simulator for this turn", symbol: "iphone", aliases: [], action: .insert("@phone")),
        ]
        let rows = rankComposerTriggerRows(trigger: trigger, candidates: caps)
        return ComposerTriggerMenuView(
            kind: .path,
            rows: rows,
            emptyMessage: composerTriggerEmptyMessage(kind: .path, isLoading: false, query: ""),
            onSelect: { _ in },
            onDismiss: {}
        )
    }

    private var slashMenu: some View {
        let candidates = composerSlashCommandCandidates(
            query: "",
            atMessageStart: true,
            hasThread: true,
            offersFork: true,
            offersClear: true,
            allowInteractionMode: false, // RN PLAN_MODE_ENABLED is false (packages/goat2-client/src/planMode.ts:7)
            providerDriver: "codex",
            providerCommands: [
                (name: "permissions", description: "Inspect approval rules"),
                (name: "mcp", description: "List connected tools"),
            ]
        )
        let trigger = ComposerTrigger(kind: .slashCommand, query: "", rangeStart: 0, rangeEnd: 1)
        let rows = rankComposerTriggerRows(trigger: trigger, candidates: candidates)
        return ComposerTriggerMenuView(
            kind: .slashCommand,
            rows: rows,
            emptyMessage: composerTriggerEmptyMessage(kind: .slashCommand, isLoading: false, query: ""),
            onSelect: { _ in },
            onDismiss: {}
        )
    }

    private var skillMenu: some View {
        let skills = [
            ("goat-discipline", "Keep claims tied to a fresh run"),
            ("test-goat-mobile", "Boot the shared simulator and check the live UI"),
            ("screen-code", "Drive the screen through the lightest working surface"),
        ].map { name, subtitle in
            ComposerTriggerCandidate(
                id: "skill:" + name,
                kind: .skill,
                title: name,
                subtitle: subtitle,
                symbol: "star",
                aliases: [],
                action: .insert("$" + name)
            )
        }
        let trigger = ComposerTrigger(kind: .skill, query: "", rangeStart: 0, rangeEnd: 1)
        let rows = rankComposerTriggerRows(trigger: trigger, candidates: skills)
        return ComposerTriggerMenuView(
            kind: .skill,
            rows: rows,
            emptyMessage: composerTriggerEmptyMessage(kind: .skill, isLoading: false, query: ""),
            onSelect: { _ in },
            onDismiss: {}
        )
    }

    private var emptyMenu: some View {
        ComposerTriggerMenuView(
            kind: .slashCommand,
            rows: [],
            emptyMessage: composerTriggerEmptyMessage(kind: .slashCommand, isLoading: false, query: ""),
            onSelect: { _ in },
            onDismiss: {}
        )
    }

    private func render<Content: View>(_ view: Content, directory: URL, name: String, size: CGSize) throws {
        let renderer = ImageRenderer(content: view.frame(width: size.width, height: size.height))
        renderer.scale = 2
        renderer.proposedSize = ProposedViewSize(width: size.width, height: size.height)
        guard let image = renderer.cgImage else {
            XCTFail("\(name) cgImage is nil")
            return
        }
        let url = directory.appendingPathComponent(name)
        guard let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else {
            XCTFail("\(name) could not open a PNG destination")
            return
        }
        CGImageDestinationAddImage(destination, image, nil)
        if !CGImageDestinationFinalize(destination) {
            XCTFail("\(name) PNG finalize failed")
        }
    }
}
