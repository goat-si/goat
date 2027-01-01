import "../app.css";
import "../index.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { SiteAddress } from "./SiteAddress.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("keeps the end of a long host in sight, and gives up the path first", async () => {
  const page = document.body.appendChild(document.createElement("div"));
  page.dataset.v1 = "";
  page.style.width = "220px";
  const root = createRoot(page);
  const show = async (address: string) => {
    await act(async () => root.render(<SiteAddress address={address} />));
    const text = page.querySelector("[data-site-address] bdi")!.firstChild!;
    const end = document.createRange();
    end.setStart(text, text.textContent!.length - 1);
    end.setEnd(text, text.textContent!.length);
    const [box, last, start] = [page.getBoundingClientRect(), end.getBoundingClientRect(), page.querySelector("[data-site-address] bdi")!.getBoundingClientRect()];
    const site = page.querySelector("[data-site-address]")!;
    return { whole: site.scrollWidth <= site.clientWidth, end: last.left >= box.left && last.right <= box.right + 1, start: start.left >= box.left - 1 };
  };
  expect(await show("https://accounts.google.com.a-long-name-in-the-middle.evil.example/signin?next=1")).toEqual({ whole: false, end: true, start: false });
  expect(await show("https://example.com/" + "path/".repeat(40))).toEqual({ whole: true, end: true, start: true });
  expect(await show("example.com")).toEqual({ whole: true, end: true, start: true });
  await act(async () => root.unmount());
  page.remove();
});
