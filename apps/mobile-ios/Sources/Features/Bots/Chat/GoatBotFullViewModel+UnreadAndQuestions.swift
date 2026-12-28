import CoreGraphics
import Foundation

extension GoatBotFullViewModel {
    // MARK: - Unread Divider, New-Below Pill & Visit Mark-Read (S1-02)

    /// Stable conversation key scoped by machine + chat thread ID for visit snapshots and local read watermarks.
    public var conversationKey: String? {
        guard let chatID, !chatID.isEmpty else { return nil }
        let envID = (bot?.machineID ?? requestedMachineID ?? bot?.id ?? "bot")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return "\(envID)::\(HostScopedThreadID.rawThreadID(from: chatID))"
    }

    /// The newest bot-or-chat timestamp currently visible in `rows`, matching RN `newestAt`.
    var latestConversationActivityDate: Date? {
        rows.last(where: \.countsAsUnread)?.createdAt ?? rows.last?.createdAt
    }

    public var unreadDividerRowID: String? { unreadTracker.dividerRowID }
    public var unreadCount: Int { unreadTracker.unreadCount }
    public var topUnreadPillCount: Int? { unreadTracker.topPillCount }
    public var newBelowCount: Int { newBelowTracker.count }

    /// Called by `GoatBotChatView` when the screen appears, disappears, changes `scenePhase`,
    /// or is covered/uncovered by the Bot Home sheet (`RN GoatBotRouteScreen.tsx:167-235`).
    public func setScreenVisibility(focused: Bool, reading: Bool) {
        let wasFocused = isScreenFocused
        isScreenFocused = focused
        isScreenReading = focused && reading
        if !focused {
            unreadTracker.syncVisit(
                focused: false,
                reading: false,
                conversationKey: conversationKey,
                loaded: loadPhase == .loaded,
                lastVisitedAt: resolvedLastVisitedAtForVisit(),
                newestAt: latestConversationActivityDate,
                rows: rows
            )
            rebuildFeedIfUnreadDividerChanged()
            return
        }
        if !wasFocused {
            lastPersistedVisitKey = nil
        }
        syncVisitSnapshotAndPersist()
    }

    /// Updates scroll-position state for both the bottom new-below pill and the top unread pill.
    public func handleFeedScrollPosition(atEnd: Bool) {
        let previousNewBelow = newBelowTracker.count
        newBelowTracker.setAtEnd(atEnd)
        if !atEnd && unreadTracker.dividerRowID != nil {
            // Leaving bottom does not itself prove divider is above; divider visibility callbacks settle it.
        } else if atEnd && unreadTracker.dividerRowID != nil && !isUnreadDividerCurrentlyVisible {
            unreadTracker.setDividerAboveViewport(true)
        }
        if previousNewBelow != newBelowTracker.count {
            // Observable property updated through `newBelowTracker`.
        }
    }

    /// Called when the `"New"` divider enters the visible viewport (RN `onViewable` hitting `dividerIndex`).
    public func markUnreadDividerVisible() {
        isUnreadDividerCurrentlyVisible = true
        unreadTracker.markDividerVisible()
    }

    /// Called when the `"New"` divider leaves the visible viewport.
    public func markUnreadDividerHidden(isAtBottom: Bool) {
        isUnreadDividerCurrentlyVisible = false
        unreadTracker.markDividerHidden(isAtBottom: isAtBottom)
    }

    /// Evaluates real scroll viewport geometry for the `"New"` unread divider (`P0-3` fix).
    public func updateUnreadDividerViewport(
        frame: CGRect?,
        viewportHeight: CGFloat,
        isAtBottom: Bool,
        contentFits: Bool
    ) {
        unreadTracker.applyViewportEvaluation(
            dividerFrame: frame,
            viewportHeight: viewportHeight,
            isAtBottom: isAtBottom,
            contentFits: contentFits
        )
        isUnreadDividerCurrentlyVisible = frame.map { $0.maxY > 0 && $0.minY < viewportHeight } ?? false
    }

