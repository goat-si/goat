import CoreGraphics
import Foundation

/// Clicks, scrolls, text, history, reload and opening an address (Goat2LiveViewScreen handlers in
/// BrowserPreviewRouteScreen.tsx and useGoat2LiveView.ts sendInput / navigate).
extension RemoteBrowserViewModel {
    /// Maps a viewport gesture to goat2.liveViewInput events and queues them. Returns false (and sends
    /// nothing) unless this phone holds the lease.
    @discardableResult
    public func handle(_ intent: RemoteBrowserGestureIntent, containerSize: CGSize) -> Bool {
        guard hasControlLease, let frame else {
            blockedActionCount += 1
            return false
        }
        let viewportWidth = Double(control?.viewportWidth ?? frame.viewportWidth ?? frame.width)
        let viewportHeight = Double(control?.viewportHeight ?? frame.viewportHeight ?? frame.height)
        let containerWidth = Double(containerSize.width)
        let containerHeight = Double(containerSize.height)
        let mapped = { (x: Double, y: Double) in
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: x, locationY: y,
                containerWidth: containerWidth, containerHeight: containerHeight,
                viewportWidth: viewportWidth, viewportHeight: viewportHeight,
                frameWidth: Double(frame.width), frameHeight: Double(frame.height)
            )
        }
        switch intent {
        case let .click(x, y, _):
            guard let point = mapped(x, y) else {
                blockedActionCount += 1
                return false
            }
            invalidateKnownURL(for: activeTabId)
            enqueueAction(RemoteBrowserInputFactory.click(at: point))
            return true
        case .scroll:
            blockedActionCount += 1
            return false
        }
    }

    public func goBack() {
        invalidateKnownURL(for: activeTabId)
        sendCommand(.history(.back))
    }
    public func goForward() {
        invalidateKnownURL(for: activeTabId)
        sendCommand(.history(.forward))
    }
    public func reload() { sendCommand(.reload(ignoreCache: nil)) }

    /// Send (or return) in the text row.
    public func sendText() { sendText(then: nil) }

    /// Text and the key that acts on it are one action, so Enter never submits a form its text did not reach.
    func sendText(then key: RemoteBrowserKey?) {
        guard hasControlLease else {
            blockedActionCount += 1
            return
        }
        switch RemoteBrowserInputFactory.text(textDraft) {
        case .failure(.empty):
            return
        case let .success(event):
            let text = textDraft
            textDraft = ""
            returnedText = ""
            let press: [RemoteBrowserInputEvent] = key.map { [.key(action: .down, key: $0), .key(action: .up, key: $0)] } ?? []
            enqueueAction([event] + press, typed: text)
        }
    }

    /// Text the page did not get goes back in front of what was typed since (Android RemoteBrowserViewModel.type). Several come back in
    /// the order they were sent.
    private func putBack(_ text: String) {
        let earlier = textDraft.hasPrefix(returnedText) ? returnedText : ""
        textDraft = earlier + text + textDraft.dropFirst(earlier.count)
        returnedText = earlier + text
    }

    /// Go in the address field. The field never shows the page's own address.
    public func navigate() async {
        guard hasControlLease else {
            blockedActionCount += 1
            return
        }
        let url: String
        switch RemoteBrowserAddress.parse(addressDraft) {
        case let .failure(failure):
            addressError = failure.message
            return
        case let .success(normalized):
            url = normalized
        }
        addressDraft = url
        addressError = nil
        let navTargetEpoch = targetEpoch
        let navControlEpoch = controlEpoch
        navigationGeneration += 1
        let generation = navigationGeneration
        let tab = activeTabId
        isNavigating = true
        log("navigate \(RemoteBrowserRedactor.redactURL(url))")
        let isCurrent = {
            self.targetEpoch == navTargetEpoch && self.controlEpoch == navControlEpoch
                && self.navigationGeneration == generation
        }
        do {
            let state = try await service.navigate(threadId: threadId, tabId: tab, url: url)
            guard isCurrent() else {
                if navigationGeneration == generation { isNavigating = false }
                log("navigate reply dropped (target changed)")
                return
            }
            isNavigating = false
            errorMessage = nil
            if let opened = state?.tabId, opened != tab {
                // The shown tab was gone: the host opened the address in a new tab, so follow it.
                recordKnownURL(url, for: opened)
                follow(openedTab: opened)
            } else if let state {
                recordKnownURL(url, for: state.tabId ?? tab)
                control = state
            } else {
                recordKnownURL(url, for: tab)
            }
        } catch {
            guard isCurrent() else {
                if navigationGeneration == generation { isNavigating = false }
                return
            }
            isNavigating = false
            errorMessage = Self.message(for: error, fallback: RemoteBrowserL10n.string(.openFailed))
            log("navigate failed: \(Self.message(for: error, fallback: "unknown"))")
        }
    }

    /// Waits until every queued input action has been sent or dropped.
    func drainInputQueue() async {
        while let tail = inputTail {
            await tail.value
            if inputTail == tail { return }
        }
    }

    func sendCommand(_ event: RemoteBrowserInputEvent) {
        guard hasControlLease else {
            blockedActionCount += 1
            return
        }
        enqueueAction([event])
    }

    /// FIFO input. Each action waits for the previous one and re-checks the gate right before its first event.
    /// Once the first event is sent, the rest of the action (a click's mouse-up) follows to the same tab, even
    /// across a tab switch or Stop, so the host never keeps a button held. A session change ends it: the old
    /// channel is gone and the replacement session never saw the first event. The view model drops the rest once
    /// it has seen the change, and the service refuses it if the connection was replaced before that.
    /// `typed` is the text of the first event. When that is dropped or refused, the text returns to the field and the rest is not sent.
    func enqueueAction(_ events: [RemoteBrowserInputEvent], typed: String? = nil) {
        guard !events.isEmpty else { return }
        let epoch = targetEpoch
        let tab = activeTabId
        nextActionSeq += 1
        let seq = nextActionSeq
        let previous = inputTail
        inputTail = Task { [weak self] in
            await previous?.value
            guard let self else { return }
            guard self.targetEpoch == epoch, self.hasControlLease, seq > self.lastDispatchedActionSeq else {
                self.blockedActionCount += 1
                if let typed { self.putBack(typed) }
                return
            }
            self.lastDispatchedActionSeq = seq
            let session = self.sessionEpoch
            var sentOn: UInt64?
            var unsentText = typed
            for event in events {
                guard self.sessionEpoch == session else { return }
                self.log(event.diagnosticLabel)
                do {
                    sentOn = try await self.service.sendInput(
                        surface: self.surface, threadId: self.threadId, tabId: tab, event: event, session: sentOn
                    )
                    unsentText = nil
                } catch {
                    if let unsentText { self.putBack(unsentText) }
                    // A closed or replaced session ends the action: RN sends a click's down and up together on one
                    // connection (BrowserPreviewRouteScreen.tsx:391-410), so nothing more of it may reach a new one.
                    if (error as? RemoteBrowserServiceError)?.isSessionClosed == true { return }
                    if self.targetEpoch == epoch {
                        let message = Self.message(for: error, fallback: "")
                        if !message.isEmpty { self.errorMessage = message }
                    }
                    if unsentText != nil { return }
                }
            }
        }
    }
}
