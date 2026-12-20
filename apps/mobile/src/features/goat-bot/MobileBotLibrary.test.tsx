import { formatMessage } from "generaltranslation";
import { hashSource } from "generaltranslation/id";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import {
  ChannelGatewayError,
  EnvironmentAuthorizationError,
  EnvironmentId,
  type ChannelReadBotArtifactInput,
} from "@goat2/contracts";
import * as Base64 from "effect/encoding/Base64";

const fs = vi.hoisted(() => ({
  directories: new Set<string>(),
  written: new Map<string, Uint8Array>(),
  deleted: [] as string[],
}));
const state = vi.hoisted(() => ({
  data: null as unknown,
  cause: null as unknown,
  refresh: vi.fn(),
  requested: vi.fn(),
  files: new Map<string, { mimeType: string; bytes: Uint8Array }>(),
  gate: null as Promise<void> | null,
  answered: 0,
  share: vi.fn(),
  available: vi.fn(),
}));
vi.mock("expo-file-system", () => {
  class Directory {
    readonly uri: string;
    constructor(...parts: Array<string | Directory>) {
      this.uri = parts.map((part) => (typeof part === "string" ? part : part.uri)).join("/");
    }
    get name(): string {
      return this.uri.split("/").at(-1)!;
    }
    get exists(): boolean {
      return fs.directories.has(this.uri);
    }
    create(): void {
      fs.directories.add(this.uri);
    }
    list(): Directory[] {
      return [];
    }
    delete(): void {
      fs.deleted.push(this.uri);
      fs.directories.delete(this.uri);
      for (const uri of fs.written.keys())
        if (uri.startsWith(`${this.uri}/`)) fs.written.delete(uri);
    }
  }
  class File {
    readonly uri: string;
    constructor(source: Directory | string, name?: string) {
      this.uri = typeof source === "string" ? source : `${source.uri}/${encodeURIComponent(name!)}`;
    }
    write(bytes: Uint8Array): void {
      fs.written.set(this.uri, bytes);
    }
  }
  return { Directory, File, Paths: { cache: "file:///cache" } };
});
vi.mock("expo-sharing", () => ({ isAvailableAsync: state.available, shareAsync: state.share }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "00000000-0000-4000-8000-000000000000" }));
// A fixed "now", so the day headings do not depend on when the test runs; a test may move it.
const LIBRARY_NOW = Date.parse("2026-11-08T12:00:00.000Z");
const clock = vi.hoisted(() => ({ now: 0 }));
vi.mock("../../lib/clock", () => ({ useNowMinuteMs: () => clock.now || LIBRARY_NOW }));
vi.mock("react-native", () => ({
  StyleSheet: { hairlineWidth: 1 },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  TextInput: (props: {
    accessibilityLabel?: string;
    value?: string;
    onChangeText?: (text: string) => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel}
      value={props.value}
      onChange={(event) => props.onChangeText?.(event.target.value)}
    />
  ),
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Image: ({
    source,
    accessibilityLabel,
  }: {
    source: { uri: string };
    accessibilityLabel?: string;
  }) => <img src={source.uri} alt={accessibilityLabel} />,
  Modal: ({ children, visible }: { children?: ReactNode; visible: boolean }) =>
    visible ? <section aria-label="Preview">{children}</section> : null,
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
  }) => (
    <button onClick={onPress} disabled={disabled} aria-label={accessibilityLabel}>
      {children}
    </button>
  ),
}));
vi.mock("react-native-svg", () => ({
  default: (props: { testID?: string; width?: number; height?: number; viewBox?: string; children?: ReactNode }) => (
    <svg data-testid={props.testID} width={props.width} height={props.height} viewBox={props.viewBox}>
      {props.children}
    </svg>
  ),
  Path: (props: { d?: string }) => <path d={props.d} />,
}));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../../state/channels", () => ({
  channelEnvironment: {
    listBotArtifacts: (target: unknown) => {
      state.requested(target);
      return "artifacts";
    },
    readBotArtifact: {},
  },
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: (atom: unknown) => ({
    data: atom === null ? null : state.data,
    cause: atom === null ? null : state.cause,
    error: state.cause === null ? null : "failed",
    isPending: false,
    isSuccess: state.data !== null,
    refresh: state.refresh,
  }),
}));
vi.mock("@goat2/client-runtime/state/runtime", async (original) => ({
  ...(await original<typeof import("@goat2/client-runtime/state/runtime")>()),
  runAtomCommand: async (
    _registry: unknown,
    _command: unknown,
    { input }: { input: ChannelReadBotArtifactInput },
  ) => {
    if (state.gate) await state.gate;
    state.answered += 1;
    const file = state.files.get(input.relativePath);
    if (!file)
      return { _tag: "Success", value: { status: "busy", relativePath: input.relativePath } };
    return {
      _tag: "Success",
      value: {
        status: "chunk",
        relativePath: input.relativePath,
        mimeType: file.mimeType,
        size: file.bytes.length,
        offset: 0,
        bytesBase64: Base64.encode(file.bytes),
        version: "v1",
        done: true,
      },
    };
  },
}));
import { MobileBotLibrary } from "./MobileBotLibrary";
import { botFileReads } from "@goat2/client-runtime/goatBot";
import { SafeGTContext, type SafeGTFn } from "../../i18n/safeGT";
import ko from "../../i18n/translations/ko.json";
// The Library imports these on the first open/share; loading them here keeps dynamic imports out of the open's wait.
import "../../lib/attachmentDownload";
import "../../lib/shareFileFromSource";

