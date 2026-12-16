// The page's preview (scripts/web-preview.mjs): made-up data on 127.0.0.1 only.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { root } from "../../tools.mjs";
import * as preview from "../../web-preview.mjs";

const fixture = JSON.parse(
  readFileSync(join(root, "scripts", "web-preview", "fixture.json"), "utf8"),
);

test("moves the fixture's times to now", () => {
  const moved = preview.shift(
    { now: 10, since: 5, at: null, resets_at: 7, updated_at: 1, used: 10, list: [{ at: 2 }] },
    100,
  );
  assert.deepEqual(moved, {
    now: 110,
    since: 105,
    at: null,
    resets_at: 107,
    updated_at: 101,
    used: 10,
    list: [{ at: 102 }],
  });
  const state = preview.preview(fixture, fixture.status.now + 3600);
  assert.equal(state.status.now - fixture.status.now, 3600);
  assert.equal(state.live["demo-1"].entries[0].at - fixture.live["demo-1"].entries[0].at, 3600);
  assert.ok(state.paired);
  assert.ok(!preview.preview(fixture, 0, false).paired);
});

test("the status goes round and the live view grows", () => {
  const next = preview.changeStatus(fixture.status, 42);
  assert.equal(next.now, 42);
  assert.equal(next.sessions[1].state, "needs_you");
  assert.equal(next.sessions[1].since, 42);
  assert.equal(preview.changeStatus(next, 43).sessions[1].state, "done");
  assert.deepEqual(next.sessions[0], fixture.status.sessions[0]);
  const live = fixture.live["demo-1"];
  const reply = preview.grow(live, 50, 2);
  assert.equal(reply.entries.length, live.entries.length + 1);
  assert.deepEqual(reply.entries.at(-1).seq, 7);
  assert.equal(reply.entries.at(-1).kind, "reply");
  assert.equal(preview.grow(reply, 51, 3).entries.at(-1).kind, "call");
  assert.equal(preview.grow({ entries: [] }, 1, 1).entries[0].seq, 1);
});

test("answers as Trayward would", () => {
  const state = preview.preview(fixture, 0, false);
  const a = (method, path, body) => preview.answer(state, method, path, body);
  assert.deepEqual(a("GET", "/"), {
    status: 200,
    file: "index.html",
    type: "text/html; charset=utf-8",
  });
  assert.equal(a("GET", "/page.js").type, "text/javascript; charset=utf-8");
  assert.equal(JSON.parse(a("GET", "/text.json").body).lang, "en");
  assert.equal(a("GET", "/nothing").status, 404);
  assert.equal(a("DELETE", "/").status, 405);
  assert.equal(a("POST", "/api/status").status, 401, "no key: as the server, 401 first");
  assert.equal(a("POST", "/somewhere").status, 405);
  // Not paired yet: no data.
  assert.equal(a("GET", "/api/status").status, 401);
  assert.equal(a("POST", "/pair", "{").status, 400);
  assert.equal(a("POST", "/pair", '{"code":"wrong-code"}').status, 403);
  assert.deepEqual(a("POST", "/pair", '{"code":"locked-code"}').headers, { "Retry-After": "600" });
  const asked = a("POST", "/pair", '{"code":"preview-code"}');
  assert.equal(asked.status, 200);
  assert.ok(!state.paired, "waits for the PC");
  const ticket = JSON.stringify({ ticket: JSON.parse(asked.body).ticket });
  assert.equal(JSON.parse(a("POST", "/pair", ticket).body).waiting, true);
  assert.equal(JSON.parse(a("POST", "/pair", ticket).body).device, "preview");
  assert.ok(state.paired);
  const denied = JSON.parse(a("POST", "/pair", '{"code":"denied-code"}').body).ticket;
  assert.equal(a("POST", "/pair", JSON.stringify({ ticket: denied })).status, 403);
  assert.equal(JSON.parse(a("GET", "/api/status").body).sessions.length, 5);
  assert.deepEqual(a("GET", "/api/events"), { status: 200, stream: "status" });
  assert.equal(JSON.parse(a("GET", "/api/live/demo-1").body).id, "demo-1");
  assert.deepEqual(a("GET", "/api/live/demo-1/events"), { status: 200, stream: "demo-1" });
  assert.equal(a("GET", "/api/live/demo-4").status, 404);
  assert.equal(a("GET", "/api/live/../x").status, 404);
});

