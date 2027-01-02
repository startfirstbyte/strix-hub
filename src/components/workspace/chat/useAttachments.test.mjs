import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { createServer } from "vite";

let server, filesFromPaste, describeFile;

before(async () => {
  server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, watch: null, ws: false },
  });
  ({ filesFromPaste, describeFile } = await server.ssrLoadModule("/src/components/workspace/chat/useAttachments.ts"));
});

after(() => server?.close());

/** Paste into a box that holds "ab" with the caret in the middle. */
function paste(text, files = []) {
  const input = {
    value: "ab",
    selectionStart: 1,
    selectionEnd: 1,
    inputEvents: 0,
    setRangeText(inserted, start, end) {
      this.value = this.value.slice(0, start) + inserted + this.value.slice(end);
    },
    dispatchEvent(event) {
      if (event.type === "input" && event.bubbles) this.inputEvents += 1;
    },
  };
  let prevented = false;
  const attached = filesFromPaste({
    clipboardData: {
      items: files.map((file) => ({ kind: "file", getAsFile: () => file })),
      getData: (type) => (type === "text/plain" ? text : ""),
    },
    currentTarget: input,
    preventDefault: () => { prevented = true; },
  });
  return { attached, input, prevented };
}

const dataUrl = (bytes, mime = "image/png") => `data:${mime};base64,${Buffer.from(bytes).toString("base64")}`;
const large = new Uint8Array(3_000_000).map((_, i) => i % 251);

test("attaches a picture copied as a data URL instead of inserting its base64", async () => {
  const { attached, input, prevented } = paste(`${dataUrl(large, "image/jpeg")}\n`);
  assert.equal(prevented, true);
  assert.equal(input.value, "ab");
  assert.equal(attached.length, 1);
  assert.deepEqual(new Uint8Array(await attached[0].arrayBuffer()), large);
  const details = describeFile(attached[0], 0, true);
  URL.revokeObjectURL(details.previewUrl);
  assert.equal(details.mime, "image/jpeg");
  assert.match(details.name, /^pasted-.*\.jpg$/);
});

test("inserts the text around a copied picture at the caret", () => {
  const { attached, input, prevented } = paste(`look at this ${dataUrl(large)}`);
  assert.equal(prevented, true);
  assert.equal(attached.length, 1);
  assert.equal(input.value, "alook at thisb");
  assert.equal(input.inputEvents, 1);
});

test("attaches a picture once when the clipboard also holds its rendered file", () => {
  const render = new File(["png"], "image.png", { type: "image/png" });
  assert.equal(paste(dataUrl([1, 2, 3]), [render]).attached.length, 1);
});

test("leaves ordinary text, icons in code and broken base64 to the browser", () => {
  for (const text of ["hello", `a { background: url(${dataUrl([1, 2, 3])}) }`, "data:image/png;base64,abcde"]) {
    const { attached, prevented } = paste(text);
    assert.deepEqual([attached.length, prevented], [0, false]);
  }
});

test("still attaches a screenshot and ignores the render that comes with copied text", () => {
  const render = new File(["png"], "image.png", { type: "image/png" });
  const screenshot = paste("", [render]);
  assert.deepEqual([screenshot.attached.length, screenshot.prevented], [1, true]);
  const cells = paste("A1\tB1", [render]);
  assert.deepEqual([cells.attached.length, cells.prevented], [0, false]);
});