const environmentId = EnvironmentId.make("env");
const pdf = new Uint8Array([37, 80, 68, 70]);
const png = new Uint8Array([137, 80, 78, 71]);
const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | undefined;
afterEach(async () => {
  if (root) await act(async () => root?.unmount());
  root = undefined;
  container.remove();
});
function setup(options: { data?: unknown; cause?: unknown } = {}) {
  // The shared Library read lane is one module instance; each test starts it empty.
  botFileReads.clear();
  state.data =
    options.data === undefined
      ? {
          artifacts: [
            { relativePath: "deck.pdf", size: 4, modifiedAt: "2026-11-07T10:00:00.000Z" },
            { relativePath: "charts/chart.png", size: 4, modifiedAt: "2026-11-06T10:00:00.000Z" },
          ],
          truncated: false,
        }
      : options.data;
  state.cause = options.cause ?? null;
  state.refresh.mockReset();
  state.requested.mockReset();
  state.gate = null;
  state.answered = 0;
  state.files = new Map([
    ["deck.pdf", { mimeType: "application/pdf", bytes: pdf }],
    ["charts/chart.png", { mimeType: "image/png", bytes: png }],
  ]);
  state.share.mockReset();
  state.share.mockResolvedValue(undefined);
  state.available.mockReset();
  state.available.mockResolvedValue(true);
  fs.directories.clear();
  fs.written.clear();
  fs.deleted = [];
  clock.now = 0;
}
type Props = Partial<Parameters<typeof MobileBotLibrary>[0]>;
async function render(props: Props = {}) {
  document.body.appendChild(container);
  if (!root) root = createRoot(container);
  await act(async () =>
    root?.render(<MobileBotLibrary environmentId={environmentId} connected supported {...props} />),
  );
}
const button = (label: string) =>
  [...container.querySelectorAll("button")].find(
    (item) => item.getAttribute("aria-label") === label || item.textContent === label,
  );
async function press(label: string) {
  const target = button(label);
  expect(target, label).toBeDefined();
  await act(async () => target?.click());
  // A row is disabled while a file opens; the open is over when none is.
  await vi.waitFor(
    async () => {
      await act(async () => {});
      expect([...container.querySelectorAll("button")].some((item) => item.disabled)).toBe(false);
    },
    { timeout: 5_000 },
  );
}
const kept = () => [...fs.written.keys()];

it("lists files newest first with their size", async () => {
  setup();
  await render();
  const text = container.textContent ?? "";
  expect(text.indexOf("deck.pdf")).toBeLessThan(text.indexOf("chart.png"));
  expect(text).toContain("4 B");
  expect(state.refresh).toHaveBeenCalledTimes(1);
});

it("says when GOAT Bot has saved nothing yet, and when the server is older", async () => {
  setup({ data: { artifacts: [], truncated: false } });
  await render();
  expect(container.textContent).toContain("Files GOAT Bot saves will appear here.");
  await render({ supported: false });
  expect(container.textContent).toContain("Files need a newer GOAT server.");
});

