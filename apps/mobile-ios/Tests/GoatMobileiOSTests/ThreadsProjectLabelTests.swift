import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// L8-02: the row and the project filter show RN's project folder label and never a project id
/// (`thread-list-v2-row-meta.tsx:113-126`, `folderPlacement.ts:55-71`).
@MainActor
final class ThreadsProjectLabelTests: XCTestCase {
    private let uuid = "0b9a3f1e-7c2d-4e8a-9f10-2b3c4d5e6f70"

    private func thread(_ id: String, projectID: String = "", projectName: String = "", title: String? = nil,
                        root: String? = nil) -> ThreadSummary {
        ThreadSummary(id: id, title: "T \(id)", projectName: projectName, machineName: "mac-studio", previewText: "",
                      runState: .idle, unreadCount: 0, isPinned: false,
                      machineID: "mac-studio", projectID: projectID, projectTitle: title, projectWorkspaceRoot: root)
    }

    func testFolderLabelFollowsRN() {
        let label = ThreadProjectLabel.folderLabel
        XCTAssertEqual(label("/Users/j/dev/goat", nil), "goat")
        XCTAssertEqual(label("/Users/j/dev/goat/", nil), "goat")
        XCTAssertEqual(label("C:\\code\\goat", nil), "goat")
        XCTAssertEqual(label("/Users/j/dev/goat", "GOAT app"), "GOAT app", "a renamed project shows its title")
        XCTAssertEqual(label("/Users/j/dev/goat", "goat"), "goat")
        XCTAssertNil(label("/Users/j/\(uuid)", nil), "a UUID folder is never shown")
        XCTAssertNil(label(nil, uuid), "a UUID title is never shown")
        XCTAssertEqual(label("/Users/j/dev/goat", uuid), "goat")
        XCTAssertNil(label("C:", nil))
        XCTAssertNil(label(nil, nil))
        XCTAssertEqual(label("/Users/j/.goat2/worktrees/goat/lane-0123456789abcdef", nil), "goat",
                       "a managed checkout shows its repository")
        XCTAssertEqual(label("/srv/worktrees/goat/\(uuid)", nil), "goat")
        XCTAssertEqual(label("/srv/worktrees/goat/feature", nil), "feature", "an ordinary worktrees folder is kept")
    }

    func testFolderLabelStripsManagedBareRepoCacheSuffix() {
        let label = ThreadProjectLabel.folderLabel
        XCTAssertEqual(label("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", nil), "goat")
        XCTAssertEqual(label("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", "goat--daba010135ed.git"), "goat")
        XCTAssertEqual(label("/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b", nil), "goat")
        XCTAssertEqual(label("/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-repo-bootstrap-135dd0628862eb6b", nil), "goat")
        XCTAssertEqual(label("/home/ubuntu/.goat2/worktrees/my--repo--0123456789ab.git/lane-135dd0628862eb6b", nil), "my--repo")
        XCTAssertEqual(label(nil, "goat--daba010135ed.git"), "goat")
        XCTAssertEqual(label("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", "Custom GOAT"), "Custom GOAT")
        // Non-matching normal folder names must never be altered.
        XCTAssertEqual(label("/Users/j/dev/my--project", nil), "my--project")
        XCTAssertEqual(label("/Users/j/dev/foo--1234567890a.git", nil), "foo--1234567890a.git")
        XCTAssertEqual(label("/Users/j/dev/foo--1234567890abc.git", nil), "foo--1234567890abc.git")
        XCTAssertEqual(label("/Users/j/dev/foo-daba010135ed.git", nil), "foo-daba010135ed.git")
        XCTAssertEqual(label("/Users/j/dev/--daba010135ed.git", nil), "--daba010135ed.git")
        XCTAssertEqual(managedWorktreeSourceFolder("/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b"), "goat")
        XCTAssertEqual(managedWorktreeSourceFolder("/home/ubuntu/.goat2/worktrees/goat--daba010135ed/lane-135dd0628862eb6b"), "goat")
    }

