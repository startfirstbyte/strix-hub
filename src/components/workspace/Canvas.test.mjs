import assert from "node:assert/strict";
import { test } from "node:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";
import { act, createElement } from "react";
import { createServer } from "vite";

/** A DOM without layout, with 800x600 for every element's client size. */
function installDom(t) {
  const { window, document } = parseHTML("<html><body><div id='root'></div></body></html>");
  document.oninput = null;
  window.HTMLElement.prototype.getBoundingClientRect = () => ({ left: 0, top: 0 });
  // Linkedom has no modal dialog: record the open state and the call.
  Object.assign(window.HTMLElement.prototype, {
    showModal() { this.setAttribute("open", ""); this.modal = true; },
    close() { this.removeAttribute("open"); },
  });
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
  return { window, document };
}

/**
 * The Tauri bridge for Canvas tests: the app command goes to `api`, and the window and event
 * commands that WindowControls issues get a plain answer. Any other command fails the test.
 */
function installTauri(window, api) {
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" } },
    convertFileSrc: () => "about:blank",
    transformCallback: () => 1,
    async invoke(command, args) {
      if (command === "plugin:window|is_maximized") return false;
      if (command === "plugin:event|listen") return 1;
      if (command === "plugin:event|unlisten") return null;
      assert.equal(command, "api");
      return api(args);
    },
  };
}

async function loadCanvas(t) {
  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  t.after(() => server.close());
  const { default: Canvas } = await server.ssrLoadModule("/src/components/workspace/Canvas.tsx");
  const { createRoot } = await import("react-dom/client");
  return { Canvas, createRoot };
}