it("offline says so and loads once GOAT Bot is back", async () => {
  setup();
  await render({ connected: false });
  expect(container.textContent).toContain("Files are unavailable while GOAT Bot is offline.");
  expect(state.requested).not.toHaveBeenCalled();
  await render({ connected: true });
  expect(container.textContent).toContain("deck.pdf");
});

it("says its offline, older-server and empty states in the person's language", async () => {
  const koGT: SafeGTFn = (source, vars) => {
    const translated = (ko as Record<string, string>)[hashSource({ source, dataFormat: "ICU" })];
    expect(translated, source).toBeDefined();
    return formatMessage(translated ?? source, { locales: "ko", variables: vars as Record<string, string> });
  };
  const renderKo = async (props: Props = {}) => {
    document.body.appendChild(container);
    if (!root) root = createRoot(container);
    await act(async () =>
      root?.render(
        <SafeGTContext value={koGT}>
          <MobileBotLibrary environmentId={environmentId} connected supported {...props} />
        </SafeGTContext>,
      ),
    );
  };
  setup({ data: { artifacts: [], truncated: false } });
  await renderKo({ connected: false });
  expect(container.textContent).toBe("GOAT Bot이(가) 오프라인이라 파일을 볼 수 없어요.");
  await renderKo({ supported: false });
  expect(container.textContent).toBe("파일을 보려면 더 최신 버전의 GOAT 서버가 필요해요.");
  await renderKo({ botName: "Scout" });
  expect(container.textContent).toContain("아직 파일이 없어요");
  expect(container.textContent).toContain("Scout이(가) 저장한 파일이 여기에 표시돼요.");
  expect(container.textContent).toContain("이 컴퓨터에서 모든 봇이 저장한 파일이에요. 봇별로 나뉘어 있지 않아요.");
});

it.each([
  {
    name: "missing filesystem read",
    cause: new EnvironmentAuthorizationError({ message: "no", requiredScope: "filesystem:read" }),
    copy: "This device can't read GOAT Bot's files.",
    retry: false,
  },
  {
    name: "not GOAT Bot's home",
    cause: new ChannelGatewayError({ reason: "not_home" }),
    copy: "GOAT Bot's files are on its home computer.",
    retry: false,
  },
  {
    name: "other failure",
    cause: new Error("socket"),
    copy: "Couldn't load GOAT Bot's files.",
    retry: true,
  },
])("shows why files cannot load: $name", async ({ cause, copy, retry }) => {
  setup({ data: null, cause });
  await render();
  expect(container.textContent).toContain(copy);
  expect(button("Try again") !== undefined).toBe(retry);
});

it("a shared file goes to the share sheet and its copy stays for the receiving app", async () => {
  setup();
  await render();
  await press("Open deck.pdf");
  expect(state.share).toHaveBeenCalledWith(
    expect.stringContaining("deck.pdf"),
    expect.objectContaining({ mimeType: "application/pdf", dialogTitle: "deck.pdf" }),
  );
  expect([...fs.written.values()]).toEqual([pdf]);
  expect(fs.deleted).toEqual([]);
});

it("a share that fails says so and deletes the copy", async () => {
  setup();
  state.share.mockRejectedValue(new Error("no"));
  await render();
  await press("Open deck.pdf");
  expect(container.textContent).toContain("Could not open the share sheet. Try again.");
  expect(kept()).toEqual([]);
  expect(fs.deleted).toHaveLength(1);
});

it("leaving while a file is still opening keeps nothing", async () => {
  setup();
  let release = () => {};
  state.gate = new Promise((resolve) => {
    release = resolve;
  });
  await render();
  const open = button("Open deck.pdf");
  await act(async () => open?.click());
  await act(async () => root?.unmount());
  root = undefined;
  await act(async () => release());
  await vi.waitFor(() => expect(state.answered).toBe(1));
  await act(async () => {});
  expect(kept()).toEqual([]);
  expect(state.share).not.toHaveBeenCalled();
});

it("an image opens in the app and closing it deletes the copy", async () => {
  setup();
  await render();
  await press("Open chart.png");
  const image = container.querySelector("img");
  expect(image?.getAttribute("alt")).toBe("chart.png");
  expect(fs.written.get(image?.getAttribute("src") ?? "")).toEqual(png);
  await press("Close");
  expect(container.querySelector("img")).toBeNull();
  expect(kept()).toEqual([]);
});

