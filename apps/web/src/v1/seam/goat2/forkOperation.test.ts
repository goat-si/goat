import { afterEach, describe, expect, it, vi } from "vitest";
import { forkOperation } from "./forkOperation";
import { installPalettePort, type PaletteHostPort } from "./palette/palettePort";

const notices = vi.hoisted(() => ({
  add: vi.fn((_notice: { title?: string; actionProps?: { onClick: () => void } }) => "toast"),
  update: vi.fn(), close: vi.fn(),
}));
vi.mock("../../components/ui/toast", () => ({ toastManager: notices }));

afterEach(() => { installPalettePort(null); vi.useRealTimers(); vi.clearAllMocks(); });

describe("fork operation", () => {
  it("keeps one request pending, reports progress, and opens its result when still on source", async () => {
    vi.useFakeTimers();
    const open = vi.fn();
    installPalettePort({ activeThreadId: "source" } as PaletteHostPort);
    let answer!: (result: any) => void;
    const client = { command: vi.fn(() => new Promise<any>((resolve) => { answer = resolve; })) };
    const one = forkOperation({ client, threadId: "source", open });
    await forkOperation({ client, threadId: "source", open });
    expect(client.command).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(15_000);
    expect(notices.add).toHaveBeenCalledWith(expect.objectContaining({ title: "Still forking…" }));
    answer({ ok: true, value: { threadId: "child" } });
    await one;
    expect(open).toHaveBeenCalledWith("child");
  });

  it("offers a link instead of navigating if the user left, even if they came back", async () => {
    const open = vi.fn();
    installPalettePort({ activeThreadId: "source" } as PaletteHostPort);
    let answer!: (result: any) => void;
    const client = { command: vi.fn(() => new Promise<any>((resolve) => { answer = resolve; })) };
    const pending = forkOperation({ client, threadId: "source", open });
    installPalettePort({ activeThreadId: "elsewhere" } as PaletteHostPort);
    installPalettePort({ activeThreadId: "source" } as PaletteHostPort);
    answer({ ok: true, value: { threadId: "child" } });
    await pending;
    expect(open).not.toHaveBeenCalled();
    const notice = notices.add.mock.calls.at(-1)?.[0];
    expect(notice?.title).toBe("Fork created");
    expect(notice?.actionProps?.onClick).toBeTypeOf("function");
    notice?.actionProps?.onClick();
    expect(open).toHaveBeenCalledWith("child");
  });

  it("opens a sidebar fork from an inactive source if selection stays put", async () => {
    const open = vi.fn();
    installPalettePort({ activeThreadId: "selected" } as PaletteHostPort);
    let answer!: (result: any) => void;
    const client = { command: vi.fn(() => new Promise<any>((resolve) => { answer = resolve; })) };
    const pending = forkOperation({ client, threadId: "source", open });
    installPalettePort({ activeThreadId: "selected", connected: true } as PaletteHostPort);
    answer({ ok: true, value: { threadId: "child" } });
    await pending;
    expect(open).toHaveBeenCalledWith("child");
  });

  it("offers a link when selection leaves and returns to the initially active thread", async () => {
    const open = vi.fn();
    installPalettePort({ activeThreadId: "selected" } as PaletteHostPort);
    let answer!: (result: any) => void;
    const client = { command: vi.fn(() => new Promise<any>((resolve) => { answer = resolve; })) };
    const pending = forkOperation({ client, threadId: "source", open });
    installPalettePort({ activeThreadId: "elsewhere" } as PaletteHostPort);
    installPalettePort({ activeThreadId: "selected" } as PaletteHostPort);
    answer({ ok: true, value: { threadId: "child" } });
    await pending;
    expect(open).not.toHaveBeenCalled();
    expect(notices.add).toHaveBeenCalledWith(expect.objectContaining({ title: "Fork created", actionProps: expect.objectContaining({ children: "Open fork" }) }));
  });

  it("shows late failure", async () => {
    vi.useFakeTimers();
    installPalettePort({ activeThreadId: "source" } as PaletteHostPort);
    let answer!: (result: any) => void;
    const client = { command: vi.fn(() => new Promise<any>((resolve) => { answer = resolve; })) };
    const pending = forkOperation({ client, threadId: "source", open: vi.fn() });
    await vi.advanceTimersByTimeAsync(16_000);
    answer({ ok: false, error: { message: "failed" } });
    await pending;
    expect(notices.add).toHaveBeenCalledWith(expect.objectContaining({ title: "Could not fork thread", description: "failed" }));
  });

  it("keeps an unknown fork blocked across reconnect instead of sending a second request", async () => {
    installPalettePort({ activeThreadId: "source" } as PaletteHostPort);
    const client = { command: vi.fn().mockResolvedValue({ ok: false, error: { code: "unknown_outcome", reason: "disconnected", message: "Lost connection" } }) };
    await forkOperation({ client, threadId: "source", open: vi.fn() });
    // A fresh palette snapshot represents reconnect; retry still must not create a new fork.
    installPalettePort({ activeThreadId: "source", connected: true } as PaletteHostPort);
    notices.add.mockClear();
    await forkOperation({ client, threadId: "source", open: vi.fn() });
    expect(client.command).toHaveBeenCalledTimes(1);
    expect(notices.add).toHaveBeenCalledWith(expect.objectContaining({ title: "Fork outcome unknown", timeout: 0, description: expect.stringMatching(/thread list/i) }));
  });
});