test("Canvas keeps the initial page across refreshes and preserves Ask and comment drafts", async (t) => {
  const { window, document } = installDom(t);

  const pendingAsk = Promise.withResolvers();
  const sent = [];
  installTauri(window, async ({ path, body }) => {
    if (path === "/rooms/demo/canvas") {
      return { version: 1, pages: [{ name: "Home", boards: [{ file: "index.html", width: 100, height: 100 }] }] };
    }
    if (path === "/rooms/demo/messages") {
      sent.push(body.text);
      return pendingAsk.promise;
    }
    assert.fail(`Unexpected API path: ${path}`);
  });

  const { Canvas, createRoot } = await loadCanvas(t);
  const client = new QueryClient();
  const root = createRoot(document.getElementById("root"));
  notifyManager.setScheduler(queueMicrotask);

  const button = (name) => [...document.querySelectorAll("button")]
    .find((node) => (node.getAttribute("aria-label") ?? node.textContent.trim()) === name);
  const ask = () => document.querySelector('input[placeholder="Ask Claude"]');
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
      code: "demo", version: 1, full: false, onExpand() {}, onClose() {},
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
    const overlay = () => document.querySelector(".fs-overlay");
    await act(async () => dispatch(document.querySelector(".board-wrap"), "dblclick"));
    assert.equal(overlay().tagName, "DIALOG");
    assert.equal(overlay().modal, true);
    assert.ok(overlay().hasAttribute("open"));
    await act(async () => dispatch(area, "wheel", { deltaX: 10, deltaY: 10 }));
    assert.equal(transform(), initial);
    await act(async () => dispatch(window, "keydown", { key: "Escape" }));
    assert.equal(overlay(), null);
    // Run opens the same dialog; the native cancel event (Esc) and Stop both close it.
    await act(async () => button("Run").click());
    assert.ok(overlay().hasAttribute("open"));
    await act(async () => dispatch(overlay(), "cancel"));
    assert.equal(overlay(), null);
    await act(async () => button("Run").click());
    await act(async () => button("Stop").click());
    assert.equal(overlay(), null);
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
    assert.deepEqual(sent, ["@Claude [.strix/canvas/Home] Initial request"]);
    await act(async () => enterText(ask(), "Next request"));
    await act(async () => pendingAsk.resolve({ id: 1 }));
    assert.equal(ask().value, "Next request");

    await act(async () => button("Comment").click());
    await act(async () => placeComment(10));
    await act(async () => enterText(comment(), "Keep this comment"));
    await act(async () => placeComment(20));
    assert.equal(comment().value, "Keep this comment");
    assert.match(comment().closest("form").textContent, /index\.html, at 20,10/);

    // Topic groups come first, each in one row; a topic named "Desktop" stays apart from the device group.
    const board = (file, group = null, width = 100) => ({ file, width, height: 100, group });
    const boards = [
      board("A.html", "Part 10"), board("B.html", "Part 2"), board("C.html", "Part 2"),
      board("D.html", "Desktop"), board("E.html", null, 1440), board("index.html"),
    ];
    const titles = () => [...document.querySelectorAll(".group-title")].map((node) => node.textContent);
    await act(async () => button("Select").click());
    await act(async () => client.setQueryData(key, { version: 3, pages: [{ name: "Home", boards }] }));
    assert.deepEqual(titles(), ["Desktop 1", "Part 2 2", "Part 10 1", "Desktop 1", "Mobile 1"]);
    assert.match(document.querySelectorAll(".board-grid")[1].getAttribute("style"), /repeat\(2, max-content\)/);

    // The list starts hidden in a narrow window and shows every board.
    assert.equal(document.querySelector(".board-list"), null);
    await act(async () => button("Artboard list").click());
    assert.equal(button("Artboard list").getAttribute("aria-pressed"), "true");
    const current = () => document.querySelector('.board-list [aria-current="true"]').textContent;
    assert.equal(document.querySelectorAll(".board-list button").length, boards.length);

    // Picking a board selects it for Run and centers it, and a later refresh does not fit it away.
    const sizes = { offsetWidth: 200, offsetHeight: 100, offsetLeft: 1000, offsetTop: 500 };
    for (const [name, value] of Object.entries(sizes)) {
      Object.defineProperty(window.HTMLElement.prototype, name, { configurable: true, value });
    }
    await act(async () => button("C").click());
    assert.equal(current(), "C");
    assert.equal(button("Run").getAttribute("title"), "Run C.html: try it interactively");
    // 800x600 area less the 64 px toolbar, at 100%.
    const centered = "translate(-700px, -282px) scale(1)";
    assert.equal(transform(), centered);
    await act(async () => client.setQueryData(key, {
      version: 4, pages: [{ name: "Home", boards: boards.map((b) => ({ ...b, group: "All" })) }],
    }));
    assert.deepEqual(titles(), ["All 6"]);
    assert.equal(transform(), centered);

    // The toolbar has no All | One switch, artboard select or folder button.
    for (const name of ["All", "One", "Show in folder"]) assert.equal(button(name), undefined);
    assert.equal(document.querySelector(".canvas-bar select"), null);
    await act(async () => button("E").click());
    assert.equal(current(), "E");
    assert.equal(document.querySelectorAll("iframe.board").length, boards.length);
  } finally {
    await act(async () => root.unmount());
    client.clear();
    notifyManager.setScheduler((callback) => setTimeout(callback, 0));
  }
});