    /// Tapping the top `"N new messages"` pill settles it so it stays hidden while this divider stands.
    public func jumpToUnreadDivider() {
        unreadTracker.jumpToDivider()
    }

    /// Tapping `×` on the top `"N new messages"` pill dismisses it for the current divider.
    public func dismissUnreadPill() {
        unreadTracker.dismissPill()
    }

    /// Tapping the bottom `"N new messages"` pill clears new-below count and scrolls to the newest reply.
    public func jumpToNewest() {
        newBelowTracker.caughtUp()
        newBelowTracker.setAtEnd(true)
    }

    /// Recomputes unread boundary & new-below counts after any snapshot or row change,
    /// then persists `visit` mark-read when the screen is actively seen and connected.
    func syncUnreadStateAfterRowChange(
        snapshotLastVisitedAt: Date? = nil,
        snapshotHasUnread: Bool? = nil
    ) {
        if let snapshotLastVisitedAt {
            serverLastVisitedAt = snapshotLastVisitedAt
        }
        if let snapshotHasUnread {
            serverReportedUnreadAtOpen = serverReportedUnreadAtOpen || snapshotHasUnread
        }
        if let scope = conversationKey {
            newBelowTracker.sync(rows: rows, scope: scope)
        }
        syncVisitSnapshotAndPersist()
    }

    func clearUnreadOnUserSend() {
        unreadTracker.clearOnSend(rows: rows)
        newBelowTracker.caughtUp()
        rebuildFeedIfUnreadDividerChanged()
    }

    func resetUnreadStateForChatSwitch() {
        unreadTracker.resetForChatSwitch()
        newBelowTracker = GoatBotNewBelowTracker(scope: conversationKey ?? "", rows: [])
        serverLastVisitedAt = nil
        serverReportedUnreadAtOpen = false
        lastPersistedVisitKey = nil
        isUnreadDividerCurrentlyVisible = false
        lastRenderedUnreadDividerRowID = nil
        lastRenderedUnreadCount = 0
        visitTask?.cancel()
        visitTask = nil
    }

    private func resolvedLastVisitedAtForVisit() -> Date? {
        if let serverLastVisitedAt {
            return serverLastVisitedAt
        }
        if let key = conversationKey, let local = localReadStore.lastRead(for: key) {
            return local
        }
        // When a host tells us the chat is unread on open without an explicit prior timestamp,
        // anchor immediately after the last user message (or before the first bot message) so
        // the unread bot replies still render beneath the `"New"` divider.
        if serverReportedUnreadAtOpen {
            if let lastUserAt = rows.last(where: { $0.kind == .user })?.createdAt {
                return lastUserAt
            }
            if let firstBotAt = rows.first(where: \.countsAsUnread)?.createdAt {
                return firstBotAt.addingTimeInterval(-0.001)
            }
        }
        return nil
    }

    private func syncVisitSnapshotAndPersist() {
        let newestAt = latestConversationActivityDate
        unreadTracker.syncVisit(
            focused: isScreenFocused,
            reading: isScreenReading,
            conversationKey: conversationKey,
            loaded: loadPhase == .loaded,
            lastVisitedAt: resolvedLastVisitedAtForVisit(),
            newestAt: newestAt,
            rows: rows
        )
        rebuildFeedIfUnreadDividerChanged()
        persistVisitIfNeeded(newestAt: newestAt)
    }

    private func rebuildFeedIfUnreadDividerChanged() {
        let nextRowID = unreadTracker.dividerRowID
        let nextCount = unreadTracker.unreadCount
        guard nextRowID != lastRenderedUnreadDividerRowID || nextCount != lastRenderedUnreadCount else {
            return
        }
        lastRenderedUnreadDividerRowID = nextRowID
        lastRenderedUnreadCount = nextCount
        rebuildFeed()
    }