test("sends a session text after the PIN, as Trayward would", () => {
  const state = preview.preview(fixture, 1_900_000_000);
  const a = (method, path, body) => preview.answer(state, method, path, body);
  const said = (r) => [r.status, r.body ? JSON.parse(r.body) : null];
  const id = Object.keys(state.live)[0];
  const send = (text) => a("POST", `/api/live/${id}/send`, JSON.stringify({ text }));
  assert.deepEqual(said(a("GET", "/api/me")), [200, { send: "pin", answer: true }]);
  assert.deepEqual(said(send("hi")), [403, { error: "pin" }]);
  assert.deepEqual(said(a("POST", "/api/unlock", '{"pin":"0000"}')), [
    403,
    { error: "pin", left: 4 },
  ]);
  assert.deepEqual(said(a("POST", "/api/unlock", '{"pin":"1234"}')), [
    200,
    { send: "open", until: 0, answer: true },
  ]);
  assert.deepEqual(said(a("GET", "/api/me")), [200, { send: "open", until: 0, answer: true }]);
  assert.deepEqual(said(send(" ")), [400, { error: "empty" }]);
  assert.deepEqual(said(send("!dir")), [400, { error: "command" }]);
  const before = state.live[id].entries.length;
  assert.deepEqual(said(send("Run the\n tests")), [200, { sent: true }]);
  const added = state.live[id].entries.at(-1);
  assert.equal(state.live[id].entries.length, before + 1);
  assert.deepEqual([added.kind, added.doc.blocks[0].spans[0].text], ["prompt", "Run the\ntests"]);
  // Stopping a turn: only one that runs.
  const [working] = Object.entries(state.live).find(([, live]) => live.state === "working") ?? [];
  if (working) {
    assert.deepEqual(said(a("POST", `/api/live/${working}/stop`, "{}")), [200, { stopped: true }]);
    assert.equal(state.live[working].state, "idle");
  }
  assert.deepEqual(said(a("POST", `/api/live/${id}/stop`, "{}")), [409, { error: "idle" }]);
  assert.equal(a("POST", "/api/live/nope/send", '{"text":"hi"}').status, 404);
  assert.equal(a("POST", "/api/other", "{}").status, 405);
  assert.equal(a("POST", "/api/unlock", "{").status, 400);
  assert.equal(
    preview.answer(preview.preview(fixture, 1_900_000_000, false), "POST", "/api/unlock", "{}")
      .status,
    401,
  );
});

test("answers a dialog of a session that needs you, as Trayward would", () => {
  const state = preview.preview(fixture, 1_900_000_000);
  const a = (method, path, body) => preview.answer(state, method, path, body);
  const said = (r) => [r.status, r.body ? JSON.parse(r.body) : null];
  const [id] = Object.entries(state.live).find(([, live]) => live.state === "needs_you");
  const other = Object.keys(state.live).find((k) => k !== id);
  const answer = (body) => a("POST", `/api/live/${id}/answer`, JSON.stringify(body));
  assert.deepEqual(said(a("GET", `/api/live/${id}/choices`)), [403, { error: "pin" }]);
  assert.deepEqual(said(answer({})), [403, { error: "pin" }]);
  a("POST", "/api/unlock", '{"pin":"1234"}');
  const [status, dialog] = said(a("GET", `/api/live/${id}/choices`));
  assert.equal(status, 200);
  assert.deepEqual(
    dialog.options.map((o) => o.label),
    ["Yes", "No"],
  );
  assert.deepEqual(said(a("GET", `/api/live/${other}/choices`)), [409, { error: "none" }]);
  const yes = { number: 1, label: "Yes", key: dialog.key };
  assert.deepEqual(said(answer({ ...yes, key: "b".repeat(64) })), [409, { error: "changed" }]);
  assert.deepEqual(said(answer({ ...yes, label: "No" })), [409, { error: "changed" }]);
  assert.deepEqual(said(answer(yes)), [200, { answered: true }]);
  assert.equal(state.live[id].state, "working");
  assert.deepEqual(said(answer(yes)), [409, { error: "none" }]);
});

test("sends the server's security headers, word for word", () => {
  const rust = readFileSync(join(root, "core", "src", "web", "http.rs"), "utf8");
  const literal = rust.match(/pub const SECURITY_HEADERS: &str = "((?:[^"\\]|\\[\s\S])*)";/)?.[1];
  assert.ok(literal, "SECURITY_HEADERS in http.rs");
  // Rust's string: a backslash at a line's end skips the line break and the next line's
  // indentation; `\r\n` ends a header.
  const headers = literal
    .replace(/\\\r?\n\s*/g, "")
    .split("\\r\\n")
    .filter(Boolean)
    .map((line) => line.split(/: (.*)/s).slice(0, 2));
  const { "Cache-Control": _, ...security } = preview.HEADERS;
  assert.deepEqual(Object.fromEntries(headers), security);
});

test("serves on 127.0.0.1, with the server's headers and events", async () => {
  const state = preview.preview(fixture, Math.floor(Date.now() / 1000));
  const server = preview.serve(state, 0, { tick: 50 });
  await new Promise((r) => server.on("listening", r));
  const { address, port } = server.address();
  assert.equal(address, "127.0.0.1");
  const base = `http://127.0.0.1:${port}`;
  try {
    const page = await fetch(`${base}/`);
    assert.equal(page.status, 200);
    assert.match(
      page.headers.get("content-security-policy"),
      /^default-src 'self'; script-src 'self'/,
    );
    assert.match(await page.text(), /<script type="module" src="\/app.js">/);
    const status = await fetch(`${base}/api/status`);
    assert.equal((await status.json()).sessions[0].id, "demo-1");
    const paired = await fetch(`${base}/pair`, { method: "POST", body: '{"code":"wrong-code"}' });
    assert.equal(paired.status, 403);
    // A stream: what it is now, then a change a tick later.
    const events = await fetch(`${base}/api/live/demo-1/events`);
    assert.equal(events.headers.get("content-type"), "text/event-stream");
    const reader = events.body.getReader();
    let text = "";
    while ((text.match(/data: /g) ?? []).length < 2)
      text += new TextDecoder().decode((await reader.read()).value);
    assert.match(text, /^retry: 5000\n\ndata: \{/);
    await reader.cancel();
  } finally {
    server.closeAllConnections();
    await new Promise((r) => server.close(r));
  }
});
