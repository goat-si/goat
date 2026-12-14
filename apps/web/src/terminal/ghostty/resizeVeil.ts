type Grid = { readonly cols: number; readonly rows: number };

/** The host can intentionally clamp a shared PTY. Only cover a *new*, outstanding
 * resize, and bound the indication even when another observer keeps it smaller. */
export class ResizeVeil {
  private readonly element = document.createElement("div");
  private timer: number | null = null;
  private target: Grid | null = null;

  constructor(mount: HTMLElement) {
    this.element.className = "goat-ghostty-veil";
    this.element.setAttribute("aria-hidden", "true");
    this.element.hidden = true;
    mount.append(this.element);
  }

  sent(cols: number, rows: number, shared: Grid | null): void {
    this.clear();
    if (!shared || (shared.cols === cols && shared.rows === rows)) return;
    this.target = { cols, rows };
    this.timer = window.setTimeout(() => {
      this.element.hidden = false;
      this.timer = window.setTimeout(() => this.clear(), 1000);
    }, 120);
  }

  received(grid: Grid | null): void {
    if (!grid || (grid.cols === this.target?.cols && grid.rows === this.target.rows)) this.clear();
  }

  clear(): void {
    if (this.timer !== null) window.clearTimeout(this.timer);
    this.timer = null;
    this.target = null;
    this.element.hidden = true;
  }

  dispose(): void {
    this.clear();
    this.element.remove();
  }
}
