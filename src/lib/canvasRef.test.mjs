// Test for src/lib/canvasRef.ts. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { canvasRefFromPath, splitCanvasRefs } from "./canvasRef.ts";

const ref = (page, file) => ({ page, file });

test("reads relative, backslash, dot and leading-slash artboard paths", () => {
  const home = ref("Home", "Login.html");
  assert.deepEqual(canvasRefFromPath(".strix/canvas/Home/Login.html", null), home);
  assert.deepEqual(canvasRefFromPath(".strix\\canvas\\Home\\Login.html", null), home);
  assert.deepEqual(canvasRefFromPath("./.strix/canvas/Home/Login.html", "/proj"), home);
  assert.deepEqual(canvasRefFromPath("/.strix/canvas/Home/Login.html", "/proj"), home);
  assert.deepEqual(canvasRefFromPath("  .strix/canvas/Home/LOGIN.HTML  ", null), ref("Home", "LOGIN.HTML"));
});

test("absolute paths count only inside the room's project folder", () => {
  const board = ref("Home", "Login.html");
  assert.deepEqual(canvasRefFromPath("C:\\Users\\Me\\proj\\.strix\\canvas\\Home\\Login.html", "C:\\Users\\Me\\proj"), board);
  assert.deepEqual(canvasRefFromPath("c:/users/me/proj/.strix/canvas/Home/Login.html", "C:\\Users\\Me\\proj\\"), board);
  assert.deepEqual(canvasRefFromPath("/home/me/proj/.strix/canvas/Home/Login.html", "/home/me/proj"), board);
  assert.equal(canvasRefFromPath("/home/me/Proj/.strix/canvas/Home/Login.html", "/home/me/proj"), null);
  assert.equal(canvasRefFromPath("/home/me/other/.strix/canvas/Home/Login.html", "/home/me/proj"), null);
  assert.equal(canvasRefFromPath("C:\\Users\\Me\\other\\.strix\\canvas\\Home\\Login.html", "C:\\Users\\Me\\proj"), null);
  assert.equal(canvasRefFromPath("/home/me/proj/.strix/canvas/Home/Login.html", null), null);
  assert.equal(canvasRefFromPath("/home/me/proj2/.strix/canvas/Home/Login.html", "/home/me/proj"), null);
});

test("drops a line suffix and accepts spaces and Unicode names", () => {
  assert.deepEqual(canvasRefFromPath(".strix/canvas/Home/Login.html:12", null), ref("Home", "Login.html"));
  assert.deepEqual(canvasRefFromPath(".strix/canvas/Home/Login.html:12-40", null), ref("Home", "Login.html"));
  assert.deepEqual(canvasRefFromPath(".strix/canvas/Home/Login.html:12:3", null), ref("Home", "Login.html"));
  assert.deepEqual(canvasRefFromPath(".strix/canvas/My Page/Màn hình 1.html", null), ref("My Page", "Màn hình 1.html"));
  assert.deepEqual(canvasRefFromPath(".strix/canvas/_kit/Components.html", null), ref("_kit", "Components.html"));
});

test("rejects paths that are not an artboard file", () => {
  for (const path of [
    ".strix/canvas/_kit/kit.css",
    ".strix/canvas/<page>/<Name>.html",
    ".strix/canvas/Home/sub/Login.html",
    ".strix/canvas/Home/.hidden.html",
    ".strix/canvas/.git/Login.html",
    ".strix/canvas/Home/.html",
    ".strix/canvas//Login.html",
    ".strix/canvas/Home",
    ".strix/canvas/Home/",
    "docs/.strix/canvas/Home/Login.html",
    "src/App.html",
  ]) assert.equal(canvasRefFromPath(path, null), null, path);
});

test("splits plain text around artboard paths", () => {
  const board = { path: ".strix/canvas/Home/Login.html", ref: ref("Home", "Login.html") };
  assert.deepEqual(splitCanvasRefs("no paths here", null), ["no paths here"]);
  assert.deepEqual(splitCanvasRefs("", null), [""]);
  assert.deepEqual(splitCanvasRefs("See .strix/canvas/Home/Login.html.", null), ["See ", board, "."]);
  assert.deepEqual(splitCanvasRefs("(.strix/canvas/Home/Login.html)", null), ["(", board, ")"]);
  assert.deepEqual(splitCanvasRefs("[.strix/canvas/Home/Login.html], done", null), ["[", board, "], done"]);
  assert.deepEqual(splitCanvasRefs(".strix/canvas/Home/Login.html: ready!", null), [board, ": ready!"]);
  assert.deepEqual(splitCanvasRefs("`.strix/canvas/Home/Login.html`", null), ["`", board, "`"]);
});

test("splits two paths and keeps a line suffix in the path", () => {
  const text = "A .strix\\canvas\\Home\\A.html and .strix/canvas/Home/B.html:7; ok";
  assert.deepEqual(splitCanvasRefs(text, null), [
    "A ",
    { path: ".strix\\canvas\\Home\\A.html", ref: ref("Home", "A.html") },
    " and ",
    { path: ".strix/canvas/Home/B.html:7", ref: ref("Home", "B.html") },
    "; ok",
  ]);
});

test("leaves URLs, other projects and non-artboards as text", () => {
  for (const text of [
    "https://github.com/x/y/.strix/canvas/a/B.html",
    "open /other/proj/.strix/canvas/a/B.html now",
    "see .strix/canvas/_kit/kit.css",
  ]) assert.deepEqual(splitCanvasRefs(text, "/home/me/proj"), [text]);
});

test("concatenating the parts gives back the text", () => {
  const folder = "C:\\proj";
  const text = "x C:\\proj\\.strix\\canvas\\Home\\A.html, (.strix/canvas/B/C.html:3-4)... https://a.b/.strix/canvas/a/B.html\n— end…";
  const parts = splitCanvasRefs(text, folder);
  assert.equal(parts.map((part) => typeof part === "string" ? part : part.path).join(""), text);
  assert.equal(parts.filter((part) => typeof part !== "string").length, 2);
});
