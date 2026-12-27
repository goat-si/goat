import Foundation

/// Sample data of the pages besides threads and chats. What a page of the demo does not need is emptied, so that no design fixture
/// reaches a list, a menu or a search.
extension DemoModeFixtures {
    static func fillPages(of client: PreviewGoatCoreClient) {
        client.notesBacking.lock.withLock { client.notesBacking.notesByEnv = notes }
        client.newTask.lock.withLock {
            client.newTask.context = NewTaskContextSnapshot(environments: [], projects: [])
            client.newTask.projectsClient = nil
        }
        client.lock.withLock {
            // What @ finds in a message box.
            client.devSurfaces.directoryEntries = [:]
            client.devSurfaces.expandedDirectories = []
            client.devSurfaces.filePreviews = [:]
            client.devSurfaces.terminalSessions = []
            client.devSurfaces.activeTerminalSessionID = nil
            client.devSurfaces.prDetailsByID = [:]
            client.devSurfaces.prOrder = []
        }
    }

    static var notes: [String: [String: GoatNoteDocument]] {
        func note(_ machine: String, _ path: String, _ title: String, _ body: String, _ status: GoatNoteStatus, pinned: Bool = false) -> GoatNoteDocument {
            GoatNoteDocument(environmentID: machine, path: path, title: title, body: body, status: status, pinned: pinned,
                             revision: "rev-1", updatedAt: "2026-12-20T08:00:00Z")
        }
        let studio = [
            note(studioID, "release-2-4.md", "Release 2.4", "# Release 2.4\n\n- Faster search\n- Stable checkout\n- New returns guide", .doing, pinned: true),
            note(studioID, "ideas/gift-cards.md", "Gift cards", "# Gift cards\n\nLet people send a card by email.", .idea),
        ]
        let laptop = [note(laptopID, "help-center.md", "Help center", "# Help center\n\nShorter articles, one task each.", .doing)]
        func byPath(_ notes: [GoatNoteDocument]) -> [String: GoatNoteDocument] {
            Dictionary(notes.map { ($0.path, $0) }, uniquingKeysWith: { first, _ in first })
        }
        return [studioID: byPath(studio), laptopID: byPath(laptop)]
    }

    static func makeLibrary(now: Date) -> PreviewLibraryClient {
        let shop = projects[0], help = projects[1]
        let created = now.addingTimeInterval(-36 * 60)
        let artifact = ArtifactRecord(
            artifactId: "art-demo-notes", title: "Release notes 2.4", kind: "markdown", latestVersion: 1, latestVersionId: "art-demo-notes_v1",
            updatedAt: created, createdAt: created, versionCount: 1, pinnedCount: 0
        )
        let version = ArtifactVersionRecord(
            artifactId: artifact.artifactId, version: 1, versionId: "art-demo-notes_v1", contentSha256: "sha256:sample", rawBytes: 96,
            pinned: false, change: "Created", createdAt: created
        )
        return PreviewLibraryClient(
            projects: [
                studioID: [LibraryProject(id: shop.projectID, machineID: studioID, title: shop.title, workspaceRoot: "~/corner-shop", activeThreadCount: 2)],
                laptopID: [LibraryProject(id: help.projectID, machineID: laptopID, title: help.title, workspaceRoot: "~/help-center", activeThreadCount: 2)],
            ],
            memory: [
                studioID: ["me/profile.md": "# About me\n\n- Likes short answers.\n- Reviews changes on the phone.",
                           "work/corner-shop.md": "# Corner shop\n\n- Releases go out on weekdays.\n- Tests run before each release."],
                laptopID: ["work/help-center.md": "# Help center\n\n- One task in each article."],
            ],
            artifacts: [(ArtifactDetail(artifact: artifact, versions: [version]),
                         "# Release notes 2.4\n\n**New:** faster search.\n\n**Fixed:** checkout no longer stalls on slow connections.\n")]
        )
    }

    static func botHome(botID: String, machineName: String?) -> GoatBotHomeSnapshot {
        GoatBotHomeSnapshot(
            botID: botID, machineLabel: machineName ?? machines[0].name,
            routines: [
                GoatBotRoutine(id: "demo-routine", title: "Morning summary", prompt: "Tell me what needs me today.",
                               schedule: .daily(weekdays: [1, 2, 3, 4, 5], timeOfDay: "08:00"), enabled: true, canRunNow: false),
            ],
            channels: .ready([]), routineAccess: .readOnly
        )
    }
}

extension PreviewGoatCoreClient {
    /// In the demo a thread waits only for what is still in the inbox. A computer sends the new status in the real app.
    /// The caller holds the lock.
    func updateDemoThreadStatus() {
        guard demoMode != nil else { return }
        snapshot = copySnapshot(threads: snapshot.threads.map { thread in
            guard thread.status == .approval || thread.status == .input else { return thread }
            let open = snapshot.inboxItems.filter { $0.threadID == thread.id }
            let status: ThreadListStatus = open.isEmpty ? .ready : open.contains { $0.kind == .approval } ? .approval : .input
            guard status != thread.status else { return thread }
            return ThreadSummary(
                id: thread.id, title: thread.title, projectName: thread.projectName, machineName: thread.machineName,
                previewText: thread.previewText, runState: status.runState, unreadCount: thread.unreadCount, isPinned: thread.isPinned,
                isArchived: thread.isArchived, isOwnedAgent: thread.isOwnedAgent, machineID: thread.machineID, status: status,
                projectID: thread.projectID, projectTitle: thread.projectTitle, projectWorkspaceRoot: thread.projectWorkspaceRoot,
                updatedAt: thread.updatedAt, providerID: thread.providerID
            )
        })
    }
}