    /// Persists `visit` mark-read AFTER `unreadTracker` has captured its visit snapshot,
    /// matching RN `GoatBotRouteScreen.tsx:218-235` (only while focused, active/reading, and connected).
    private func persistVisitIfNeeded(newestAt: Date?) {
        guard isScreenFocused,
              isScreenReading,
              loadPhase == .loaded,
              unreadTracker.visitSnapshot != nil,
              let bot,
              let chatID,
              let key = conversationKey else {
            return
        }
        let targetDate = newestAt ?? now()
        localReadStore.recordRead(for: key, at: targetDate)

        guard bot.isConnected else { return }
        let shouldPersistRemote = serverReportedUnreadAtOpen
            || unreadTracker.currentMark != nil
            || (serverLastVisitedAt != nil && newestAt.map {
                $0.timeIntervalSinceReferenceDate > serverLastVisitedAt!.timeIntervalSinceReferenceDate
            } == true)
        guard shouldPersistRemote else { return }

        let targetMs = Int64(saturating: (targetDate.timeIntervalSince1970 * 1000.0).rounded())
        let dedupKey = "\(key)::\(targetMs)"
        guard lastPersistedVisitKey != dedupKey else { return }
        lastPersistedVisitKey = dedupKey

        let captured = generation
        let serviceBotID = canonicalServiceBotID(for: bot)
        visitTask?.cancel()
        visitTask = Task { [weak self] in
            guard let self else { return }
            do {
                try await self.service.markChatRead(
                    botID: serviceBotID,
                    chatID: chatID,
                    visitedAt: targetDate
                )
                guard captured == self.generation, !Task.isCancelled else { return }
                self.serverLastVisitedAt = targetDate
                self.serverReportedUnreadAtOpen = false
            } catch is CancellationError {
                if captured == self.generation, self.lastPersistedVisitKey == dedupKey {
                    self.lastPersistedVisitKey = nil
                }
            } catch {
                // Allow a later update/reconnect to retry persisting the visit (RN `reportFailure: false`).
                if captured == self.generation, self.lastPersistedVisitKey == dedupKey {
                    self.lastPersistedVisitKey = nil
                }
            }
        }
    }

    // MARK: - Structured Question Cards (S1-03)

    public func canRespond(to request: GoatBotQuestionRequest) -> Bool {
        request.allowsSubmission
            && !questionsInFlight.contains(request.requestID)
            && !closedQuestionIDs.contains(request.requestID)
    }

    public func resolvedQuestionAnswers(for request: GoatBotQuestionRequest) -> [String: ThreadUserInputAnswer]? {
        ThreadUserInputDraft.answers(
            for: request.questions,
            drafts: questionDrafts[request.requestID] ?? [:]
        )
    }

    public func canSubmitQuestion(_ request: GoatBotQuestionRequest) -> Bool {
        canRespond(to: request) && resolvedQuestionAnswers(for: request) != nil
    }

    public func toggleQuestionOption(requestID: String, questionID: String, optionValue: String) {
        guard let request = questions.first(where: { $0.requestID == requestID }),
              let question = request.questions.first(where: { $0.id == questionID }),
              canRespond(to: request) else {
            return
        }
        var perRequest = questionDrafts[requestID] ?? [:]
        perRequest[questionID] = ThreadUserInputDraft.toggling(
            optionValue,
            in: question,
            draft: perRequest[questionID]
        )
        questionDrafts[requestID] = perRequest
        questionErrors[requestID] = nil
    }

    public func setQuestionCustomAnswer(requestID: String, questionID: String, text: String) {
        guard let request = questions.first(where: { $0.requestID == requestID }),
              let question = request.questions.first(where: { $0.id == questionID }),
              canRespond(to: request) else {
            return
        }
        var perRequest = questionDrafts[requestID] ?? [:]
        perRequest[questionID] = ThreadUserInputDraft.settingCustomAnswer(
            text,
            for: question,
            draft: perRequest[questionID]
        )
        questionDrafts[requestID] = perRequest
        questionErrors[requestID] = nil
    }

