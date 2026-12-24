// @ts-check
// Runs inside each sandboxed artboard. `src-tauri/src/canvas_protocol.rs` embeds this file as an inline
// classic script, so it cannot import at run time and must not contain a closing script tag.
//
// It reports the content size 150 ms and 1.2 s after load, to catch content built late. The canvas uses
// the size when the artboard does not declare `strix:size`. It also forwards Escape, Ctrl/Cmd zoom keys
// and pinch or Ctrl+wheel, which the iframe would otherwise keep.
(function () {
  /** @param {import("../lib/canvasProbeMessage").ProbeMessage} message */
  function post(message) {
    parent.postMessage(message, "*");
  }

  function isLive() {
    if (Array.from(document.scripts).some((script) => script.id !== "strix-probe")) return true;
    return !!document.querySelector("[onclick],[onchange],[oninput],[onsubmit],[onkeydown],[onpointerdown],[onmousedown]");
  }

  function reportSize() {
    const root = document.documentElement;
    const body = document.body;
    post({
      strixSize: {
        live: isLive(),
        w: Math.max(root.scrollWidth, body ? body.scrollWidth : 0),
        h: Math.max(root.scrollHeight, body ? body.scrollHeight : 0),
      },
    });
  }

  addEventListener("load", () => {
    setTimeout(reportSize, 150);
    setTimeout(reportSize, 1200);
  });

  addEventListener("wheel", (event) => {
    if (!(event.ctrlKey || event.metaKey)) return;
    event.preventDefault();
    post({ strixWheel: { dy: event.deltaY, x: event.clientX, y: event.clientY } });
  }, { passive: false });

  addEventListener("keydown", (event) => {
    const key = event.key;
    if (key === "Escape") {
      post({ strixKey: key });
      return;
    }
    if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
    if (key === "=" || key === "+" || key === "-" || key === "_" || key === "0") {
      event.preventDefault();
      post({ strixKey: key });
    }
  });
})();
