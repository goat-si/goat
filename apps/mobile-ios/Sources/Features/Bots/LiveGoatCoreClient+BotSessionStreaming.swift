import Foundation

/// Live streaming of a bot chat: the first page, the stream after it, and the reads that follow a change.
extension LiveGoatCoreClient {
    public func goatBotLoadChat(botID: String, chatID: String) async throws -> GoatBotChatSnapshot {
        let target = try confirmedBotTarget(botID, thread: chatID)
        // Listens before the page is asked for: a turn can end while the rest of the chat is still on its way.
        let feed = botChatFeed(target, botID: botID, chatID: chatID)
        frames.botSettings.botChats.hold(feed)
        do {
            return feed.open(try await readBotChat(botID: botID, chatID: chatID, feed: feed))
        } catch {
            frames.botSettings.botChats.drop(feed)
            throw error
        }
    }

    public func goatBotChatEvents(botID: String, chatID: String) -> AsyncThrowingStream<GoatBotStreamEvent, any Error> {
        AsyncThrowingStream { continuation in
            let target: ConfirmedBotTarget
            do { target = try confirmedBotTarget(botID, thread: chatID) }
            catch { continuation.finish(throwing: error); return }
            let opened = frames.botSettings.botChats.take(botID: botID, chatID: chatID)
            let feed = opened ?? botChatFeed(target, botID: botID, chatID: chatID)
            let reloads = GoatBotChatReloads(connection: { [weak self] in
                self?.goatBotConnectionID(botID: botID, chatID: chatID)
            }, isPaused: { [weak self] in
                self?.isEffectivelyBackgrounded() ?? false
            }) { [weak self, weak feed] in
                guard let self, let feed else { return true }
                do {
                    let snapshot = try await self.readBotChat(botID: botID, chatID: chatID, feed: feed)
                    guard !Task.isCancelled else { return true }
                    feed.deliver(snapshot)
                    return true
                } catch {
                    if !Task.isCancelled { GoatCoreLog.warning("goatBotChatEvents reload failed bot=\(botID)") }
                    return false
                }
            }
            // The chat opened with a short page; the messages before it follow. A load whose feed went to another load may have
            // missed a change since its page.
            let missedChanges = opened == nil && frames.botSettings.botChats.takeOverlap(botID: botID, chatID: chatID)
            feed.attach(continuation, reloads: reloads, readsAtOnce: missedChanges || holdsShortBotPage(target, chatID: chatID))
        }
    }

    private func botChatFeed(_ target: ConfirmedBotTarget, botID: String, chatID: String) -> LiveBotChatFeed {
        LiveBotChatFeed(
            botID: botID, chatID: chatID, target: target, messages: frames.botSettings.botChats.messages,
            askForWhole: { [weak self] itemID in self?.askForWholeBotReply(botID: botID, chatID: chatID, itemID: itemID) ?? false }
        )
    }

    /// "resync_item": the computer sends the item's text again from its start.
    private func askForWholeBotReply(botID: String, chatID: String, itemID: String) -> Bool {
        guard let target = try? confirmedBotTarget(botID, thread: chatID),
              let name = frames.botSettings.botChats.streamName(
                  environmentID: target.transportEnvironmentID, threadID: chatID, nodeID: target.remoteMachine?.nodeID
              ),
              let socketID = lock.withLock({ socketIDByEnv[target.transportEnvironmentID] }) else { return false }
        let frame = LiveGoatCoreClientProjections.encodeJSON(["type": "resync_item", "subId": name, "itemId": itemID])
        return (try? bridge.sendRawText(socketID: socketID, text: frame)) != nil
    }

    /// The run that the chat's card names. The card's list status is wider: it is also "working" for a process that a finished
    /// turn left running, and for a queued message. A computer that stopped writing reads as ready, whatever run it names. A
    /// relayed chat's card comes from the computer that relays it.
    func botCardRun(_ target: ConfirmedBotTarget, chatID: String) -> GoatBotCardRun? {
        let key = HostScopedThreadID.format(environmentID: target.botEnvironmentID, threadID: chatID)
        guard let card = frames.lock.withLock({ frames.cardsByEnv[target.transportEnvironmentID]?[key] }),
              let runID = card.activeRunID, card.summary.status != .ready else { return nil }
        return GoatBotCardRun(runID: runID, appliedSeq: card.appliedSeq)
    }

    func botCardRunEnd(_ target: ConfirmedBotTarget, chatID: String) -> GoatBotRunEnd? {
        let key = HostScopedThreadID.format(environmentID: target.botEnvironmentID, threadID: chatID)
        return GoatBotRunEnd(frames.lock.withLock { frames.cardsByEnv[target.transportEnvironmentID]?[key]?.metadata.face })
    }

    /// The rows to expect after a page: a stand-in row for the reply keeps the id of the message it stands for, so the next
    /// piece continues that row.
    static func reconcileStreamStateAfterSnapshot(
        currentActiveRowID: String?,
        currentActiveRowUTF16: Int,
        snapshot: GoatBotChatSnapshot
    ) -> (knownRowIDs: Set<String>, activeRowID: String?, activeRowUTF16: Int) {
        var nextKnown = Set(snapshot.rows.map(\.id))
        if let streaming = snapshot.rows.last(where: { $0.kind == .bot && $0.isStreaming }) {
            if streaming.id == "streaming-tail",
               let existingActive = currentActiveRowID,
               existingActive != "streaming-tail",
               !nextKnown.contains(existingActive) {
                nextKnown.remove("streaming-tail")
                nextKnown.insert(existingActive)
                return (
                    knownRowIDs: nextKnown,
                    activeRowID: existingActive,
                    activeRowUTF16: max(currentActiveRowUTF16, streaming.text.utf16.count)
                )
            }
            return (
                knownRowIDs: nextKnown,
                activeRowID: streaming.id,
                activeRowUTF16: streaming.text.utf16.count
            )
        }
        return (knownRowIDs: nextKnown, activeRowID: nil, activeRowUTF16: 0)
    }
}
