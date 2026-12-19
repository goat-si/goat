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
        case let .click(x, y, clickCount):
            guard let point = mapped(x, y) else {
                blockedActionCount += 1
                return false
            }
            enqueueAction(RemoteBrowserInputFactory.click(at: point, clickCount: clickCount))
            return true
        case let .scroll(x, y, deltaX, deltaY):
            guard let rect = RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: containerWidth, containerHeight: containerHeight,
                mediaWidth: Double(frame.width), mediaHeight: Double(frame.height)
            ), let point = mapped(x, y) else {
                blockedActionCount += 1
                return false
            }
            // One scale for both axes (CSS px per fitted point), with sub-pixel remainders carried forward.
            let scale = viewportWidth / rect.width
            let totalX = deltaX * scale + wheelRemainder.x
            let totalY = deltaY * scale + wheelRemainder.y
            guard let event = RemoteBrowserInputFactory.wheel(at: point, deltaX: totalX, deltaY: totalY),
                  case let .wheel(_, _, sentX, sentY, _) = event
            else {
                wheelRemainder = (totalX, totalY)
                return true
            }
            wheelRemainder = (totalX - Double(sentX), totalY - Double(sentY))
            enqueueAction([event])
            return true
        }
    }

    public func goBack() { sendCommand(.history(.back)) }
    public func goForward() { sendCommand(.history(.forward)) }
    public func reload() { sendCommand(.reload(ignoreCache: nil)) }

    /// Send (or return) in the text row.
    public func sendText() {
        guard hasControlLease else {
            blockedActionCount += 1
            return
        }
        switch RemoteBrowserInputFactory.text(textDraft) {
        case .failure(.empty):
            return
        case .failure(.tooLong):
            errorMessage = "This text is too long to send."
        case let .success(event):
            textDraft = ""
            enqueueAction([event])
        }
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
                selectTab(opened)
            } else if let state {
                control = state
            }
        } catch {
            guard isCurrent() else {
                if navigationGeneration == generation { isNavigating = false }
                return
            }
            isNavigating = false
            errorMessage = Self.message(for: error, fallback: "Could not open this address.")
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
    /// Once the first event is sent, the rest of the action (a click's mouse-up) always follows to the same tab.
    func enqueueAction(_ events: [RemoteBrowserInputEvent]) {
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
                return
            }
            self.lastDispatchedActionSeq = seq
            for event in events {
                self.log(event.diagnosticLabel)
                do {
                    try await self.service.sendInput(threadId: self.threadId, tabId: tab, event: event)
                } catch {
                    if self.targetEpoch == epoch {
                        let message = Self.message(for: error, fallback: "")
                        if !message.isEmpty { self.errorMessage = message }
                    }
                }
            }
        }
    }
}