    func testTheRowNeverPrintsAProjectID() {
        let live = thread("live", projectID: uuid, projectName: uuid)
        XCTAssertNil(live.projectLabel)
        XCTAssertFalse(ThreadRowOrigin.text(for: live, remoteMachineName: nil).contains(uuid))
        XCTAssertEqual(ThreadRowOrigin.text(for: live, remoteMachineName: nil), "mac-studio")
        let joined = thread("joined", projectID: uuid, projectName: uuid, title: "GOAT", root: "/Users/j/dev/goat")
        XCTAssertEqual(ThreadRowOrigin.text(for: joined, remoteMachineName: nil), "goat · mac-studio",
                       "RN prints the folder before the title (thread-list-v2-row-meta.tsx:119)")
    }

    func testTheProjectFilterKeysOnTheIDAndShowsTheLabel() {
        let vm = ThreadListFixtures.viewModel()
        let threads = [
            thread("a", projectID: "p-goat", projectName: "p-goat", root: "/Users/j/dev/goat"),
            thread("b", projectID: "p-goat", projectName: "p-goat", root: "/Users/j/dev/goat"),
            thread("c", projectID: uuid, projectName: uuid),
            thread("d", projectName: "pen-node"),
        ]
        let options = vm.projectOptions(from: threads)
        XCTAssertEqual(options.map(\.key), ["mac-studio:p-goat", "pen-node"])
        XCTAssertEqual(options.map(\.label), ["goat", "pen-node"])
        vm.selectProject("mac-studio:p-goat")
        XCTAssertEqual(vm.selectedProjectLabel(in: options), "goat")
        let layout = vm.layout(threads: threads, selectedThreadID: nil)
        XCTAssertEqual(Set(layout.rows.map(\.thread.id)), ["a", "b"])
    }

    func testNewTaskPickerPrefersCleanMainCheckoutOverAuxiliaryCheckouts() {
        let env = NewTaskEnvironmentOption(
            id: "env-mac",
            label: "Mac",
            phase: .connected,
            isDefault: true
        )
        let context = NewTaskContextSnapshot(
            environments: [env],
            projects: [
                NewTaskProjectOption(
                    id: "p-review",
                    environmentId: "env-mac",
                    title: "goat2_review",
                    workspaceRoot: "/Users/dev/goat2_review",
                    repositoryIdentity: "github.com/goat-si/goat"
                ),
                NewTaskProjectOption(
                    id: "p-bare",
                    environmentId: "env-mac",
                    title: "goat",
                    workspaceRoot: "/Users/dev/.goat2/repos/github.com/goat-si/goat--daba010135ed.git",
                    repositoryIdentity: "github.com/goat-si/goat"
                ),
                NewTaskProjectOption(
                    id: "p-main",
                    environmentId: "env-mac",
                    title: "goat",
                    workspaceRoot: "/Users/dev/goat",
                    repositoryIdentity: "github.com/goat-si/goat"
                ),
            ]
        )
        let rows = NewTaskProjectPickerModel.buildRows(context: context, preferredEnvironmentId: "env-mac")
        XCTAssertEqual(rows.count, 1)
        XCTAssertEqual(rows[0].title, "goat")
        XCTAssertEqual(rows[0].selectionTarget.id, "p-main")

        // Standalone repo named `code-review` is never misclassified as auxiliary when folder matches repo slug.
        let crContext = NewTaskContextSnapshot(
            environments: [env],
            projects: [
                NewTaskProjectOption(
                    id: "p-copy",
                    environmentId: "env-mac",
                    title: "code-review-copy",
                    workspaceRoot: "/Users/dev/code-review-copy",
                    repositoryIdentity: "github.com/org/code-review"
                ),
                NewTaskProjectOption(
                    id: "p-cr",
                    environmentId: "env-mac",
                    title: "code-review",
                    workspaceRoot: "/Users/dev/code-review",
                    repositoryIdentity: "github.com/org/code-review"
                ),
            ]
        )
        let crRows = NewTaskProjectPickerModel.buildRows(context: crContext, preferredEnvironmentId: "env-mac")
        XCTAssertEqual(crRows.count, 1)
        XCTAssertEqual(crRows[0].selectionTarget.id, "p-cr")
        XCTAssertEqual(crRows[0].title, "code-review")
    }