    func questionSecretScope(_ requestID: String) -> String { SecretAnswerText.scope(requestID, in: secretScope) }

    /// The typed answers of a card with each key replaced by its name.
    func hideKeysInQuestion(_ requestID: String) {
        questionDrafts[requestID] = questionDrafts[requestID]?.mapValues {
            ThreadUserInputDraftAnswer(selectedOptionValues: $0.selectedOptionValues, customAnswer: SecretAnswerText.withoutKeys($0.customAnswer))
        }
    }

    public func submitQuestion(_ request: GoatBotQuestionRequest) async {
        guard canRespond(to: request),
              let answers = resolvedQuestionAnswers(for: request),
              let bot,
              let chatID,
              SecretAnswerText.allows(answers, in: questionSecretScope(request.requestID)),
              await AIDataConsentGate.shared.confirm(aiDataRecipient, in: questionSecretScope(request.requestID)),
              self.chatID == chatID, canRespond(to: request) else {
            return
        }
        let requestID = request.requestID
        questionsInFlight.insert(requestID)
        questionErrors[requestID] = nil
        let captured = generation
        let serviceBotID = canonicalServiceBotID(for: bot)
        let wireAnswers = Self.encodeWireQuestionAnswers(request: request, answers: answers)
        do {
            try await service.answerQuestion(
                botID: serviceBotID,
                chatID: chatID,
                requestID: requestID,
                answers: wireAnswers
            )
            guard captured == generation else { return }
            locallyResolvedQuestionIDs.insert(requestID)
            questionsInFlight.remove(requestID)
            questions.removeAll { $0.requestID == requestID }
            questionDrafts.removeValue(forKey: requestID)
            questionErrors.removeValue(forKey: requestID)
            closedQuestionIDs.remove(requestID)
        } catch GoatBotServiceError.requestNoLongerOpen {
            guard captured == generation else { return }
            questionsInFlight.remove(requestID)
            closedQuestionIDs.insert(requestID)
        } catch is CancellationError {
            guard captured == generation else { return }
            questionsInFlight.remove(requestID)
        } catch {
            guard captured == generation else { return }
            questionsInFlight.remove(requestID)
            let msg = Self.message(for: error)
            questionErrors[requestID] = msg.isEmpty ? GoatBotQuestionCopy.submitFailedFallback : msg
        }
    }

    public func dismissQuestion(_ request: GoatBotQuestionRequest) async {
        guard request.dismissible,
              request.canOperate,
              !questionsInFlight.contains(request.requestID),
              !closedQuestionIDs.contains(request.requestID),
              let bot,
              let chatID else {
            return
        }
        let requestID = request.requestID
        questionsInFlight.insert(requestID)
        questionErrors[requestID] = nil
        let captured = generation
        let serviceBotID = canonicalServiceBotID(for: bot)
        do {
            try await service.dismissQuestion(
                botID: serviceBotID,
                chatID: chatID,
                requestID: requestID
            )
            guard captured == generation else { return }
            locallyResolvedQuestionIDs.insert(requestID)
            questionsInFlight.remove(requestID)
            questions.removeAll { $0.requestID == requestID }
            questionDrafts.removeValue(forKey: requestID)
            questionErrors.removeValue(forKey: requestID)
            closedQuestionIDs.remove(requestID)
        } catch GoatBotServiceError.requestNoLongerOpen {
            guard captured == generation else { return }
            questionsInFlight.remove(requestID)
            closedQuestionIDs.insert(requestID)
        } catch is CancellationError {
            guard captured == generation else { return }
            questionsInFlight.remove(requestID)
        } catch {
            guard captured == generation else { return }
            questionsInFlight.remove(requestID)
            let msg = Self.message(for: error)
            questionErrors[requestID] = msg.isEmpty ? GoatBotQuestionCopy.dismissFailedFallback : msg
        }
    }

