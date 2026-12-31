// The page's security rules, checked: no API that turns text into HTML or code, nothing
// from elsewhere, nothing inline; and what an agent writes stays text, whatever it is.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { root } from "../../tools.mjs";
import * as page from "../../../assets/web/page.js";
import { Document, findAll, skeleton, tags } from "./fake-dom.mjs";

const dir = join(root, "assets", "web");
const files = readdirSync(dir);
const read = (name) => readFileSync(join(dir, name), "utf8");
const scripts = files.filter((f) => f.endsWith(".js"));

/** The code without its comments (so a comment may name what the code mustn't use). */
function code(js) {
  return js.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:"'`])\/\/.*$/gm, "$1");
}

test("the page's scripts never turn text into HTML or code", () => {
  assert.deepEqual(scripts.sort(), ["app.js", "page.js", "sw.js"]);
  const forbidden = [
    /\binnerHTML\b/,
    /\bouterHTML\b/,
    /\binsertAdjacentHTML\b/,
    /\bdocument\s*\.\s*write(ln)?\b/,
    /\bsetHTMLUnsafe\b/,
    /\bparseHTMLUnsafe\b/,
    /\bcreateContextualFragment\b/,
    /\bDOMParser\b/,
    /\beval\s*\(/,
    /\bnew\s+Function\b/,
    /\bimport\s*\(/,
    /\bsrcdoc\b/,
    // A Trusted Types policy would let strings back into the sinks the CSP closes.
    /\btrustedTypes\b/,
    /javascript:/i,
    /\.on[a-z]+\s*=/,
    /setAttribute\(\s*["'`]on/i,
    /setAttribute\(\s*["'`]style/i,
    /\.href\s*=/,
    /\.src\s*=/,
    /\bwindow\.open\b/,
    /\blocation\s*\.\s*(assign|replace)\b/,
    /\bsetTimeout\(\s*["'`]/,
    /\bpostMessage\b/,
    // app.js keeps what was picked on the page (checked below), nothing else is stored.
    /\blocalStorage\b/,
    /\bsessionStorage\b|\bindexedDB\b|\bdocument\.cookie\b|\bcaches\b/,
  ];
  for (const name of scripts) {
    const js = code(read(name));
    for (const pattern of forbidden) {
      // app.js has the one Trusted Types policy, for the service worker (checked below).
      if (name === "app.js" && pattern.source === "\\btrustedTypes\\b") continue;
      if (name === "app.js" && pattern.source === "\\blocalStorage\\b") continue;
      const found = js.split("\n").find((line) => pattern.test(line));
      assert.equal(found, undefined, `${name}: ${pattern}`);
    }
    // Every script is a strict module.
    assert.match(read(name), /^(\/\/.*\n)*"use strict";\n/, `${name} starts with "use strict"`);
  }
});

test("the page stores one thing: what was picked on it", () => {
  const js = code(read("app.js"));
  assert.deepEqual(js.match(/\blocalStorage\b[^;]*;/g), [
    "localStorage.getItem(PICKS);",
    "localStorage.setItem(PICKS, text);",
  ]);
  assert.match(js, /const PICKS = "trayward\.picks";/);
  // Written in one place, from the picks alone: no session, name or text the PC sent.
  const page = code(read("page.js"));
  assert.equal(page.match(/picks\?\.write\(/g).length, 1);
  assert.match(
    page,
    /write\(JSON\.stringify\(\{ states: \[\.\.\.states\], sort, alerts: this\.alerts \}\)\)/,
  );
});

test("the one Trusted Types policy lets only the service worker's address through", () => {
  const js = code(read("app.js"));
  assert.equal(js.match(/createPolicy\(/g).length, 1);
  assert.match(js, /createPolicy\("trayward-sw", \{\s*createScriptURL: \(url\) => \{/);
  assert.match(js, /if \(url !== "\/sw\.js"\) throw/);
  assert.doesNotMatch(js, /createHTML|createScript\b/);
  // The CSP allows that policy and no other.
  const rust = read("../../core/src/web/http.rs");
  assert.match(rust, /require-trusted-types-for 'script'; trusted-types trayward-sw\\r\\n/);
});

test("nothing comes from elsewhere, nothing is inline", () => {
  for (const name of files.filter((f) => !f.endsWith(".png"))) {
    const text =
      name === "icon.svg"
        ? read(name).replace('xmlns="http://www.w3.org/2000/svg"', "")
        : read(name);
    const body = name.endsWith(".js") ? code(text) : text;
    assert.doesNotMatch(
      body,
      // No data: URLs either: the CSP's img-src doesn't allow them.
      /https?:|\/\/[a-z]|@import|\burl\(|data:[a-z]/i,
      `${name} loads nothing from elsewhere`,
    );
  }
  const html = read("index.html");
  assert.equal(html.match(/<script/g).length, 1);
  assert.match(html, /<script type="module" src="\/app\.js"><\/script>/);
  assert.doesNotMatch(html, /<style|\sstyle=|\son[a-z]+=/i);
  // The SVG has nothing that runs.
  assert.doesNotMatch(read("icon.svg"), /<script|\son[a-z]+=|href/i);
});

test("Safari makes no links of an agent's text", () => {
  // Without it, iOS Safari turns phone numbers (and on some versions dates, addresses and
  // email addresses) into links that call, mail or open Maps.
  assert.match(
    read("index.html"),
    /<meta name="format-detection" content="telephone=no, date=no, email=no, address=no" \/>/,
  );
});

const EVIL = [
  "<img src=x onerror=alert(1)>",
  "</script><script>alert(1)</script>",
  '"><svg onload=alert(1)>',
  "javascript:alert(document.cookie)",
];

test("a malicious reply ends up as text", () => {
  const d = new Document();
  const doc = {
    blocks: [
      { type: "text", spans: EVIL.map((text) => ({ text })) },
      { type: "heading", level: 1, spans: [{ text: EVIL[1], strong: true }] },
      { type: "text", spans: [{ text: "click me", link: "javascript:alert(1)" }] },
      { type: "text", spans: [{ text: "data", link: "data:text/html,<script>alert(1)</script>" }] },
      { type: "code", lang: '"><img src=x>', text: EVIL[0] },
      { type: "table", rows: [[EVIL[0]], [EVIL[2]]] },
      { type: "item", marker: "<b>", spans: [{ text: EVIL[3], image: true }] },
      { type: EVIL[0], spans: [{ text: EVIL[2], code: true }] },
    ],
  };
  const node = page.renderDoc(d, doc, {});
  const made = new Set(d.log.filter(([what]) => what === "createElement").map(([, tag]) => tag));
  for (const tag of [
    "img",
    "script",
    "svg",
    "a",
    "iframe",
    "object",
    "embed",
    "link",
    "style",
    "base",
    "form",
  ]) {
    assert.ok(!made.has(tag), `no <${tag}>`);
  }
  const attributes = d.log.filter(([what]) => what === "setAttribute").map(([, , name]) => name);
  for (const name of attributes) assert.doesNotMatch(name, /^(on|href|src|style|action)/i, name);
  // Every bit of it is there, as text.
  const text = node.textContent;
  for (const evil of EVIL) assert.ok(text.includes(evil), evil);
  assert.ok(text.includes(" (javascript:alert(1))"), "a link's address is text");
  assert.ok(text.includes("data:text/html,<script>alert(1)</script>"));
});

test("a malicious live view through the whole page stays text", async () => {
  const fixture = JSON.parse(
    readFileSync(join(root, "scripts", "web-preview", "fixture.json"), "utf8"),
  );
  const live = structuredClone(fixture.live["demo-1"]);
  live.title = EVIL[1];
  live.waiting = EVIL[0];
  live.entries.push(
    {
      kind: "call",
      tool: EVIL[2],
      summary: EVIL[0],
      result: "error",
      text: EVIL[1],
      seq: 99,
      at: null,
    },
    {
      kind: "reply",
      doc: { blocks: [{ type: "text", spans: [{ text: EVIL[0], link: EVIL[3] }] }] },
      seq: 100,
    },
  );
  const d = skeleton();
  const p = new page.Page({
    document: d,
    window: { location: { hash: "#live/demo-1" }, addEventListener() {}, scrollTo() {} },
    fetch: async (url) => ({
      status: 200,
      ok: true,
      json: async () => (url === "/text.json" ? {} : live),
    }),
    EventSource: class {
      addEventListener() {}
      close() {}
    },
    now: () => 0,
    setTimeout: () => 0,
    clearTimeout() {},
    userAgent: "",
  });
  await p.start();
  const made = new Set(d.log.filter(([what]) => what === "createElement").map(([, tag]) => tag));
  assert.ok(!["img", "script", "svg", "a"].some((tag) => made.has(tag)), [...made].join(" "));
  assert.equal(d.title, `${EVIL[1]} · Trayward`);
  assert.equal(d.getElementById("live-title").textContent, EVIL[1]);
  assert.ok(d.getElementById("waiting").textContent.includes(EVIL[0]));
  assert.equal(
    tags(d.body, "a").length + tags(d.body, "img").length + tags(d.body, "script").length,
    0,
  );
  assert.equal(
    findAll(
      d.body,
      (n) => n.getAttribute?.("href") !== null && n.getAttribute?.("href") !== undefined,
    ).length,
    0,
  );
});
