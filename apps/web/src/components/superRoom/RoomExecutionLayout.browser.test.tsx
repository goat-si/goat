import "~/index.css";
import { createPortal } from "react-dom";
import { expect, it, vi } from "vite-plus/test";
import { act, render } from "../../../test/render";
import { RoomExecutionLayout, useExecutionPanel } from "./RoomExecutionLayout";

function PreviewFixture() {
  const panel = useExecutionPanel();
  return (
    <section className="min-w-0 flex-1">
      <button onClick={() => panel.select("file")}>Preview</button>
      {panel.host && panel.selected && createPortal(<aside>File</aside>, panel.host)}
    </section>
  );
}

it("gives code half of a wide room and stacks it below a narrow conversation", async () => {
  const layout = (width: number) => (
    <div style={{ display: "flex", width, height: 700 }}>
      <RoomExecutionLayout>
        <PreviewFixture />
      </RoomExecutionLayout>
    </div>
  );
  await using screen = await render(layout(1440));
  await screen.getByRole("button", { name: "Preview" }).click();
  const bounds = () => screen.getByRole("complementary").element().getBoundingClientRect();
  expect(bounds().width).toBeCloseTo(720, -1);
  const handle = screen.getByRole("separator").element();
  using capture = vi.spyOn(handle, "setPointerCapture").mockImplementation(() => {});
  const storageKey = "goat:room-file-width";
  const previous = localStorage.getItem(storageKey);
  try {
    const from = handle.getBoundingClientRect().left;
    const pointer = { bubbles: true, pointerId: 1, button: 0 };
    await act(() => {
      handle.dispatchEvent(new PointerEvent("pointerdown", { ...pointer, clientX: from }));
      handle.dispatchEvent(new PointerEvent("pointermove", { ...pointer, clientX: from - 140 }));
      handle.dispatchEvent(new PointerEvent("pointerup", { ...pointer, clientX: from - 140 }));
    });
    expect(capture).toHaveBeenCalledWith(1);
    expect(bounds().width).toBeCloseTo(860, -1);
    expect(
      screen.getByRole("button").element().parentElement!.getBoundingClientRect().width,
    ).toBeCloseTo(580, -1);
    expect(Number(localStorage.getItem(storageKey))).toBeCloseTo(860, -1);
  } finally {
    if (previous === null) localStorage.removeItem(storageKey);
    else localStorage.setItem(storageKey, previous);
  }
  await screen.rerender(layout(560));
  expect(bounds().width).toBeCloseTo(560, -1);
  expect(bounds().top).toBeGreaterThan(
    screen.getByRole("button").element().getBoundingClientRect().bottom,
  );
});
