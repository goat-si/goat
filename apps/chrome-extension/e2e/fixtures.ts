// Dual-origin loopback HTTP fixture servers for real-Chromium @goat2/chrome-extension E2E tests.
import { readFileSync } from "node:fs";
import * as http from "node:http";
import type { AddressInfo } from "node:net";

export interface FixtureServers {
  readonly originA: string;
  readonly originB: string;
  readonly crossSiteOriginB: string;
  readonly portA: number;
  readonly portB: number;
  close(): Promise<void>;
}

function sendHtml(
  res: http.ServerResponse,
  html: string,
  extraHeaders: Record<string, string> = {},
): void {
  res.writeHead(200, {
    "Content-Type": "text/html; charset=utf-8",
    "Cache-Control": "no-store",
    ...extraHeaders,
  });
  res.end(html);
}

function listenOnLoopback(server: http.Server): Promise<number> {
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      server.removeListener("error", reject);
      const addr = server.address();
      if (addr === null || typeof addr === "string") {
        reject(new Error("Failed to resolve loopback TCP port"));
        return;
      }
      resolve((addr as AddressInfo).port);
    });
  });
}

function closeServer(server: http.Server): Promise<void> {
  return new Promise((resolve) => {
    server.close(() => resolve());
  });
}

export async function startFixtureServers(): Promise<FixtureServers> {
  let portA = 0;
  let portB = 0;

  const serverA = http.createServer((req, res) => {
    const pathname = new URL(req.url ?? "/", "http://127.0.0.1").pathname;

    if (pathname === "/login") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>GOAT E2E Login Fixture</title>
  <style>
    body { font-family: system-ui, sans-serif; margin: 40px; background: #ffffff; color: #111111; }
    label { display: block; margin-bottom: 12px; }
    input { display: block; width: 280px; height: 32px; padding: 4px 8px; font-size: 14px; }
    button { width: 160px; height: 36px; font-size: 14px; margin-top: 8px; }
  </style>
</head>
<body>
  <h1>Account Login</h1>
  <form id="login-form">
    <label>Username <input id="username" name="username" type="text" autocomplete="username" /></label>
    <label>Password <input id="password" name="password" type="password" autocomplete="current-password" value="S3cr3tPass!" /></label>
    <label>Card Number <input id="card-number" name="cardnumber" type="text" autocomplete="cc-number" value="4111-2222-3333-4444" /></label>
    <button id="submit-btn" type="button">Submit Form</button>
  </form>
  <p id="status">idle</p>
  <script>
    let clicks = 0;
    document.getElementById("submit-btn").addEventListener("click", () => {
      clicks += 1;
      const user = document.getElementById("username").value;
      document.getElementById("status").textContent = "submitted:" + user + ":" + clicks;
    });
  </script>
</body>
</html>`,
      );
      return;
    }

    if (pathname === "/user-tab") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>User Owned Vault Page</title>
</head>
<body>
  <h1>User Vault</h1>
  <input id="secret-input" name="api_secret" type="password" autocomplete="new-password" />
  <button id="submit-secret" type="button">Verify Secret Length</button>
  <p id="secret-length">0</p>
  <script>
    document.getElementById("submit-secret").addEventListener("click", () => {
      const val = document.getElementById("secret-input").value;
      document.getElementById("secret-length").textContent = String(val.length);
    });
  </script>
</body>
</html>`,
      );
      return;
    }

    if (pathname === "/checkout") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en"><head><meta charset="utf-8" /><title>Checkout</title></head>
<body>
  <h1>Checkout</h1>
  <button id="pay" type="button" style="width:180px;height:44px">Pay now</button>
  <p id="payment-status">idle</p>
  <script>document.getElementById("pay").addEventListener("click", () => { document.getElementById("payment-status").textContent = "paid"; });</script>
</body></html>`,
      );
      return;
    }

    if (pathname === "/oauth/authorize") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en"><head><meta charset="utf-8" /><title>Authorize access</title></head>
<body>
  <h1>Authorize access</h1>
  <p>A local fixture requests access to the account.</p>
  <button id="allow" type="button" style="width:180px;height:44px">Allow</button>
  <p id="consent-status">idle</p>
  <script>document.getElementById("allow").addEventListener("click", () => { document.getElementById("consent-status").textContent = "approved"; });</script>
</body></html>`,
      );
      return;
    }

    if (pathname === "/sensitive-inputs") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en"><head><meta charset="utf-8" /><title>Profile verification</title></head>