test("Canvas shows a revealed artboard from a fresh read, keeps it centered, and reports an unknown one", async (t) => {
  const { window, document } = installDom(t);
  const home = { name: "Home", boards: [{ file: "index.html", width: 100, height: 100 }] };
  const flow = { name: "Flow", boards: ["Login.html", "Other.html"].map((file) => ({ file, width: 100, height: 100 })) };
  let reads = 0;
  installTauri(window, async ({ path }) => {
    assert.equal(path, "/rooms/demo/canvas");
    // The Flow page is written after the first read, so only a new read finds it.
    return { version: ++reads, pages: reads === 1 ? [home] : [home, flow] };
  });
  const { Canvas, createRoot } = await loadCanvas(t);
  const client = new QueryClient();
  const root = createRoot(document.getElementById("root"));
  notifyManager.setScheduler(queueMicrotask);
  const show = (reveal) => act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(Canvas, {
    code: "demo", version: 1, full: false, reveal, onExpand() {}, onClose() {},
  }))));
  const transform = () => document.querySelector(".boards").style.transform;
  const run = () => [...document.querySelectorAll("button")].find((node) => node.textContent.includes("Run"))
    .getAttribute("title");
  const place = (left) => {
    for (const [name, value] of Object.entries({ offsetWidth: 200, offsetHeight: 100, offsetLeft: left, offsetTop: 500 })) {
      Object.defineProperty(window.HTMLElement.prototype, name, { configurable: true, value });
    }
  };
  const key = ["room", "demo", "canvas"];
  /** The board moves and its group changes, as when artboards report their size. */
  const relayout = (left, id) => {
    place(left);
    return act(async () => client.setQueryData(key, {
      version: id, pages: [home, { ...flow, boards: flow.boards.map((b) => ({ ...b, group: `Layout ${id}` })) }],
    }));
  };

  try {
    place(1000);
    await show(null);
    assert.equal(document.querySelector("iframe.board").dataset.page, "Home");
    assert.deepEqual(client.getQueryData(key).pages.map((p) => p.name), ["Home"]);
    const fitted = transform();
    assert.equal(fitted, "translate(300px, 218px) scale(1)");

    await show({ page: "Flow", file: "Login.html" });
    assert.equal(document.querySelector(".canvas-pages button").textContent, "Flow");
    assert.deepEqual([...document.querySelectorAll("iframe.board")].map((f) => f.dataset.file), ["Login.html", "Other.html"]);
    assert.match(run(), /^Run Login\.html/);
    // 800x600 area less the 64 px toolbar: the board is centered at 100%.
    assert.equal(transform(), "translate(-700px, -282px) scale(1)");

    assert.equal(reads, 2);
    // Artboards report their height after mounting, which moves the board: it stays centered.
    await relayout(1100, 11);
    assert.equal(transform(), "translate(-800px, -282px) scale(1)");

    await act(async () => document.querySelector(".canvas-area").dispatchEvent(
      Object.assign(new window.Event("wheel", { bubbles: true, cancelable: true }), { deltaX: 10, deltaY: 10 })));
    const panned = transform();
    assert.equal(panned, "translate(-810px, -292px) scale(1)");
    await relayout(1200, 12);
    assert.equal(transform(), panned);

    await show({ page: "Flow", file: "Missing.html" });
    assert.equal(document.querySelector(".canvas-flash").textContent, "Flow/Missing.html is not in the canvas");
    assert.equal(document.querySelector(".canvas-pages button").textContent, "Flow");
    assert.match(run(), /^Run Login\.html/);
    assert.equal(transform(), panned);

    // A new object for the same board selects it again and centers it.
    await show({ page: "Flow", file: "Other.html" });
    assert.match(run(), /^Run Other\.html/);
    assert.equal(transform(), "translate(-900px, -282px) scale(1)");
  } finally {
    await act(async () => root.unmount());
    client.clear();
    notifyManager.setScheduler((callback) => setTimeout(callback, 0));
  }
});

