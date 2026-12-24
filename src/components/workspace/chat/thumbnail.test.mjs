// Chat shows a small copy of an attached picture, so a large photo is not held at full size. Run: npm test.
import assert from "node:assert/strict";
import { test } from "node:test";
import { thumbnailSize, thumbnailUrl } from "./thumbnail.ts";

test("a large picture is shrunk until it still covers the thumbnail box", () => {
  assert.deepEqual(thumbnailSize(4000, 3000), { width: 640, height: 480 });
  // A portrait photo keeps the box's width, a screenshot its height.
  assert.deepEqual(thumbnailSize(3000, 4000), { width: 640, height: 853 });
  assert.deepEqual(thumbnailSize(1920, 1080), { width: 853, height: 480 });
  // Shrinking a small or a very flat picture would blur it.
  assert.equal(thumbnailSize(640, 480), null);
  assert.equal(thumbnailSize(2000, 300), null);
  assert.equal(thumbnailSize(0, 0), null);
});

/** Stands in for the browser's image and canvas: every picture decodes as 4000x3000. */
function fakeBrowser(t, { decode = async () => {} } = {}) {
  const drawn = [];
  const canvas = {
    getContext: () => ({ drawImage: (_image, x, y, width, height) => drawn.push([width, height]) }),
    toDataURL: (type) => `data:${type};base64,small`,
  };
  const globals = {
    Image: class {
      naturalWidth = 4000;
      naturalHeight = 3000;
      decode = decode;
    },
    document: { createElement: () => canvas },
  };
  for (const [name, value] of Object.entries(globals)) {
    const before = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
    t.after(() => {
      if (before) Object.defineProperty(globalThis, name, before);
      else delete globalThis[name];
    });
  }
  return drawn;
}

test("a photo is redrawn small, while GIF and SVG stay as they are", async (t) => {
  const drawn = fakeBrowser(t);

  assert.equal(await thumbnailUrl("data:image/jpeg;base64,big", "image/jpeg"), "data:image/webp;base64,small");
  assert.deepEqual(drawn, [[640, 480]]);
  assert.equal(await thumbnailUrl("data:image/gif;base64,moving", "image/gif"), "data:image/gif;base64,moving");
  assert.equal(await thumbnailUrl("data:image/svg+xml;base64,vector", "image/svg+xml"), "data:image/svg+xml;base64,vector");
  assert.equal(drawn.length, 1);
});

test("a picture that cannot be decoded is shown as it is", async (t) => {
  fakeBrowser(t, { decode: async () => { throw new Error("broken"); } });

  assert.equal(await thumbnailUrl("data:image/png;base64,broken", "image/png"), "data:image/png;base64,broken");
});
