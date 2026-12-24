import Foundation
@testable import GoatMobileiOSCore

/// The waits of a slow link, short enough for a test.
func slowNetShortTimings(_ client: LiveGoatCoreClient) {
    client.threadOpens.timing.pageTimeout = .milliseconds(300)
    client.threadOpens.timing.activePageTimeout = .milliseconds(1_500)
    client.threadOpens.timing.activityWindow = .milliseconds(200)
    client.threadOpens.timing.poll = .milliseconds(20)
    client.threadOpens.timing.replaySilence = .milliseconds(200)
}

/// The thread list knows the machine before the thread loads.
@MainActor
func slowNetSeed(_ screen: ThreadDetailViewModel) {
    screen.opening.titleSeed = { ThreadTitleSeed(title: "Fix login", projectName: "goat", machineName: "Studio") }
}
