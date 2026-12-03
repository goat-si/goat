import "../index.css";
import { GTProvider, getTranslationsSnapshot } from "gt-react";
import { expect, it, vi } from "vite-plus/test";
import { page, userEvent } from "vite-plus/test/browser";
import { render } from "../../test/render";
import { initializeI18n } from "../i18n/initializeI18n";
import { NotesPage } from "./NotesPage";

vi.mock("../state/environments", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../state/environments")>()),
  usePrimaryEnvironmentId: () => "test-hub",
}));
vi.mock("../state/query", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../state/query")>()),
  useEnvironmentQuery: () => ({ data: { ready: true, notes: [], removedPaths: new Set() } }),
}));
vi.mock("../rpc/notes/atoms", async () => {
  const { Atom } = await import("effect/reactivity");
  const permission = Atom.make(true);
  return {
    retryFailedNoteRead: vi.fn(),
    notesSubscription: () => undefined,
    notesRpc: { write: { permissionAtom: () => permission } },
  };
});
vi.mock("../state/server", async (importOriginal) => {
  const { Atom } = await import("effect/reactivity");
  const { DEFAULT_RESOLVED_KEYBINDINGS } = await import("@goat/shared/keybindings");
  return {
    ...(await importOriginal<typeof import("../state/server")>()),
    primaryServerKeybindingsAtom: Atom.make(DEFAULT_RESOLVED_KEYBINDINGS),
  };
});
vi.mock("./useCreateNote", () => ({ useCreateNote: () => vi.fn() }));
vi.mock("./NoteDetail", () => ({
  NoteLoader: ({ onExitEditor }: { onExitEditor: () => void }) => (
    <textarea
      aria-label="Draft"
      onKeyDown={(event) => {
        if (event.key === "Escape") onExitEditor();
      }}
    />
  ),
}));

it("switches the notes page, search and empty-state actions together", async () => {
  initializeI18n(() => {});
  const previous = { width: window.innerWidth, height: window.innerHeight };
  await page.viewport(1280, 800);
  try {
    await using screen = await render(<NotesPage />);
    for (const [locale, title, search, empty, create] of [
      ["de", "Notizen", "Notizen durchsuchen", "Noch keine Notizen", "Neue Notiz"],
      ["es", "Notas", "Buscar notas", "Aún no hay notas", "Nueva nota"],
      ["fr", "Notes", "Rechercher des notes", "Aucune note pour le moment", "Nouvelle note"],
      ["ja", "ノート", "ノートを検索", "まだノートがありません", "新規ノート"],
      ["ko", "노트", "노트 검색", "아직 노트가 없습니다", "새 노트"],
      ["pt-BR", "Notas", "Pesquisar notas", "Ainda não há notas", "Nova nota"],
      ["ru", "Заметки", "Поиск по заметкам", "Заметок пока нет", "Новая заметка"],
      ["zh", "笔记", "搜索笔记", "暂无笔记", "新建笔记"],
      ["en", "Notes", "Search notes", "No notes yet", "New note"],
    ] as const) {
      const translations = await getTranslationsSnapshot(locale);
      await screen.rerender(
        <GTProvider locale={locale} translations={translations}>
          <NotesPage />
        </GTProvider>,
      );
      await expect.element(screen.getByRole("heading", { name: title })).toBeVisible();
      await expect.element(screen.getByRole("searchbox", { name: search })).toBeVisible();
      await expect.element(screen.getByText(empty, { exact: true }).last()).toBeVisible();
      await expect.element(screen.getByRole("button", { name: create }).last()).toBeVisible();
    }
  } finally {
    await page.viewport(previous.width, previous.height);
  }
});

it("returns from the editor to a hidden list in a translated narrow layout", async () => {
  initializeI18n(() => {});
  const translations = await getTranslationsSnapshot("zh");
  const previous = { width: window.innerWidth, height: window.innerHeight };
  await page.viewport(390, 800);
  try {
    await using screen = await render(
      <GTProvider locale="zh" translations={translations}>
        <NotesPage path="draft.md" />
      </GTProvider>,
      { router: "/notes?path=draft.md" },
    );
    await userEvent.click(screen.getByRole("textbox", { name: "Draft" }));
    await userEvent.keyboard("{Escape}");
    await vi.waitFor(() => expect(screen.router?.state.location.searchStr).toBe(""));
  } finally {
    await page.viewport(previous.width, previous.height);
  }
});
