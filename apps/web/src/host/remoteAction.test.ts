import { afterEach, expect, it } from "vitest";
import { setWebLocaleForTest } from "../i18n";
import { remoteActionCaption, remoteActionDetail } from "./remoteAction";

afterEach(() => setWebLocaleForTest(null));

it("localizes the shared caption and complete action sentences in English and Korean", () => {
  const machine = { name: "mac-studio" };
  setWebLocaleForTest("en");
  expect(remoteActionCaption(machine)).toBe("Not available from this machine yet. Use GOAT on mac-studio.");
  expect(remoteActionDetail("rename", machine)).toBe("Can't rename threads on mac-studio yet.");
  expect(remoteActionDetail("snooze:custom", machine)).toBe("Can't snooze threads on mac-studio yet.");
  setWebLocaleForTest("ko");
  expect(remoteActionCaption(machine)).toBe("이 기기에서는 아직 사용할 수 없습니다. mac-studio의 GOAT에서 진행해 주세요.");
  expect(remoteActionDetail("rename", machine)).toBe("mac-studio의 스레드는 아직 이름을 변경할 수 없습니다.");
  expect(remoteActionDetail("Rename thread", machine)).toBe(remoteActionDetail("rename", machine));
  expect(remoteActionDetail("snooze:custom", machine)).toBe("mac-studio의 스레드는 아직 나중에 보도록 설정할 수 없습니다.");
  expect(remoteActionDetail("auto-settle:disabled", machine)).toBe("mac-studio의 자동 완료 설정은 아직 변경할 수 없습니다.");
});

it("has a localized sentence for every remote menu action", () => {
  const ids = ["pin", "unpin", "settle", "unsettle", "snooze", "unsnooze", "auto-settle", "rename", "regenerate-title", "archive", "delete", "fork", "fork:current", "fork:worktree", "new-thread-on-branch"];
  for (const locale of ["en", "ko"] as const) {
    setWebLocaleForTest(locale);
    for (const id of ids) {
      const text = remoteActionDetail(id, { name: "", nodeId: "remote-node" });
      expect(text, id).toContain("remote-node");
      expect(text, id).not.toBe(remoteActionCaption({ name: "", nodeId: "remote-node" }));
      expect(text, id).not.toContain("{action}");
    }
  }
});