    /// Encodes decision answers per Rust `resolve.rs:265-293`:
    /// an offered option pick stays under `"goat2:decision"` (`outcome: "decided"`), while
    /// a custom `"Something else"` typed answer uses `"goat2:decision:text"` (`outcome: "answered"`, `text` only).
    static func encodeWireQuestionAnswers(
        request: GoatBotQuestionRequest,
        answers: [String: ThreadUserInputAnswer]
    ) -> [String: ThreadUserInputAnswer] {
        guard request.kind == .decision,
              let firstQuestion = request.questions.first,
              let answer = answers[firstQuestion.id] else {
            return answers
        }
        if case .text(let raw) = answer {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            let matchesOfferedOption = firstQuestion.options.contains { $0.submitValue == trimmed }
            if !matchesOfferedOption {
                return ["goat2:decision:text": .text(trimmed)]
            }
            return ["goat2:decision": .text(trimmed)]
        }
        return answers
    }

    func applyQuestions(_ incoming: [GoatBotQuestionRequest]) {
        let filtered = incoming.filter { !locallyResolvedQuestionIDs.contains($0.requestID) }
        if questions != filtered {
            questions = filtered
        }
        let openIDs = Set(filtered.map(\.requestID))
        var nextDrafts = questionDrafts.filter { openIDs.contains($0.key) }
        for request in filtered {
            let seeded = ThreadUserInputDraft.seeded(
                request.questions,
                drafts: nextDrafts[request.requestID] ?? [:]
            )
            if !seeded.isEmpty {
                nextDrafts[request.requestID] = seeded
            }
        }
        if questionDrafts != nextDrafts { questionDrafts = nextDrafts }
        let nextInFlight = questionsInFlight.intersection(openIDs)
        if questionsInFlight != nextInFlight { questionsInFlight = nextInFlight }
        let nextClosed = closedQuestionIDs.intersection(openIDs)
        if closedQuestionIDs != nextClosed { closedQuestionIDs = nextClosed }
        let nextErrors = questionErrors.filter { openIDs.contains($0.key) }
        if questionErrors != nextErrors { questionErrors = nextErrors }
    }

    // MARK: - Bot Chat Collapsible Steps & Bot Home Work Folding

    /// RN D3 (`GoatBotScreen.activity.test.tsx:222`) & Desktop (`BotChatCleanView.test.tsx`):
    /// returns the pre-reply steps mark ONLY when inline steps are explicitly enabled (off in main/member bot chat).
    public func visibleActivityMarkBeforeRow(_ rowID: String) -> GoatBotActivityMark? {
        showsInlineActivitySteps ? activityPlacement.beforeRow[rowID] : nil
    }

    /// RN D3: returns the trailing live steps mark ONLY when inline steps are explicitly enabled.
    public var visibleTrailingActivityMark: GoatBotActivityMark? {
        showsInlineActivitySteps ? activityPlacement.trailing : nil
    }

    /// RN `GoatBotScreen.activity.test.tsx:246`: quiet live `Working` / active-work progress footer
    /// shows ONLY while the bot's computer is connected and working (never offline, never competing with approvals/questions).
    public var showsLiveStatusFooter: Bool {
        approvals.isEmpty
            && questions.isEmpty
            && personRequests.isEmpty
            && bot?.isConnected == true
            && (liveStatus != nil || !activeWork.isEmpty)
    }

    public func isActivityLineOpen(_ key: String) -> Bool {
        guard let conv = conversationKey else { return false }
        return activityMarksStore.isOpen(key: key, in: conv)
    }

    public func toggleActivityLine(_ key: String) {
        guard let conv = conversationKey else { return }
        activityMarksStore.toggle(key: key, in: conv)
    }

    public var homeWorkPartition: GoatBotHomeWorkPartition {
        GoatBotHomeWorkPartition(items: homeWorkItems)
    }

    public func toggleFinishedWork() {
        showAllFinishedWork.toggle()
    }

    public func toggleSnoozedWork() {
        showSnoozedWork.toggle()
    }

    public func isWorkDetailsExpanded(_ workID: String) -> Bool {
        expandedWorkThreadIDs.contains(workID)
    }

