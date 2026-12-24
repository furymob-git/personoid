#!/usr/bin/env node
// Browser smoke test for the embedded web console.
//
// Zero npm dependencies: it launches the `personoid` binary on a temporary
// workspace, drives a local Chromium-based browser over the DevTools protocol
// with Node's built-in WebSocket, and checks the real UI end to end:
// humans list, profile/memory/usage inspector, sending a message with a
// paced reply, memory update, time controls and WebSocket events.
//
// Usage:
//   node scripts/browser-smoke.mjs
//   PERSONOID_BROWSER=/path/to/chrome node scripts/browser-smoke.mjs
//   PERSONOID_BIN=target/release/personoid node scripts/browser-smoke.mjs

import { execFileSync, spawn, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const isWindows = process.platform === "win32";

function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

function resolveBrowser() {
  const env = process.env.PERSONOID_BROWSER || process.env.CHROME_PATH;
  if (env) {
    if (!existsSync(env)) {
      throw new Error(`PERSONOID_BROWSER points to a missing file: ${env}`);
    }
    return env;
  }
  const candidates = isWindows
    ? [
        path.join(process.env.PROGRAMFILES || "", "BraveSoftware/Brave-Browser/Application/brave.exe"),
        path.join(process.env["PROGRAMFILES(X86)"] || "", "BraveSoftware/Brave-Browser/Application/brave.exe"),
        path.join(process.env.PROGRAMFILES || "", "Google/Chrome/Application/chrome.exe"),
        path.join(process.env["PROGRAMFILES(X86)"] || "", "Google/Chrome/Application/chrome.exe"),
        path.join(process.env.LOCALAPPDATA || "", "Google/Chrome/Application/chrome.exe"),
        path.join(process.env.PROGRAMFILES || "", "Microsoft/Edge/Application/msedge.exe"),
        path.join(process.env["PROGRAMFILES(X86)"] || "", "Microsoft/Edge/Application/msedge.exe"),
      ]
    : process.platform === "darwin"
      ? [
          "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
          "/Applications/Chromium.app/Contents/MacOS/Chromium",
          "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
          "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ]
      : [
          "/usr/bin/google-chrome",
          "/usr/bin/google-chrome-stable",
          "/usr/bin/chromium",
          "/usr/bin/chromium-browser",
          "/snap/bin/chromium",
          "/usr/bin/brave-browser",
          "/usr/bin/microsoft-edge",
        ];
  for (const candidate of candidates) {
    if (candidate && existsSync(candidate)) return candidate;
  }
  for (const name of ["google-chrome", "chrome", "chromium", "chromium-browser", "brave-browser", "msedge"]) {
    const probe = spawnSync(name, ["--version"], { stdio: "ignore" });
    if (probe.status === 0) return name;
  }
  throw new Error(
    "No Chromium-based browser found. Set PERSONOID_BROWSER to a Chrome/Chromium/Brave/Edge binary."
  );
}

function killTree(child) {
  if (!child || child.exitCode !== null) return;
  if (isWindows) {
    spawnSync("taskkill", ["/pid", String(child.pid), "/T", "/F"], { stdio: "ignore" });
  } else {
    try {
      child.kill("SIGKILL");
    } catch {
      // already gone
    }
  }
}

class Cdp {
  constructor(url) {
    this.nextId = 1;
    this.pending = new Map();
    this.pageErrors = [];
    this.ws = new WebSocket(url);
  }

  async open() {
    await new Promise((resolve, reject) => {
      this.ws.addEventListener("open", resolve, { once: true });
      this.ws.addEventListener("error", () => reject(new Error("CDP websocket failed")), {
        once: true,
      });
    });
    this.ws.addEventListener("message", (event) => {
      const message = JSON.parse(event.data);
      if (message.id) {
        const pending = this.pending.get(message.id);
        if (!pending) return;
        this.pending.delete(message.id);
        if (message.error) pending.reject(new Error(message.error.message));
        else pending.resolve(message.result);
        return;
      }
      if (message.method === "Runtime.exceptionThrown") {
        const details = message.params.exceptionDetails;
        this.pageErrors.push(details.exception?.description || details.text || "page exception");
      }
      if (message.method === "Runtime.consoleAPICalled" && message.params.type === "error") {
        const text = message.params.args.map((arg) => arg.value ?? arg.description ?? "").join(" ");
        this.pageErrors.push(`console.error: ${text}`);
      }
    });
  }

  send(method, params = {}) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  close() {
    try {
      this.ws.close();
    } catch {
      // ignore
    }
  }
}

async function evaluate(cdp, expression) {
  const result = await cdp.send("Runtime.evaluate", {
    expression,
    returnByValue: true,
    awaitPromise: true,
  });
  if (result.exceptionDetails) {
    throw new Error(
      `page evaluation failed: ${result.exceptionDetails.exception?.description || result.exceptionDetails.text}`
    );
  }
  return result.result?.value;
}

async function waitFor(cdp, expression, label, timeoutMs = 20000) {
  const deadline = Date.now() + timeoutMs;
  let last;
  while (Date.now() < deadline) {
    try {
      last = await evaluate(cdp, expression);
      if (last) return last;
    } catch (error) {
      last = error.message;
    }
    await sleep(120);
  }
  throw new Error(`timed out waiting for ${label} (last: ${JSON.stringify(last)})`);
}

async function main() {
  const rootDir = mkdtempSync(path.join(os.tmpdir(), "personoid-browser-"));
  const profileDir = mkdtempSync(path.join(os.tmpdir(), "personoid-browser-profile-"));
  const binary =
    process.env.PERSONOID_BIN ||
    path.resolve(isWindows ? "target/debug/personoid.exe" : "target/debug/personoid");
  if (!existsSync(binary)) {
    throw new Error(`personoid binary not found at ${binary}; run cargo build -p pn-cli first`);
  }
  const serverPort = await freePort();
  const debugPort = await freePort();
  const base = `http://127.0.0.1:${serverPort}`;
  let server;
  let browser;
  let cdp;
  const checks = [];

  try {
    execFileSync(binary, ["--root", rootDir, "init"], { stdio: "ignore" });
    server = spawn(binary, ["--root", rootDir, "serve", "--port", String(serverPort)], {
      stdio: ["ignore", "ignore", "pipe"],
    });
    let serverLog = "";
    server.stderr.on("data", (chunk) => {
      serverLog += chunk.toString();
    });
    await waitForFetch(`${base}/health`, 30000, () => serverLog || "server did not start");

    const browserPath = resolveBrowser();
    browser = spawn(
      browserPath,
      [
        "--headless=new",
        "--no-sandbox",
        "--disable-gpu",
        "--disable-dev-shm-usage",
        "--no-first-run",
        "--no-default-browser-check",
        `--remote-debugging-port=${debugPort}`,
        `--user-data-dir=${profileDir}`,
        "--window-size=1440,900",
        "about:blank",
      ],
      { stdio: "ignore" }
    );

    let page = null;
    const targetDeadline = Date.now() + 20000;
    while (Date.now() < targetDeadline && !page?.webSocketDebuggerUrl) {
      try {
        const response = await fetch(`http://127.0.0.1:${debugPort}/json/list`);
        if (response.ok) {
          const targets = await response.json();
          const hasPage = Array.isArray(targets)
            ? targets.find((target) => target.type === "page" && target.webSocketDebuggerUrl)
            : null;
          if (hasPage) page = hasPage;
        }
      } catch {
        // browser still starting
      }
      if (!page?.webSocketDebuggerUrl) await sleep(150);
    }
    if (!page?.webSocketDebuggerUrl) throw new Error("no page target exposed by the browser");

    cdp = new Cdp(page.webSocketDebuggerUrl);
    await cdp.open();
    await cdp.send("Runtime.enable");
    await cdp.send("Page.enable");
    await cdp.send("Page.navigate", { url: `${base}/` });

    // 1. Rails and live event stream.
    await waitFor(
      cdp,
      "document.readyState === 'complete' && document.querySelectorAll('#human-list .human-item').length === 3 && document.querySelectorAll('#peer-list .peer-chip').length === 2",
      "humans and peers to load"
    );
    await waitFor(
      cdp,
      "document.querySelector('#provider-info')?.textContent.includes('connected')",
      "WebSocket event stream to connect"
    );
    const providerText = await evaluate(cdp, "document.querySelector('#provider-info').textContent");
    if (!providerText.includes("chat") || !providerText.includes("mock")) {
      throw new Error(`unexpected provider info: ${providerText}`);
    }
    checks.push("humans, peers and live WebSocket stream rendered");

    // 2. Select Lea and check the profile inspector.
    await evaluate(
      cdp,
      "(() => { const button = [...document.querySelectorAll('#human-list .human-item')].find((node) => node.textContent.includes('Lea')); button.click(); return true; })()"
    );
    await waitFor(
      cdp,
      "document.querySelector('#chat-header .head-name')?.textContent === 'Lea' && document.querySelector('#inspector-body')?.textContent.includes('Memory at a glance')",
      "Lea's profile"
    );
    const profileText = await evaluate(cdp, "document.querySelector('#inspector-body').textContent");
    if (!profileText.includes("About") || !profileText.includes("Values") || !profileText.includes("active memories")) {
      throw new Error(`profile panel is incomplete: ${profileText.slice(0, 200)}`);
    }
    checks.push("Lea profile inspector rendered");

    // 3. Send a message and wait for the paced mock reply.
    await evaluate(
      cdp,
      "(() => { const input = document.querySelector('#composer-input'); input.value = 'hello from the browser smoke test'; input.dispatchEvent(new Event('input', { bubbles: true })); document.querySelector('#composer').requestSubmit(); return true; })()"
    );
    await waitFor(
      cdp,
      "[...document.querySelectorAll('#messages .msg.user .bubble')].some((node) => node.textContent.includes('hello from the browser smoke test'))",
      "user message bubble"
    );
    await waitFor(
      cdp,
      "document.querySelectorAll('#messages .msg.human .bubble').length >= 1 && !document.querySelector('#send-btn').disabled",
      "human reply bubble",
      25000
    );
    const reply = await evaluate(
      cdp,
      "document.querySelector('#messages .msg.human .bubble')?.textContent"
    );
    if (!reply || !reply.trim()) throw new Error("assistant reply is empty");
    checks.push(`reply rendered: ${JSON.stringify(reply)}`);

    // 4. Memory inspector reflects the new episode.
    await evaluate(cdp, "document.querySelector('#tabs .tab[data-tab=\"memory\"]').click()");
    await waitFor(
      cdp,
      "document.querySelector('#inspector-body')?.textContent.includes('Episodic memories') && document.querySelector('#inspector-body')?.textContent.includes('hello from the browser smoke test')",
      "memory panel with the new episode"
    );
    const memoryText = await evaluate(cdp, "document.querySelector('#inspector-body').textContent");
    if (!memoryText.includes("Semantic facts") || !memoryText.includes("Relationships")) {
      throw new Error("memory panel is missing sections");
    }
    checks.push("memory inspector shows the new episode");

    // 5. Usage counters updated.
    await evaluate(cdp, "document.querySelector('#tabs .tab[data-tab=\"usage\"]').click()");
    await waitFor(
      cdp,
      "document.querySelector('#inspector-body')?.textContent.includes('Conversation turns')",
      "usage panel"
    );
    await waitFor(
      cdp,
      "(() => { const text = document.querySelector('#inspector-body').textContent; const match = text.match(/Conversation turns\\s*(\\d+)/); return match && Number(match[1]) >= 1; })()",
      "usage turn counter"
    );
    checks.push("usage inspector counts the turn");

    // 6. Time controls work through the API.
    await evaluate(cdp, "document.querySelector('#btn-advance-hour').click()");
    await waitFor(
      cdp,
      "[...document.querySelectorAll('#toasts .toast')].some((node) => node.textContent.includes('Time advanced'))",
      "time advance toast"
    );
    checks.push("time controls advance the simulated clock");

    if (cdp.pageErrors.length) {
      throw new Error(`page errors: ${cdp.pageErrors.join(" | ")}`);
    }

    console.log(
      JSON.stringify(
        {
          ok: true,
          browser: path.basename(browserPath),
          url: base,
          checks,
        },
        null,
        2
      )
    );
  } finally {
    if (cdp) cdp.close();
    killTree(browser);
    killTree(server);
    await sleep(200);
    rmSync(rootDir, { recursive: true, force: true });
    rmSync(profileDir, { recursive: true, force: true });
  }
}

async function waitForFetch(url, timeoutMs, describeFailure) {
  const deadline = Date.now() + timeoutMs;
  let lastError = "no response";
  while (Date.now() < deadline) {
    try {
      const response = await fetch(url);
      if (response.ok) return response.json();
      lastError = `HTTP ${response.status}`;
    } catch (error) {
      lastError = error.message;
    }
    await sleep(150);
  }
  throw new Error(`timed out waiting for ${url}: ${lastError}. ${describeFailure()}`);
}

main().catch((error) => {
  console.error(`browser smoke failed: ${error.message}`);
  process.exitCode = 1;
});