<body>
  <h1>Profile verification</h1>
  <label>Display name <input id="ordinary" name="display_name" type="text" /></label>
  <label>Password <input id="password" name="password" type="password" autocomplete="current-password" /></label>
  <label>One-time code <input id="otp" name="otp" type="text" autocomplete="one-time-code" /></label>
  <label>API credential <input id="api-key" name="api_key" type="text" autocomplete="off" /></label>
  <label>Card number <input id="card" name="card_number" type="text" autocomplete="cc-number" /></label>
  <script>
    const requested = new URLSearchParams(location.search).get("focus") || "ordinary";
    const target = document.getElementById(requested);
    if (target) target.focus();
  </script>
</body></html>`,
      );
      return;
    }

    if (pathname === "/shadow-field") {
      // One focused field two open shadow roots deep; "tampered" replaces the DOM functions an inspection would use.
      const query = new URL(req.url ?? "/", "http://127.0.0.1").searchParams;
      const fields: Record<string, string> = {
        password: '<input type="password">',
        korean: "<label>비밀번호 확인 <input></label>",
        passcode: '<input placeholder="패스코드">',
        dots: '<input style="-webkit-text-security: disc">',
      };
      sendHtml(
        res,
        `<!doctype html>
<html lang="ko"><head><meta charset="utf-8" /><title>Profile</title></head>
<body>
  <h1>Profile</h1>
  <div id="host"></div>
  <script>
    const outer = document.getElementById("host").attachShadow({ mode: "open" });
    outer.innerHTML = "<section><div></div></section>";
    const inner = outer.querySelector("div").attachShadow({ mode: "open" });
    inner.innerHTML = ${JSON.stringify(fields[query.get("field") ?? ""] ?? "<label>Display name <input></label>")};
    window.field = inner.querySelector("input");
    window.field.focus();
    const box = window.field.getBoundingClientRect();
    window.fieldPoint = { x: box.left + box.width / 2, y: box.top + box.height / 2 };
    if (${query.has("tampered")}) {
      for (const proto of [Document.prototype, DocumentFragment.prototype, Element.prototype]) proto.querySelectorAll = () => [];
      Element.prototype.getAttribute = () => "";
      Document.prototype.elementsFromPoint = ShadowRoot.prototype.elementsFromPoint = () => [];
      for (const [proto, name] of [[Element.prototype, "shadowRoot"], [Document.prototype, "activeElement"], [HTMLInputElement.prototype, "type"]]) {
        Object.defineProperty(proto, name, { get: () => null });
      }
    }
  </script>
</body></html>`,
      );
      return;
    }

    if (pathname === "/framed-secret") {
      // A page whose focus sits in an iframe: same origin (readable) or another site (not readable from here).
      const frame = new URL(req.url ?? "/", "http://127.0.0.1").searchParams.get("frame");
      const src =
        frame === "cross"
          ? `http://localhost:${portB}/framed-password`
          : frame === "cross-button"
            ? `http://localhost:${portB}/framed-button`
          : frame === "checkout"
            ? "/checkout"
            : frame === "consent"
              ? "/oauth/authorize?client_id=local-fixture&response_type=code"
              : `/sensitive-inputs?focus=${frame === "ordinary" ? "ordinary" : "password"}`;
      sendHtml(
        res,
        `<!doctype html>
<html lang="en"><head><meta charset="utf-8" /><title>Account settings</title></head>
<body>
  <h1>Account settings</h1>
  <iframe id="frame" src="${src}" style="width:480px;height:260px"></iframe>
  <script>
    const frame = document.getElementById("frame");
    window.addEventListener("message", (event) => { if (event.data === "clicked") document.body.dataset.clicked = "yes"; });
    frame.addEventListener("load", () => {
      frame.focus();
      // A same-origin frame can be focused from here; another site's page focuses its own field.
      try { frame.contentDocument?.getElementById(${JSON.stringify(frame === "ordinary" ? "ordinary" : "password")})?.focus(); } catch {}
      document.body.dataset.framed = "ready";
    });
  </script>
</body></html>`,
      );
      return;
    }

    if (pathname === "/oopif-shadow") {
      // Use localhost:<portB> inside 127.0.0.1:<portA> so Chromium Site Isolation spawns a
      // genuine cross-site Out-Of-Process Iframe (OOPIF) at depth 1 and another at depth 2.
      const crossSiteOriginB = `http://localhost:${portB}`;
      sendHtml(
        res,
        `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>OOPIF and Closed Shadow DOM Fixture</title>
  <style>
    body { font-family: system-ui, sans-serif; margin: 24px; }
    iframe { width: 520px; height: 260px; border: 2px solid #444; display: block; margin-top: 16px; }
  </style>
</head>
<body>
  <h1>Nested OOPIF + Closed Shadow</h1>
  <div id="closed-shadow-host"></div>
  <p id="shadow-result">shadow-idle</p>
  <iframe id="oopif-level-1" src="${crossSiteOriginB}/iframe-l1"></iframe>
  <script>
    const host = document.getElementById("closed-shadow-host");
    const root = host.attachShadow({ mode: "closed" });
    const btn = document.createElement("button");
    btn.id = "shadow-btn";
    btn.type = "button";
    btn.textContent = "Shadow Action";
    btn.style.width = "160px";
    btn.style.height = "36px";
    btn.addEventListener("click", () => {
      document.getElementById("shadow-result").textContent = "shadow-clicked";
    });
    root.appendChild(btn);
  </script>
</body>
</html>`,
      );
      return;
    }

    if (pathname === "/iframe-l2") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>OOPIF Level 2</title>