    public func toggleWorkDetails(_ workID: String) {
        if let idx = expandedWorkThreadIDs.firstIndex(of: workID) {
            expandedWorkThreadIDs.remove(at: idx)
        } else {
            expandedWorkThreadIDs.append(workID)
            if expandedWorkThreadIDs.count > GoatBotHomeWorkPartition.maxExpandedWorkTasks {
                expandedWorkThreadIDs.removeFirst(
                    expandedWorkThreadIDs.count - GoatBotHomeWorkPartition.maxExpandedWorkTasks
                )
            }
        }
    }

    public func isWorkActivityExpanded(_ workID: String) -> Bool {
        expandedWorkActivityIDs.contains(workID)
    }

    public func toggleWorkActivity(_ workID: String) {
        if expandedWorkActivityIDs.contains(workID) {
            expandedWorkActivityIDs.remove(workID)
        } else {
            expandedWorkActivityIDs.insert(workID)
        }
    }

    public func isWorkRowCollapsed(_ workID: String) -> Bool {
        homeWorkPartition.isWorkRowCollapsed(workID, showAllFinished: showAllFinishedWork)
    }

    public func setHomeWorkItems(_ items: [GoatBotHomeWorkItem]) {
        if homeWorkItems != items {
            homeWorkItems = items
        }
        let threads = items.map(\.thread)
        if homeWorkThreads != threads {
            homeWorkThreads = threads
        }
    }

    /// Inline bot question choice tap (RN `GoatBotQuestionCard` `onPick`).
    public func pickInlineQuestionOption(_ option: String) {
        let trimmed = option.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, chatCanSend, allowsAIData(resume: { $0.pickInlineQuestionOption(option) }) else { return }
        enqueueMessage(trimmed, attachments: [])
    }

    /// Inline bot question `"Something else"` tap: focuses the composer so the user can type their own reply.
    public func requestComposerFocusForCustomAnswer() {
        composerFocusRequestRevision &+= 1
    }

    // MARK: - Empty-Draft LiveVoiceV2 Launch (S1-04)

    /// Resolves the `LiveVoiceV2Target` for the open bot chat matching RN `GoatBotComposer.tsx:397-412`,
    /// stripping any `envID::` scope prefix so `LiveVoiceV2TargetRefBuilder` always gets valid colon-free IDs.
    public var liveVoiceTarget: LiveVoiceV2Target? {
        guard !isDemo, let bot, let chatID else { return nil }
        let parsedBot = HostScopedThreadID.parse(bot.id)
        let parsedChat = HostScopedThreadID.parse(chatID)
        let envID = (bot.machineID ?? parsedBot?.environmentID ?? parsedChat?.environmentID ?? requestedMachineID ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let rawBotID = (parsedBot?.threadID ?? bot.id).trimmingCharacters(in: .whitespacesAndNewlines)
        let rawThreadID = (parsedChat?.threadID ?? chatID).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !envID.isEmpty, !rawBotID.isEmpty, !rawThreadID.isEmpty else { return nil }
        let target = LiveVoiceV2Target(
            environmentID: envID,
            threadID: rawThreadID,
            botID: rawBotID,
            title: bot.name.isEmpty ? "GOAT Bot" : bot.name
        )
        guard target.targetRef != nil else { return nil }
        return target
    }

    public var isLiveVoicePresented: Bool { liveVoicePresentation != nil }

    /// Launches `LiveVoiceV2OverlayView` for the active bot chat (RN `LivePrimaryAction` `openLiveCall(target)`).
    @discardableResult
    public func presentLiveVoice() -> Bool {
        guard chatCanSend, !hasDraft, !showsStop, let target = liveVoiceTarget else {
            return false
        }
        onPresentLiveVoice?(target)
        liveVoicePresentation = GoatBotLiveVoicePresentation(
            target: target,
            computerName: bot?.machineName
        )
        return true
    }

    public func dismissLiveVoice() {
        liveVoicePresentation = nil
    }
}
