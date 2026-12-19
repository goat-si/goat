import Foundation
import Testing
@testable import GoatBotRosterCore
@testable import GoatPenCore
@testable import GoatTerminalCore

@Suite("GoatMobileKit Other Cores")
struct GoatOtherCoresTests {
  @Test("GoatBotRosterCore parses SVG paths into CGPath")
  func rosterSvgPathParsing() throws {
    let path = try #require(RosterSvgPath.parse("M 0 0 L 10 0 L 10 10 Z"))
    #expect(!path.isEmpty)
    #expect(path.boundingBoxOfPath.width == 10)
    #expect(path.boundingBoxOfPath.height == 10)
  }

  @Test("GoatTerminalCore pure Foundation state machines work without UIKit or GhosttyKit")
  func terminalPureSwiftStateMachines() {
    var mirror = TerminalTextInputMirror()
    let diff = mirror.update(to: "ls")
    #expect(diff == "ls")

    var visibility = TerminalSurfaceVisibilityTracker()
    #expect(visibility.state.visible == false)
    _ = visibility.apply { $0.inWindow = true }
    #expect(visibility.state.visible == true)

    let buffer = TerminalOutputBuffer()
    buffer.write(Data("hello".utf8), reset: false)
    buffer.write(Data(" world".utf8), reset: false)
    #expect(String(decoding: buffer.data, as: UTF8.self) == "hello world")
  }

  @Test("GoatPenChannelSelection resolves native preview as release and .dev suffix as dev")
  func penChannelSelectionResolution() {
    #expect(GoatPenChannelSelection.resolve(bundleIdentifier: "si.goat.goat2.native") == .release)
    #expect(GoatPenChannelSelection.resolve(bundleIdentifier: "si.goat.goat2.mobile") == .release)
    #expect(GoatPenChannelSelection.resolve(bundleIdentifier: "si.goat.goat2.native.dev") == .dev)
    #expect(GoatPenChannelSelection.resolve(bundleIdentifier: "si.goat.goat2.mobile.dev") == .dev)
    #expect(GoatPenChannelSelection.resolve(bundleIdentifier: "si.goat.goat2.mobile.dev.widgets") == .dev)
    #expect(
      GoatPenChannelSelection.resolve(bundleIdentifier: "si.goat.goat2.native", explicitChannel: "dev") == .dev
    )
    #expect(
      GoatPenChannelSelection.resolve(bundleIdentifier: "si.goat.goat2.native.dev", explicitChannel: "release") == .release
    )
  }

  @Test("GoatConversationCacheStorage prepares cache directory and existing database files excluded from backup")
  func conversationCacheStoragePreparation() throws {
    let tempDir = FileManager.default.temporaryDirectory
      .appendingPathComponent("goat-cache-test-\(UUID().uuidString)", isDirectory: true)
    defer { try? FileManager.default.removeItem(at: tempDir) }

    try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
    for file in GoatConversationCacheStorage.databaseFiles(in: tempDir) {
      try Data().write(to: file)
    }

    try GoatConversationCacheStorage.prepare(directory: tempDir)
    let dirValues = try tempDir.resourceValues(forKeys: [.isExcludedFromBackupKey])
    #expect(dirValues.isExcludedFromBackup == true)
    for file in GoatConversationCacheStorage.databaseFiles(in: tempDir) {
      let fileValues = try file.resourceValues(forKeys: [.isExcludedFromBackupKey])
      #expect(fileValues.isExcludedFromBackup == true)
    }
    #expect(GoatConversationCacheStorage.databaseFiles(in: tempDir).map(\.lastPathComponent) == [
      "conversations.sqlite",
      "conversations.sqlite-wal",
      "conversations.sqlite-shm",
      "shell-store.sqlite",
      "shell-store.sqlite-wal",
      "shell-store.sqlite-shm",
    ])
  }
}
