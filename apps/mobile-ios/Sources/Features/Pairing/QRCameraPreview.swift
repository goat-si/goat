import SwiftUI
#if canImport(AVFoundation)
@preconcurrency import AVFoundation
#endif
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

#if canImport(UIKit) && canImport(AVFoundation) && !os(macOS)
struct QRCapturePreviewRepresentable: UIViewRepresentable {
    let isRunning: Bool
    let torchOn: Bool
    let onDetectedQRCode: @MainActor (String) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(onDetectedQRCode: onDetectedQRCode)
    }

    func makeUIView(context: Context) -> QRCaptureContainerView {
        let view = QRCaptureContainerView()
        context.coordinator.attachPreview(to: view)
        context.coordinator.configureSession()
        context.coordinator.setRunning(isRunning)
        context.coordinator.setTorch(torchOn && isRunning)
        return view
    }

    func updateUIView(_ uiView: QRCaptureContainerView, context: Context) {
        context.coordinator.onDetectedQRCode = onDetectedQRCode
        context.coordinator.setRunning(isRunning)
        context.coordinator.setTorch(torchOn && isRunning)
    }

    static func dismantleUIView(_ uiView: QRCaptureContainerView, coordinator: Coordinator) {
        coordinator.stopAndTearDown()
    }

    final class Coordinator: NSObject, AVCaptureMetadataOutputObjectsDelegate, @unchecked Sendable {
        private let session = AVCaptureSession()
        private let sessionQueue = DispatchQueue(label: "si.goat.goat2.qr-capture-session", qos: .userInitiated)
        private let lock = NSLock()
        private var isConfigured = false
        private var isActive = true
        private var metadataOutput: AVCaptureMetadataOutput?
        private var _onDetectedQRCode: @MainActor (String) -> Void

        var onDetectedQRCode: @MainActor (String) -> Void {
            get { lock.withLock { _onDetectedQRCode } }
            set { lock.withLock { _onDetectedQRCode = newValue } }
        }

        private var isStillActive: Bool {
            lock.withLock { isActive }
        }

        init(onDetectedQRCode: @escaping @MainActor (String) -> Void) {
            self._onDetectedQRCode = onDetectedQRCode
            super.init()
        }

        @MainActor
        func attachPreview(to container: QRCaptureContainerView) {
            container.attachSession(session)
        }

        func configureSession() {
            sessionQueue.async { [weak self] in
                self?.configureSessionOnQueue()
            }
        }

        private func configureSessionOnQueue() {
            let shouldConfigure = lock.withLock { () -> Bool in
                guard !isConfigured, isActive else { return false }
                isConfigured = true
                return true
            }
            guard shouldConfigure else { return }

            session.beginConfiguration()
            defer { session.commitConfiguration() }

            guard LiveQRScannerView.hasCameraUsageDescription(),
                  let device = AVCaptureDevice.default(for: .video),
                  let input = try? AVCaptureDeviceInput(device: device),
                  session.canAddInput(input) else {
                return
            }
            session.addInput(input)

            let output = AVCaptureMetadataOutput()
            guard session.canAddOutput(output) else { return }
            session.addOutput(output)
            output.setMetadataObjectsDelegate(self, queue: sessionQueue)
            if output.availableMetadataObjectTypes.contains(.qr) {
                output.metadataObjectTypes = [.qr]
            }
            lock.withLock {
                metadataOutput = output
            }
        }

        func setRunning(_ shouldRun: Bool) {
            sessionQueue.async { [weak self] in
                self?.setRunningOnQueue(shouldRun)
            }
        }

        private func setRunningOnQueue(_ shouldRun: Bool) {
            if shouldRun && isStillActive {
                if !session.isRunning {
                    session.startRunning()
                }
            } else if session.isRunning {
                session.stopRunning()
            }
        }

        /// The torch follows the camera: it goes off when the scanner stops (PairingScanCard.tsx:104-106).
        func setTorch(_ on: Bool) {
            sessionQueue.async {
                guard let device = AVCaptureDevice.default(for: .video), device.hasTorch,
                      (try? device.lockForConfiguration()) != nil else { return }
                device.torchMode = on ? .on : .off
                device.unlockForConfiguration()
            }
        }

        func stopAndTearDown() {
            setTorch(false)
            lock.withLock {
                isActive = false
            }
            sessionQueue.async {
                self.performTeardownOnQueue()
            }
        }

        private func performTeardownOnQueue() {
            let output = lock.withLock { () -> AVCaptureMetadataOutput? in
                let current = metadataOutput
                metadataOutput = nil
                return current
            }
            output?.setMetadataObjectsDelegate(nil, queue: nil)
            if session.isRunning {
                session.stopRunning()
            }
        }

        func metadataOutput(
            _ output: AVCaptureMetadataOutput,
            didOutput metadataObjects: [AVMetadataObject],
            from connection: AVCaptureConnection
        ) {
            guard isStillActive else { return }
            guard let readable = metadataObjects.first as? AVMetadataMachineReadableCodeObject,
                  readable.type == .qr,
                  let stringValue = readable.stringValue,
                  !stringValue.isEmpty else {
                return
            }
            Task { @MainActor [weak self] in
                guard let self, self.isStillActive else { return }
                self.onDetectedQRCode(stringValue)
            }
        }
    }
}

final class QRCaptureContainerView: UIView {
    override class var layerClass: AnyClass {
        AVCaptureVideoPreviewLayer.self
    }

    private var previewLayer: AVCaptureVideoPreviewLayer? {
        layer as? AVCaptureVideoPreviewLayer
    }

    func attachSession(_ session: AVCaptureSession) {
        backgroundColor = UIColor(red: 0x0B / 255.0, green: 0x0B / 255.0, blue: 0x0D / 255.0, alpha: 1.0)
        previewLayer?.session = session
        previewLayer?.videoGravity = .resizeAspectFill
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        previewLayer?.frame = bounds
    }
}
#endif