it("an image shared from its preview keeps its copy after closing", async () => {
  setup();
  await render();
  await press("Open chart.png");
  await press("Share");
  expect(state.share).toHaveBeenCalledTimes(1);
  await press("Close");
  expect(kept()).toHaveLength(1);
});

it("leaving with an image preview open deletes the copy", async () => {
  setup();
  await render();
  await press("Open chart.png");
  expect(kept()).toHaveLength(1);
  await act(async () => root?.unmount());
  root = undefined;
  expect(kept()).toEqual([]);
});

it("says a busy open is taking too long, never that another file is still opening", async () => {
  setup();
  state.files.delete("deck.pdf");
  await render();
  await press("Open deck.pdf");
  expect(container.textContent).toContain(
    "deck.pdf is taking too long to open. Try again in a moment.",
  );
  expect(container.textContent).not.toContain("still opening");
});

it("says when this device cannot share files", async () => {
  setup();
  state.available.mockResolvedValue(false);
  await render();
  await press("Open deck.pdf");
  expect(container.textContent).toContain("Sharing isn't available on this device.");
  expect(kept()).toEqual([]);
});
it("an image preview says why sharing did not start", async () => {
  setup();
  state.available.mockResolvedValue(false);
  await render();
  await press("Open chart.png");
  await press("Share");
  expect(container.textContent).toContain(
    "Saving and sharing files is unavailable on this device.",
  );
  state.available.mockResolvedValue(true);
  state.share.mockRejectedValue(new Error("no"));
  await press("Share");
  expect(container.textContent).toContain("Could not open the share sheet. Try again.");
});

const file = (relativePath: string, modifiedAt: string) => ({ relativePath, size: 4, modifiedAt });
const headings = () =>
  [...container.querySelectorAll("span")]
    .filter((span) => span.parentElement?.firstElementChild === span && !span.closest("button"))
    .map((span) => span.textContent ?? "");

it("puts the files under Today, This week and Older, newest first", async () => {
  // Noon UTC keeps each file on the same calendar day in every test time zone.
  setup({
    data: {
      artifacts: [
        file("today.md", "2026-11-08T12:00:00.000Z"),
        file("yesterday.md", "2026-11-07T12:00:00.000Z"),
        file("wednesday.md", "2026-11-04T12:00:00.000Z"),
        file("last-week.md", "2026-10-30T12:00:00.000Z"),
        file("two-years-ago.md", "2024-11-08T12:00:00.000Z"),
      ],
      truncated: false,
    },
  });
  await render();
  const text = container.textContent ?? "";
  const order = [
    "Today",
    "today.md",
    "This week",
    "yesterday.md",
    "wednesday.md",
    "Older",
    "last-week.md",
    "two-years-ago.md",
  ].map((part) => text.indexOf(part));
  expect(order.every((at) => at >= 0)).toBe(true);
  expect(order).toEqual([...order].sort((x, y) => x - y));
  expect(headings()).toEqual(["Today", "This week", "Older"]);
});

it("keeps the focused row when Today becomes This week at midnight", async () => {
  // Local times, so midnight is the device's midnight whatever the test time zone.
  setup({
    data: {
      artifacts: [file("deck.pdf", new Date(2026, 10, 8, 10, 0).toISOString())],
      truncated: false,
    },
  });
  clock.now = new Date(2026, 10, 8, 23, 59).getTime();
  await render();
  expect(headings()).toEqual(["Today"]);
  const row = button("Open deck.pdf");
  act(() => row?.focus());
  expect(document.activeElement).toBe(row);
  clock.now = new Date(2026, 10, 9, 0, 1).getTime();
  // The minute clock ticks over; the list draws again in place.
  await act(async () =>
    root?.render(<MobileBotLibrary environmentId={environmentId} connected supported />),
  );
  expect(headings()).toEqual(["This week"]);
  expect(button("Open deck.pdf")).toBe(row);
  expect(document.activeElement).toBe(row);
});

