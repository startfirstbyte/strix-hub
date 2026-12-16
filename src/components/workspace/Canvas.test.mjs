import assert from "node:assert/strict";
import { test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

test("Canvas keeps the initial page across refreshes and preserves Ask and comment drafts", async (t) => {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.getBoundingClientRect = () => ({ left: 0, top: 0 });
  Object.defineProperties(window.HTMLElement.prototype, {
    clientWidth: { configurable: true, value: 800 },
    clientHeight: { configurable: true, value: 600 },
  });
  const globals = {
    window,
    document,
    IS_REACT_ACT_ENVIRONMENT: true,
    ResizeObserver: class {
      observe() {}
      disconnect() {}
    },
  };
  for (const [name, value] of Object.entries(globals)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    });
  }

  const pendingAsk = Promise.withResolvers();
  const sent = [];
  window.__TAURI_INTERNALS__ = {
    convertFileSrc: () => "about:blank",
    async invoke(command, { path, body }) {
      assert.equal(command, "api");
      if (path === "/rooms/demo/canvas") {
        return { version: 1, pages: [{ name: "Home", boards: [{ file: "index.html", width: 100, height: 100 }] }] };
      }
      if (path === "/rooms/demo/messages") {
        sent.push(body.text);
        return pendingAsk.promise;
      }
      assert.fail(`Unexpected API path: ${path}`);
    },
  };

  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: Canvas } = await server.ssrLoadModule("/src/components/workspace/Canvas.tsx");
  const { createRoot } = await import("react-dom/client");
  const client = new QueryClient();
  const root = createRoot(document.getElementById("root"));
  notifyManager.setScheduler(queueMicrotask);

  const button = (name) => [...document.querySelectorAll("button")]
    .find((node) => (node.getAttribute("aria-label") ?? node.textContent.trim()) === name);
  const ask = () => document.querySelector('input[placeholder="Ask the Designer"]');
  const comment = () => document.querySelector("textarea");
  function dispatch(node, type, properties = {}) {
    node.dispatchEvent(Object.assign(new window.Event(type, { bubbles: true, cancelable: true }), properties));
  }
  function enterText(field, text) {
    // Linkedom leaves the input type unset. Browsers default it to text.
    if (field.tagName === "INPUT" && !field.type) field.type = "text";
    const { set } = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value");
    set.call(field, text);
    dispatch(field, "input");
  }
  const placeComment = (clientX) => dispatch(document.querySelector(".shield"), "click", { clientX, clientY: 10 });

  try {
    await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(Canvas, {
      code: "demo", folder: "project", version: 1, full: false, onExpand() {}, onClose() {},
    }))));

    const key = ["room", "demo", "canvas"];
    const home = client.getQueryData(key).pages[0];
    await act(async () => {
      client.setQueryData(key, { version: 2, pages: [{ name: "About", boards: [] }, home] });
    });
    assert.equal(document.querySelector("iframe.board").dataset.page, "Home");

    const area = document.querySelector(".canvas-area");
    const transform = () => document.querySelector(".boards").style.transform;
    const initial = transform();
    await act(async () => dispatch(document.querySelector(".board-wrap"), "dblclick"));
    assert.ok(document.querySelector(".fs-overlay"));
    await act(async () => dispatch(area, "wheel", { deltaX: 10, deltaY: 10 }));
    assert.equal(transform(), initial);
    await act(async () => dispatch(window, "keydown", { key: "Escape" }));
    assert.equal(document.querySelector(".fs-overlay"), null);
    await act(async () => dispatch(area, "wheel", { deltaX: 10, deltaY: 10 }));
    assert.notEqual(transform(), initial);

    // The pan cursor follows the drag without a move, and a cancelled pointer ends the drag.
    await act(async () => button("Pan").click());
    for (const end of ["pointerup", "pointercancel"]) {
      await act(async () => dispatch(area, "pointerdown", { clientX: 0, clientY: 0, pointerId: 1 }));
      assert.match(area.getAttribute("style"), /grabbing/);
      await act(async () => dispatch(area, end, { pointerId: 1 }));
      assert.doesNotMatch(area.getAttribute("style"), /grabbing/);
      const released = transform();
      await act(async () => dispatch(area, "pointermove", { clientX: 50, clientY: 50 }));
      assert.equal(transform(), released);
    }

    await act(async () => button("Ask Designer").click());
    await act(async () => enterText(ask(), "Initial request"));
    await act(async () => dispatch(ask(), "keydown", { key: "Escape" }));
    assert.equal(ask(), null);
    await act(async () => button("Ask Designer").click());
    assert.equal(ask().value, "Initial request");

    await act(async () => dispatch(ask().closest("form"), "submit"));
    assert.deepEqual(sent, ["@Designer [.strix/canvas/Home] Initial request"]);
    await act(async () => enterText(ask(), "Next request"));
    await act(async () => pendingAsk.resolve({ id: 1 }));
    assert.equal(ask().value, "Next request");

    await act(async () => button("Comment").click());
    await act(async () => placeComment(10));
    await act(async () => enterText(comment(), "Keep this comment"));
    await act(async () => placeComment(20));
    assert.equal(comment().value, "Keep this comment");
    assert.match(comment().closest("form").textContent, /index\.html, at 20,10/);
  } finally {
    await act(async () => root.unmount());
    client.clear();
    notifyManager.setScheduler((callback) => setTimeout(callback, 0));
  }
});