    func testCatalogStorePrefersOriginCanonicalKeyAndStripsBareRepoTitle() {
        let store = LiveHostCatalogStore()
        store.updateProjects(from: [
            "projects": [
                [
                    "id": "p-fork",
                    "title": "goat--daba010135ed.git",
                    "workspaceRoot": "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git",
                    "repositoryIdentity": [
                        "canonicalKey": "github.com/fork-user/goat",
                        "origin": ["canonicalKey": "github.com/goat-si/goat"],
                    ],
                ],
                [
                    "id": "p-direct",
                    "title": "goat",
                    "workspaceRoot": "/Users/dev/goat",
                    "repositoryIdentity": [
                        "canonicalKey": "github.com/goat-si/goat",
                    ],
                ],
            ],
        ], environmentID: "env-linux")
        let projects = Dictionary(uniqueKeysWithValues: store.liveProjects(environmentID: "env-linux").map { ($0.id, $0) })
        XCTAssertEqual(projects["p-fork"]?.title, "goat")
        XCTAssertEqual(projects["p-fork"]?.repositoryIdentity, "github.com/goat-si/goat")
        XCTAssertEqual(projects["p-direct"]?.repositoryIdentity, "github.com/goat-si/goat")
    }

    @MainActor
    func testHeadlessUnifiedProjectPickerAndBareRepoLabelSnapshot() async throws {
        let context = NewTaskContextSnapshot(
            environments: [
                NewTaskEnvironmentOption(id: "env-mac", label: "Mac", phase: .connected, isDefault: true),
                NewTaskEnvironmentOption(id: "env-linux", label: "Linux", phase: .connected, isDefault: false),
            ],
            projects: [
                NewTaskProjectOption(
                    id: "p-review",
                    environmentId: "env-mac",
                    title: "goat2_review",
                    workspaceRoot: "/Users/dev/goat2_review",
                    repositoryIdentity: "github.com/goat-si/goat"
                ),
                NewTaskProjectOption(
                    id: "p-main",
                    environmentId: "env-mac",
                    title: "goat",
                    workspaceRoot: "/Users/dev/goat",
                    repositoryIdentity: "github.com/goat-si/goat"
                ),
                NewTaskProjectOption(
                    id: "p-bare",
                    environmentId: "env-linux",
                    title: ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", "goat--daba010135ed.git") ?? "goat",
                    workspaceRoot: "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git",
                    repositoryIdentity: "github.com/goat-si/goat"
                ),
            ]
        )
        let rows = NewTaskProjectPickerModel.buildRows(context: context, preferredEnvironmentId: "env-mac")
        XCTAssertEqual(rows.count, 1)
        XCTAssertEqual(rows[0].title, "goat")

        let draftURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-unified-repo-snapshot-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: draftURL) }
        let client = PreviewGoatCoreClient()
        client.newTaskContext = context
        let flow = NewTaskFlowStore(
            client: client,
            store: NewTaskDraftStore(fileURL: draftURL, scheduler: { _, work in work() })
        )
        await flow.loadContext()

        for (palette, scheme, suffix) in [
            (GoatColorPalette.light, ColorScheme.light, "light"),
            (GoatColorPalette.dark, ColorScheme.dark, "dark"),
        ] {
            let view = VStack(spacing: 0) {
                HStack {
                    Spacer()
                    Text("Choose project").font(.headline).foregroundStyle(palette.foreground.color)
                    Spacer()
                }
                .padding(.top, 14)
                NewTaskProjectScreen(
                    flow: flow,
                    defaultMachine: true,
                    onBack: {},
                    onOpenDraft: { _ in },
                    scrollable: false
                )
            }
            .frame(width: 393, alignment: .topLeading)
            .fixedSize(horizontal: false, vertical: true)
            .background(palette.sheet.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)

            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, "unified-repo-native-\(suffix)")
            XCTAssertGreaterThan(image.height, 200)
            if let dir = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"] {
                try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-unified-repo-native-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }
}