async function search(text: string) {
  const field = container.querySelector<HTMLInputElement>(
    'input[aria-label="Search GOAT Bot\'s files"]',
  );
  expect(field).not.toBeNull();
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  await act(async () => {
    setValue?.call(field, text);
    field?.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const rows = () =>
  [...container.querySelectorAll("button")]
    .map((item) => item.getAttribute("aria-label") ?? "")
    .filter((label) => label.startsWith("Open "))
    .map((label) => label.slice("Open ".length));

it("searches the paths and filters All, Media and Files", async () => {
  setup({
    data: {
      artifacts: [
        file("deck.pdf", "2026-11-08T12:00:00.000Z"),
        file("charts/chart.png", "2026-11-08T11:00:00.000Z"),
        file("notes/plan.md", "2026-11-07T12:00:00.000Z"),
        file("clips/demo.mov", "2026-11-01T12:00:00.000Z"),
      ],
      truncated: false,
    },
  });
  await render();
  expect(rows()).toEqual(["deck.pdf", "chart.png", "plan.md", "demo.mov"]);
  await press("Media");
  expect(rows()).toEqual(["chart.png", "demo.mov"]);
  await press("Files");
  expect(rows()).toEqual(["deck.pdf", "plan.md"]);
  await search("NOTES");
  expect(rows()).toEqual(["plan.md"]);
  await press("All");
  await search("chart");
  expect(rows()).toEqual(["chart.png"]);
  await search("budget");
  expect(rows()).toEqual([]);
  expect(container.textContent).toContain("No files match “budget”.");
});

it("says the Library holds every bot's files on this computer, and when the list was cut", async () => {
  setup();
  await render({ botName: "Scout" });
  expect(container.textContent).toContain(
    "Files every bot saved on this computer. They aren't kept apart per bot.",
  );
  expect(container.textContent).not.toContain("Showing the newest");
  setup({
    data: {
      artifacts: [file("deck.pdf", "2026-11-08T12:00:00.000Z")],
      truncated: true,
    },
  });
  await render({ botName: "Scout" });
  expect(container.textContent).toContain(
    "Showing the newest 1 files only. Older files aren't listed.",
  );
  setup({ data: { artifacts: [], truncated: false } });
  await render({ botName: "Scout" });
  expect(container.textContent).toContain("Files Scout saves will appear here.");
  expect(container.textContent).toContain("They aren't kept apart per bot.");
});

it("shows twenty files and Show more adds the rest", async () => {
  setup({
    data: {
      artifacts: Array.from({ length: 25 }, (_, index) =>
        file(`file-${String(index).padStart(2, "0")}.txt`, "2026-11-08T12:00:00.000Z"),
      ),
      truncated: false,
    },
  });
  await render();
  expect(rows()).toHaveLength(20);
  await press("Show more (5)");
  expect(rows()).toHaveLength(25);
  expect(button("Show more (5)")).toBeUndefined();
});

it("reads nothing until the Library tab is open", async () => {
  setup();
  await render({ active: false });
  expect(state.requested).not.toHaveBeenCalled();
  expect(state.refresh).not.toHaveBeenCalled();
  await render({ active: true });
  expect(state.requested).toHaveBeenCalledWith({ environmentId, input: {} });
  expect(state.refresh).toHaveBeenCalledTimes(1);
});

it("renders 6 monochrome file-type SVG icons and keeps metadata lines at most 1 middot", async () => {
  setup({
    data: {
      artifacts: [
        file("shots/a.png", "2026-11-08T12:00:00.000Z"),
        file("clips/b.mp4", "2026-11-08T12:00:00.000Z"),
        file("src/c.tsx", "2026-11-08T12:00:00.000Z"),
        file("docs/d.pdf", "2026-11-08T12:00:00.000Z"),
        file("dist/e.zip", "2026-11-08T12:00:00.000Z"),
        file("raw/f.bin", "2026-11-08T12:00:00.000Z"),
      ],
      truncated: false,
    },
  });
  await render();
  for (const kind of ["image", "video", "file-code", "file-text", "archive", "file"]) {
    expect(container.querySelector(`[data-testid="library-file-icon-${kind}"]`)).not.toBeNull();
  }
  const spans = [...container.querySelectorAll("span")];
  for (const span of spans) {
    const middots = (span.textContent ?? "").split(" · ").length - 1;
    expect(middots).toBeLessThanOrEqual(1);
  }
});
