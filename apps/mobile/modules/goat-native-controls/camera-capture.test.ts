import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, it } from "vite-plus/test";

const read = (path: string) => readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8");

// Take Photo closed the iOS app (TestFlight 29947809, 29950872). These are the presenter's guards
// against the native ways a camera can abort an app; the Swift compile proves the rest.
it("the iOS camera presenter is registered and checks the camera before choosing it", () => {
  const config = JSON.parse(read("./expo-module.config.json")) as {
    apple: { modules: string[] };
  };
  expect(config.apple.modules).toContain("GoatCameraCaptureModule");

  const swift = read("./ios/GoatCameraCaptureModule.swift");
  // UIImagePickerController raises NSInvalidArgumentException for a source type the device lacks.
  const availability = swift.indexOf("UIImagePickerController.isSourceTypeAvailable(.camera)");
  expect(availability).toBeGreaterThan(-1);
  expect(availability).toBeLessThan(swift.indexOf("picker.sourceType = .camera"));
  // iOS terminates an app that opens the camera without a usage description.
  expect(swift).toContain('Bundle.main.object(forInfoDictionaryKey: "NSCameraUsageDescription")');
  expect(swift).toContain("AVCaptureDevice.requestAccess(for: .video)");
  // The React Native surface stays in the window while the camera is up.
  expect(swift).toContain("picker.modalPresentationStyle = .overFullScreen");
  expect(swift).toContain('AsyncFunction("captureAsync")');
  expect(swift).toContain(".runOnQueue(.main)");
  // Every path resolves; nothing rejects or traps.
  expect(swift).not.toMatch(/promise\.reject|fatalError|try!|as! /);
});
