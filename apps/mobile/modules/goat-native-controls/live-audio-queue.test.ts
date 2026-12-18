import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");

// freezeGuard records each Expo binding. Also cover native callbacks that can
// re-enter the module after a stop, an interruption or a replacement call.
it("serializes Android audio control and callback work away from the UI looper", () => {
  const wrapper = read("./android/src/main/java/expo/modules/goatnativecontrols/GoatLiveAudioModule.kt");
  const core = read("../../../../native/android/libs/goat-platform-core/src/main/java/si/goat/mobile/platform/GoatLiveAudioCore.kt");
  const source = wrapper + "\n" + core;
  expect(source).toContain("Executors.newSingleThreadExecutor");
  expect(wrapper.match(/\.runOnQueue\(controller\.audioScope\)/g)).toHaveLength(3);
  expect(source).not.toMatch(/Queues\.MAIN|Looper\.getMainLooper|runOnUiThread/);
  expect(core).toMatch(/TextToSpeech\(context\) \{ status ->\s*audioScope\.launch/);
  expect(wrapper).toMatch(/OnDestroy \{\s*controller\.destroy\(\)/);
  expect(core).toMatch(/fun destroy\(\) \{\s*audioScope\.launch/);
  expect(core).toContain("audioDispatcher.close()");
  expect(core).toMatch(/thread\(name = "GoatLiveAudio"\) \{[\s\S]*?recorder\.read\(/);
});

it("keeps only the UIKit foreground check on main and invalidates pending starts on iOS", () => {
  const source = read("./ios/GoatLiveAudioModule.swift");
  expect(source.match(/\.runOnQueue\(self\.audioQueue\)/g)).toHaveLength(3);
  expect(source).not.toMatch(/queue: \.main|\.sync\b/);
  expect(source.match(/DispatchQueue\.main\.async/g)).toHaveLength(1);
  expect(source).toMatch(/DispatchQueue\.main\.async \{\s*let active = UIApplication\.shared\.applicationState == \.active\s*self\.audioQueue\.async \{\s*guard self\.owner == id/);
  expect(source).toMatch(/OnDestroy \{\s*self\.audioQueue\.async/);
  expect(source).toMatch(/addObserver[\s\S]*?self\?\.audioQueue\.async/);
  expect(source).toMatch(/didFinish utterance:[^\n]*\n\s*audioQueue\.async/);
  expect(source).toMatch(/didCancel utterance:[^\n]*\n\s*audioQueue\.async/);
});

it("settles an iOS stop during the foreground check without failing the call or starting late", () => {
  const source = read("./ios/GoatLiveAudioModule.swift");
  expect(source).toMatch(/AsyncFunction\("stop"\)[\s\S]*?self\.close\(intentional: true\)/);
  expect(source).toMatch(/guard self\.owner == id else \{ return \}\s*self\.pendingStart = nil/);
  expect(source).toMatch(/if intentional \{ pending\?\.resolve\(nil\) \}/);
  expect(source).toMatch(/else \{ pending\?\.reject\("ERR_LIVE_INTERRUPTED"/);
});
