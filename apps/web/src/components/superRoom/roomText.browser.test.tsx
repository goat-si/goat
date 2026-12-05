import { GTProvider, useGT } from "gt-react";
import { expect, it } from "vite-plus/test";
import { render } from "../../../test/render";
import chinese from "../../i18n/translations/zh.json";
import { roomDisplayName, roomErrorText } from "./roomText";

function RoomText() {
  const gt = useGT();
  const project = { title: "Docs" };
  return (
    <ul>
      <li>{roomDisplayName(gt, { ordinal: 3 }, project)}</li>
      <li>{roomDisplayName(gt, {}, project)}</li>
      <li>{roomDisplayName(gt, { ordinal: 1 }, { ...project, isScratch: true })}</li>
      <li>{roomDisplayName(gt, { title: "My room", ordinal: 2 }, project)}</li>
      <li>{roomErrorText(gt, "SuperRoomError: This message is no longer queued.")}</li>
      <li>
        {roomErrorText(
          gt,
          "Unknown or unavailable provider @demo. Choose an address from the room suggestions.",
        )}
      </li>
      <li>{roomErrorText(gt, "SuperRoomError: Run run:6 is not currently interruptible.")}</li>
      <li>
        {roomErrorText(gt, "Missing required results: @b (#1), @c (#5).", (handle) =>
          handle.toUpperCase(),
        )}
      </li>
      <li>
        {roomErrorText(gt, "Could not confirm that run run-b stopped. It may still be running.")}
      </li>
      <li>
        {roomErrorText(
          gt,
          "Could not confirm whether the member run stopped. It may still be running.",
        )}
      </li>
      <li>{roomErrorText(gt, "Provider diagnostic 123")}</li>
    </ul>
  );
}

it("localizes numbered and legacy room names and stored errors without translating user content", async () => {
  const view = (locale: string) => (
    <GTProvider locale={locale} translations={{ en: {}, zh: chinese }}>
      <RoomText />
    </GTProvider>
  );
  await using screen = await render(view("en"));
  await expect.element(screen.getByText("Super room #3 · Docs")).toBeVisible();
  await screen.rerender(view("zh"));
  for (const text of [
    "Super 群聊 #3 · Docs",
    "Super 群聊 · Docs",
    "Super 群聊 #1",
    "My room",
    "这条消息已离开队列。",
    "提供方 @demo 未知或不可用。请从群聊建议中选择地址。",
    "目前无法停止执行 run:6。",
    "缺少以下交付结果：@B (#1), @C (#5)。",
    "无法确认任务 run-b 是否已停止，它可能仍在运行。",
    "无法确认成员任务是否已停止，它可能仍在运行。",
    "Provider diagnostic 123",
  ]) {
    await expect.element(screen.getByText(text, { exact: true })).toBeVisible();
  }
});
