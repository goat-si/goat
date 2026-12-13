import { readFileSync } from "node:fs";
import { expect, it } from "vite-plus/test";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");

// freezeGuard records each Expo binding. Also cover native callbacks that can
// re-enter the module after a stop, an interruption or a replacement call.
it("serializes Android audio control and callback work away from the UI looper", () => {
  const source = read("./android/src/main/java/expo/modules/goatnativecontrols/GoatLiveAudioModule.kt");
  expect(source).toContain("Executors.newSingleThreadExecutor");
  expect(source.match(/\.runOnQueue\(audioScope\)/g)).toHaveLength(3);
  expect(source).not.toMatch(/Queues\.MAIN|Looper\.getMainLooper|runOnUiThread/);
  expect(source).toMatch(/TextToSpeech\(context\) \{ status ->\s*audioScope\.launch/);
  expect(source).toMatch(/OnDestroy \{\s*audioScope\.launch/);
  expect(source).toContain("audioDispatcher.close()");
  expect(source).toMatch(/thread\(name = "GoatLiveAudio"\) \{[\s\S]*?recorder\.read\(/);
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
