import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { parseHTML } from "linkedom";

const source = readFileSync(new URL("./probe.js", import.meta.url), "utf8");

/** Runs the probe in an artboard with `body` as its content, the way the desktop app embeds it. */
function runProbe(body = "") {
  const { document } = parseHTML(`<html><body>${body}<script id="strix-probe"></script></body></html>`);
  // Linkedom has no layout and no `document.scripts`.
  Object.defineProperties(document, { scripts: { get: () => document.querySelectorAll("script") } });
  Object.defineProperties(document.documentElement, { scrollWidth: { value: 800 }, scrollHeight: { value: 600 } });
  Object.defineProperties(document.body, { scrollWidth: { value: 390 }, scrollHeight: { value: 2000 } });
  const listeners = {};
  const timers = [];
  const posted = [];
  runInNewContext(source, {
    document,
    // A JSON round trip copies the message out of the sandbox realm, as `postMessage` would.
    parent: { postMessage: (message) => posted.push(JSON.parse(JSON.stringify(message))) },
    addEventListener: (type, listener) => { listeners[type] = listener; },
    setTimeout: (callback, delay) => timers.push({ callback, delay }),
  });
  /** Dispatches an event and reports whether the probe kept it from the page. */
  const fire = (type, init = {}) => {
    let prevented = false;
    listeners[type]({ ...init, preventDefault: () => { prevented = true; } });
    return prevented;
  };
  return { fire, posted, timers };
}

/** The size message the probe posts once the artboard has loaded. */
function reportedSize(body) {
  const { fire, posted, timers } = runProbe(body);
  fire("load");
  timers[0].callback();
  return posted[0].strixSize;
}

test("reports the larger of the root and body sizes, twice after load", () => {
  const { fire, posted, timers } = runProbe();
  assert.deepEqual(posted, []);
  fire("load");
  assert.deepEqual(timers.map((timer) => timer.delay), [150, 1200]);
  for (const timer of timers) timer.callback();
  const size = { strixSize: { live: false, w: 800, h: 2000 } };
  assert.deepEqual(posted, [size, size]);
});

test("marks an artboard live only when it has its own script or an event handler", () => {
  assert.equal(reportedSize("<button>Static</button>").live, false);
  assert.equal(reportedSize("<script>1</script>").live, true);
  assert.equal(reportedSize('<button onclick="go()">Go</button>').live, true);
});

test("forwards a Ctrl or Cmd wheel and leaves a plain wheel to the page", () => {
  const { fire, posted } = runProbe();
  assert.equal(fire("wheel", { deltaY: 40, clientX: 5, clientY: 6 }), false);
  assert.deepEqual(posted, []);
  for (const modifier of ["ctrlKey", "metaKey"]) {
    assert.equal(fire("wheel", { [modifier]: true, deltaY: 40, clientX: 5, clientY: 6 }), true);
  }
  const wheel = { strixWheel: { dy: 40, x: 5, y: 6 } };
  assert.deepEqual(posted, [wheel, wheel]);
});

test("forwards Escape and the zoom keys, and no other key", () => {
  const { fire, posted } = runProbe();
  assert.equal(fire("keydown", { key: "Escape" }), false);
  for (const key of ["=", "+", "-", "_", "0"]) assert.equal(fire("keydown", { key, ctrlKey: true }), true, key);
  assert.equal(fire("keydown", { key: "=" }), false);
  assert.equal(fire("keydown", { key: "=", ctrlKey: true, altKey: true }), false);
  assert.equal(fire("keydown", { key: "a", metaKey: true }), false);
  assert.deepEqual(posted.map((message) => message.strixKey), ["Escape", "=", "+", "-", "_", "0"]);
});

test("stays inside the script tag the desktop app wraps it in", () => {
  assert.doesNotMatch(source, /<\/script|<!--/i);
});
