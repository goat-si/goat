import { GTProvider } from "gt-react";
import { expect, it, vi } from "vite-plus/test";
import { render } from "../../test/render";
import zh from "../i18n/translations/zh.json";
import type { SlowRpcAckRequest } from "../rpc/requestLatencyState";
import { SlowRpcRequestToastCoordinator } from "./SlowRpcRequestToastCoordinator";

const state = vi.hoisted(() => ({
  requests: [] as SlowRpcAckRequest[],
  add: vi.fn(() => "slow"),
  update: vi.fn(),
  close: vi.fn(),
}));
vi.mock("../rpc/requestLatencyState", () => ({
  useSlowRpcAckRequests: () => state.requests,
}));
vi.mock("./ui/toast", () => ({ toastManager: state }));

it("translates a pending notice in place and dismisses it after the last acknowledgement", async () => {
  state.requests = [
    {
      requestId: "1",
      tag: "thread.read",
      startedAtMs: 0,
      startedAt: new Date(0).toISOString(),
      thresholdMs: 15000,
    },
  ];
  const coordinator = (locale: string) => (
    <GTProvider locale={locale} translations={{ zh }}>
      <SlowRpcRequestToastCoordinator />
    </GTProvider>
  );
  await using screen = await render(coordinator("en"));
  expect(state.add).toHaveBeenCalledWith(
    expect.objectContaining({
      description: "1 request waiting longer than 15s.",
    }),
  );
  state.requests = [...state.requests, { ...state.requests[0]!, requestId: "2" }];
  await screen.rerender(coordinator("zh"));
  await vi.waitFor(() =>
    expect(state.update).toHaveBeenCalledWith(
      "slow",
      expect.objectContaining({
        title: "部分请求响应较慢",
        description: "2 个请求已等待超过 15 秒。",
      }),
    ),
  );
  expect(state.add).toHaveBeenCalledTimes(1);
  state.requests = [];
  await screen.rerender(coordinator("zh"));
  expect(state.close).toHaveBeenCalledWith("slow");
});
