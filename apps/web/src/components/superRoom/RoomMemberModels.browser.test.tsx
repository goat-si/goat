import "~/index.css";
import { ProviderInstanceId, type RoomProvider } from "@goat/contracts";
import { expect, it, vi } from "vite-plus/test";
import { page, userEvent } from "vite-plus/test/browser";
import { render } from "../../../test/render";
import { RoomMemberModels } from "./RoomMemberModels";

function member(index: number, count: number): RoomProvider {
  const handle = ProviderInstanceId.make("member-" + index);
  return {
    handle,
    label: "Member " + index,
    selectionSource: "connection",
    modelSelection: { instanceId: handle, model: "model-0" },
    models: Array.from({ length: count }, (_, i) => ({
      slug: "model-" + i,
      name: i === count - 1 ? "Long".repeat(65) : "Model " + i,
    })),
  };
}

it("scrolls a large member roster and a 200-model menu in a short narrow window", async () => {
  const original = { w: innerWidth, h: innerHeight };
  await page.viewport(375, 480);
  try {
    const members = Array.from({ length: 12 }, (_, i) => member(i, i === 11 ? 200 : 2));
    const onConfirm = vi.fn();
    await using _screen = await render(
      <RoomMemberModels
        providers={members}
        creating
        busy={false}
        error=""
        onClose={() => {}}
        onConfirm={onConfirm}
      />,
    );
    const create = page.getByRole("button", { name: "Create", exact: true });
    const footerTop = create.element().getBoundingClientRect().top;
    expect(footerTop).toBeGreaterThan(0);
    expect(create.element().getBoundingClientRect().bottom).toBeLessThanOrEqual(innerHeight);
    const trigger = page.getByRole("combobox", { name: "Model" }).last();
    expect(trigger.element().getBoundingClientRect().top).toBeGreaterThan(footerTop);
    await trigger.click();
    const list = document.querySelector<HTMLElement>('[data-slot="select-list"]')!;
    expect(list.clientHeight).toBeGreaterThan(0);
    expect(list.scrollHeight).toBeGreaterThan(list.clientHeight);
    await userEvent.keyboard("{End}");
    await vi.waitFor(() => expect(list.scrollTop).toBeGreaterThan(0));
    await userEvent.keyboard("{Enter}");
    const panel = document.querySelector<HTMLElement>('[data-slot="dialog-panel"]')!;
    expect(panel.scrollWidth).toBe(panel.clientWidth);
    expect(panel.scrollHeight).toBeGreaterThan(panel.clientHeight);
    expect(trigger.element().getBoundingClientRect().right).toBeLessThanOrEqual(innerWidth);
    expect(create.element().getBoundingClientRect().top).toBeCloseTo(footerTop, 0);
    await create.click();
    expect(onConfirm.mock.calls[0]?.[0]?.[11]?.model).toBe("model-199");
  } finally {
    await page.viewport(original.w, original.h);
  }
});

it("requires an available model for each included member and at least one member", async () => {
  const props = { creating: true, busy: false, error: "", onClose: vi.fn(), onConfirm: vi.fn() };
  await using screen = await render(<RoomMemberModels {...props} providers={[]} />);
  const create = page.getByRole("button", { name: "Create", exact: true });
  await expect.element(create).toBeDisabled();
  await screen.rerender(
    <RoomMemberModels key="populated" {...props} providers={[member(0, 0), member(1, 1)]} />,
  );
  await expect.element(create).toBeDisabled();
  await page.getByRole("checkbox", { name: "Member 0" }).click();
  await expect.element(create).toBeEnabled();
  await page.getByRole("checkbox", { name: "Member 1" }).click();
  await expect.element(create).toBeDisabled();
});

it("keeps the selected OpenCode model inside the four-member dialog", async () => {
  const original = { w: innerWidth, h: innerHeight };
  try {
    const members = [member(0, 2), member(1, 2), member(2, 2), member(3, 2)];
    const slug = "opencode/deepseek-v4-flash-free";
    members[1] = {
      ...members[1]!,
      label: "OpenCode",
      models: [{ slug, name: "DeepSeek V4.1 Flash Free" }],
      modelSelection: { instanceId: members[1]!.handle, model: slug },
    };
    await using _screen = await render(
      <RoomMemberModels
        providers={members}
        creating
        busy={false}
        error=""
        onClose={() => {}}
        onConfirm={() => {}}
      />,
    );
    for (const width of [1100, 375]) {
      await page.viewport(width, 740);
      const panel = document.querySelector<HTMLElement>('[data-slot="dialog-panel"]')!;
      expect(panel.scrollWidth).toBe(panel.clientWidth);
      expect(getComputedStyle(panel).overflowX).toBe("hidden");
      expect(
        page.getByRole("dialog").element().querySelector('[data-orientation="horizontal"]'),
      ).toBeNull();
    }
  } finally {
    await page.viewport(original.w, original.h);
  }
});

it("restores excluded members and requires a replacement when a saved model disappeared", async () => {
  const one = member(1, 1),
    two = member(2, 2),
    added = member(3, 1);
  const previous = {
    excluded: [two.handle],
    selections: [
      { instanceId: one.handle, model: "removed" },
      { instanceId: two.handle, model: "model-1" },
    ],
  };
  await using _screen = await render(
    <RoomMemberModels
      previous={previous}
      providers={[one, two, added]}
      creating
      busy={false}
      error=""
      onConfirm={vi.fn()}
      onClose={vi.fn()}
    />,
  );
  const dialog = page.getByRole("dialog");
  await expect.element(dialog.getByRole("button", { name: "Create" })).toBeDisabled();
  await expect.element(dialog.getByRole("checkbox", { name: "Member 1" })).toBeChecked();
  await expect.element(dialog.getByRole("checkbox", { name: "Member 2" })).not.toBeChecked();
  await expect.element(dialog.getByRole("checkbox", { name: "Member 3" })).not.toBeChecked();
  await dialog.getByRole("checkbox", { name: "Member 2" }).click();
  expect(dialog.getByRole("combobox").last().element().textContent).toContain("model-1");
});