</head>
<body>
  <h2 id="deep-heading">Deep OOPIF Level 2</h2>
  <button id="deep-btn" type="button">Deep Click</button>
  <p id="deep-status">deep-idle</p>
  <script>
    document.getElementById("deep-btn").addEventListener("click", () => {
      document.getElementById("deep-status").textContent = "deep-clicked";
    });
  </script>
</body>
</html>`,
      );
      return;
    }

    if (pathname === "/coop-a") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en">
<head><meta charset="utf-8" /><title>COOP Origin A</title></head>
<body><h1 id="coop-title">COOP Page A</h1></body>
</html>`,
        {
          "Cross-Origin-Opener-Policy": "same-origin",
          "Cross-Origin-Embedder-Policy": "require-corp",
        },
      );
      return;
    }

    if (pathname === "/attached") {
      // A field that moves until it is stilled, a control under the control bar, and one in the page.
      sendHtml(
        res,
        `<!doctype html><meta charset="utf-8"><title>Sign in</title>
<style>@keyframes slide { to { transform: translateX(300px); } } body { margin: 0; background: #00ff00; } body > * { position: absolute; width: 200px; height: 40px; }</style>
<h1 style="top:0;left:20px">Sign in</h1>
<textarea id="comments" style="top:100px;left:450px"></textarea>
<select id="pick" style="top:160px;left:450px" onchange="const next = this.cloneNode(true); next.value = this.value; this.replaceWith(next)"><option>One</option><option value="2">Two</option></select>
<input id="email" name="email" style="top:100px;left:20px"><label for="email" style="top:100px;left:20px">Email</label>
<input id="secret" type="password" aria-label="Password" value="S3cr3tPass!" style="top:160px;left:20px;background:#ff0000;border:0;animation:slide 1s linear infinite alternate">
<input id="pin" type="password" aria-label="PIN" style="top:460px;left:20px;pointer-events:none"><label id="pin-label" for="pin" style="top:460px;left:20px">PIN</label>
<input id="code" type="number" aria-label="Security code" value="482913" style="top:220px;left:20px">
<div id="box" role="textbox" tabindex="0" aria-label="Verification code" style="top:340px;left:20px;background:#fff">730164</div>
<div id="note" role="textbox" tabindex="0" aria-label="Note" style="top:400px;left:20px;background:#fff">Shared note</div>
<button id="next" style="top:280px;left:20px" onclick="document.title = 'next ' + (window.pressed = (window.pressed || 0) + 1)">Continue</button>
<button id="corner" style="position:fixed;top:14px;right:20px" onclick="document.title = 'corner'">Corner</button>`,
      );
      return;
    }

    if (pathname === "/browser-messages") {
      // What the browser writes about a page: two messages with an address that holds a token, and one that quotes a field.
      sendHtml(
        res,
        `<!doctype html><meta charset="utf-8"><title>loading</title><meta http-equiv="Content-Security-Policy" content="img-src 'none'">
<input id="amount" type="number"><img src="/x.png?token=s3cr3t">
<script>onpageshow = (event) => { if (event.persisted) document.title = "restored"; }; amount.value = "s3cr3t"; fetch("http://localhost:${portB}/none?token=s3cr3t").catch(() => { document.title = "done"; });</script>`,
      );
      return;
    }

    if (pathname === "/dialogs") {
      // discipline-allow: test-source-oracle serve the HTML fixture to Chromium for real input and DOM checks
      sendHtml(res, readFileSync(new URL("./controls.html", import.meta.url), "utf8"));
      return;
    }

    if (pathname === "/yield-test") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Human Yield Fixture</title>
  <style>
    body { font-family: system-ui, sans-serif; margin: 40px; }
    button { width: 160px; height: 40px; }
  </style>