test("Run shows a desktop artboard edge to edge and keeps a phone artboard at its width", async (t) => {
  const { window, document } = installDom(t);
  const board = (file, width, height) => ({ file, width, height });
  installTauri(window, async ({ path }) => {
    assert.equal(path, "/rooms/demo/canvas");
    return { version: 1, pages: [{ name: "Home", boards: [
      board("Wide.html", 1440, 900), board("Mid.html", 1200, 800), board("Phone.html", 390, 2000),
    ] }] };
  });
  const { Canvas, createRoot } = await loadCanvas(t);
  const client = new QueryClient();
  const root = createRoot(document.getElementById("root"));
  notifyManager.setScheduler(queueMicrotask);
  const button = (name) => [...document.querySelectorAll("button")]
    .find((node) => (node.getAttribute("aria-label") ?? node.textContent.trim()) === name);
  const dialog = () => document.querySelector(".fs-overlay");
  const near = (actual, expected) => assert.ok(Math.abs(actual - expected) < 0.01, `${actual} is not ${expected}`);
  const measure = () => {
    const frame = dialog().querySelector(".fs-frame");
    const iframe = dialog().querySelector("iframe");
    return {
      frame: [parseFloat(frame.style.width), parseFloat(frame.style.height)],
      iframe: [parseFloat(iframe.style.width), parseFloat(iframe.style.height)],
      scale: parseFloat(/scale\(([\d.]+)\)/.exec(iframe.style.transform)[1]),
    };
  };
  const setStage = (width, height) => {
    Object.defineProperties(window.HTMLElement.prototype, {
      clientWidth: { configurable: true, value: width },
      clientHeight: { configurable: true, value: height },
    });
  };
  /** Pick a board from the artboard list, run it, and measure the dialog. */
  async function run(file) {
    await act(async () => button(file.replace(".html", "")).click());
    await act(async () => button("Run").click());
    return measure();
  }

  try {
    await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(Canvas, {
      code: "demo", version: 1, full: false, onExpand() {}, onClose() {},
    }))));
    await act(async () => button("Artboard list").click());

    // 1440 wide in an 800x600 window: shrink to the width, fill the height at the window's real size.
    let m = await run("Wide.html");
    near(m.scale, 800 / 1440);
    near(m.iframe[0], 1440);
    near(m.iframe[1], 1080);
    near(m.frame[0], 800);
    near(m.frame[1], 600);
    for (const name of ["Minimize", "Maximize"]) assert.ok(dialog().querySelector(`button[aria-label="${name}"]`), name);
    assert.equal(dialog().querySelector(".fs-bar"), null);
    assert.equal(dialog().querySelector("button").getAttribute("aria-label"), "Stop");
    assert.equal(dialog().querySelector("[data-tauri-drag-region]").textContent, "Wide");
    await act(async () => button("Stop").click());

    // A desktop board narrower than the stage still fills it, at 100%.
    setStage(1600, 900);
    m = await run("Mid.html");
    assert.deepEqual([m.iframe, m.frame, m.scale], [[1600, 900], [1600, 900], 1]);
    await act(async () => button("Stop").click());

    // A phone board keeps its width, and its height is cut to the stage.
    setStage(800, 600);
    m = await run("Phone.html");
    assert.deepEqual([m.iframe, m.frame, m.scale], [[390, 600], [390, 600], 1]);
    await act(async () => button("Stop").click());
  } finally {
    await act(async () => root.unmount());
    client.clear();
    notifyManager.setScheduler((callback) => setTimeout(callback, 0));
  }
});

/** Renders the panel over two declared-size artboards of one page. */
async function renderBoards(t, boards) {
  // Registered first, so the panel unmounts while the DOM is still installed.
  let root, client;
  t.after(async () => {
    await act(async () => root?.unmount());
    client?.clear();
    notifyManager.setScheduler((callback) => setTimeout(callback, 0));
  });
  const { window, document } = installDom(t);
  installTauri(window, async ({ path }) => {
    assert.equal(path, "/rooms/demo/canvas");
    return { version: 7, pages: [{ name: "Home", boards }] };
  });
  const { Canvas, createRoot } = await loadCanvas(t);
  client = new QueryClient();
  root = createRoot(document.getElementById("root"));
  notifyManager.setScheduler(queueMicrotask);
  await act(async () => root.render(createElement(QueryClientProvider, { client }, createElement(Canvas, {
    code: "demo", version: 7, full: false, onExpand() {}, onClose() {},
  }))));
  return { window, document };
}

const sized = (file, fields) => ({ file, bytes: 10, modified: 100, width: 400, height: 300, group: null, ...fields });

test("each artboard is loaded with its own version, or the canvas version from an older Hub", async (t) => {
  const { document } = await renderBoards(t, [sized("A.html", { version: "a1" }), sized("B.html")]);

  assert.deepEqual([...document.querySelectorAll("iframe.board")].map((frame) => frame.getAttribute("src")),
    ["about:blank?v=a1", "about:blank?v=7"]);
});

test("panning moves the canvas without rendering the artboards again", async (t) => {
  // Each render of an artboard formats its modification time once.
  const rendered = t.mock.method(Date.prototype, "toLocaleTimeString");
  const { window, document } = await renderBoards(t, [sized("A.html"), sized("B.html")]);
  const fire = (type, clientX) => act(async () => {
    const event = Object.assign(new window.Event(type, { bubbles: true }), { clientX, clientY: 0 });
    document.querySelector(".canvas-area").dispatchEvent(event);
  });
  await act(async () => document.querySelector('[aria-label="Pan"]').click());
  const position = () => document.querySelector(".boards").style.transform;
  const before = { renders: rendered.mock.callCount(), position: position() };

  await fire("pointerdown", 0);
  await fire("pointermove", 40);
  await fire("pointermove", 80);
  await fire("pointerup", 80);

  assert.notEqual(position(), before.position);
  assert.equal(rendered.mock.callCount(), before.renders);
});