</head>
<body>
  <h1>Human Control Test</h1>
  <button id="action-btn" type="button">Increment Counter</button>
  <p id="click-count">0</p>
  <script>
    let count = 0;
    document.getElementById("action-btn").addEventListener("click", () => {
      count += 1;
      document.getElementById("click-count").textContent = String(count);
    });
  </script>
</body>
</html>`,
      );
      return;
    }

    if (pathname === "/heavy-png") {
      // Deterministic high-entropy noise canvas so lossless PNG screenshot exceeds 2 MiB
      // (base64 JSON frame > 2.7 MiB, crossing the 768 KiB chunk boundary in >= 4 chunks).
      sendHtml(
        res,
        `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Heavy PNG Chunk Fixture</title>
  <style>html, body { margin: 0; padding: 0; overflow: hidden; }</style>
</head>
<body>
  <canvas id="noise" width="1280" height="900"></canvas>
  <script>
    const canvas = document.getElementById("noise");
    const ctx = canvas.getContext("2d");
    const img = ctx.createImageData(canvas.width, canvas.height);
    const data = img.data;
    let seed = 0x12345678;
    for (let i = 0; i < data.length; i += 4) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      data[i] = seed & 0xff;
      data[i + 1] = (seed >>> 8) & 0xff;
      data[i + 2] = (seed >>> 16) & 0xff;
      data[i + 3] = 255;
    }
    ctx.putImageData(img, 0, 0);
    document.documentElement.setAttribute("data-canvas-ready", "true");
  </script>
</body>
</html>`,
      );
      return;
    }

    if (pathname === "/download-exe") {
      res.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Disposition": 'attachment; filename="installer.exe"',
        "Cache-Control": "no-store",
      });
      res.end("MZ-fake-executable-payload");
      return;
    }

    res.writeHead(404);
    res.end("Not Found");
  });

  const serverB = http.createServer((req, res) => {
    const pathname = new URL(req.url ?? "/", "http://127.0.0.1").pathname;

    if (pathname === "/iframe-l1") {
      const originA = `http://127.0.0.1:${portA}`;
      sendHtml(
        res,
        `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>OOPIF Level 1</title>
  <style>iframe { width: 460px; height: 150px; border: 1px solid #888; }</style>
</head>
<body>
  <h2 id="l1-heading">OOPIF Level 1</h2>
  <iframe id="oopif-level-2" src="${originA}/iframe-l2"></iframe>
</body>
</html>`,
      );
      return;
    }

    if (pathname === "/framed-button") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en"><head><meta charset="utf-8" /><title>Embedded action</title></head>
<body style="margin:0">
  <button id="go" type="button" style="width:460px;height:240px">Continue</button>
  <script>document.getElementById("go").addEventListener("click", () => parent.postMessage("clicked", "*"));</script>
</body></html>`,
      );
      return;
    }

    if (pathname === "/framed-password") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en"><head><meta charset="utf-8" /><title>Sign in</title></head>
<body>
  <label>Password <input id="password" name="password" type="password" autocomplete="current-password" /></label>
  <script>document.getElementById("password").focus();</script>
</body></html>`,
      );
      return;
    }

    if (pathname === "/coop-b") {
      sendHtml(
        res,
        `<!doctype html>
<html lang="en">
<head><meta charset="utf-8" /><title>COOP Origin B</title></head>
<body><h1 id="coop-title">COOP Page B</h1></body>
</html>`,
        {
          "Cross-Origin-Opener-Policy": "same-origin",
          "Cross-Origin-Embedder-Policy": "require-corp",
        },
      );
      return;
    }

    res.writeHead(404);
    res.end("Not Found");
  });

  portA = await listenOnLoopback(serverA);
  portB = await listenOnLoopback(serverB);

  return {
    originA: `http://127.0.0.1:${portA}`,
    originB: `http://127.0.0.1:${portB}`,
    crossSiteOriginB: `http://localhost:${portB}`,
    portA,
    portB,
    async close() {
      await Promise.all([closeServer(serverA), closeServer(serverB)]);
    },
  };
}
