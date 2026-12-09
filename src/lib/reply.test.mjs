// Test cho src/lib/reply.ts. Chạy: npm test (node --test, Node tự bỏ kiểu TS khi import).
import { test } from "node:test";
import assert from "node:assert/strict";
import { fileAction, isExecutable, linkTarget, splitStatus } from "./reply.ts";

test("tách tiền tố trạng thái ở đầu tin", () => {
  assert.deepEqual(splitStatus("DONE — đã sửa xong"), { status: "done", rest: "đã sửa xong" });
  assert.deepEqual(splitStatus("ASK: dùng cổng nào?"), { status: "ask", rest: "dùng cổng nào?" });
  assert.deepEqual(splitStatus("BLOCKED - thiếu quyền"), { status: "blocked", rest: "thiếu quyền" });
  assert.deepEqual(splitStatus("PLAN\n1. a\n2. b"), { status: "plan", rest: "1. a\n2. b" });
  assert.deepEqual(splitStatus("WIP đang làm"), { status: "wip", rest: "đang làm" });
  assert.deepEqual(splitStatus("**DONE** — xong"), { status: "done", rest: "xong" });
  assert.deepEqual(splitStatus("DONE"), { status: "done", rest: "" });
});

test("không nhận tiền tố ở giữa câu hay dính chữ", () => {
  assert.equal(splitStatus("Đã DONE rồi").status, null);
  assert.equal(splitStatus("DONEX xong").status, null);
  assert.equal(splitStatus("done xong").status, null);
  assert.equal(splitStatus("ASKED hỏi").status, null);
  assert.equal(splitStatus("**DONE xong").status, null);
  assert.equal(splitStatus("Câu trả lời thường").rest, "Câu trả lời thường");
});

test("rút gọn link file:/// kèm #L", () => {
  assert.deepEqual(linkTarget("file:///Users/a/strix/crates/hub/src/agents.rs#L185-L239"), {
    kind: "file",
    file: { path: "/Users/a/strix/crates/hub/src/agents.rs", name: "agents.rs", lines: "185–239", absolute: true },
  });
  const one = linkTarget("file:///Users/a/x.ts#L12");
  assert.equal(one.kind === "file" && one.file.lines, "12");
  const cols = linkTarget("file:///Users/a/x.ts#L12C3-L40C1");
  assert.equal(cols.kind === "file" && cols.file.lines, "12–40");
  const none = linkTarget("file:///Users/a/x.ts");
  assert.equal(none.kind === "file" && none.file.lines, null);
});

test("decode đường dẫn có khoảng trắng, Unicode và ổ đĩa Windows", () => {
  const win = linkTarget("file:///C:/Users/Nam%20Nguyen/D%E1%BB%B1%20%C3%A1n/main.rs#L3");
  assert.equal(win.kind, "file");
  assert.equal(win.file.path, "C:/Users/Nam Nguyen/Dự án/main.rs");
  assert.equal(win.file.name, "main.rs");
  // `%` lẻ không làm hỏng việc decode.
  const bad = linkTarget("/tmp/100%.txt");
  assert.equal(bad.kind === "file" && bad.file.path, "/tmp/100%.txt");
});

test("đường dẫn trần và hậu tố :dòng", () => {
  const abs = linkTarget("/Users/a/src/lib.rs:42");
  assert.deepEqual(abs, { kind: "file", file: { path: "/Users/a/src/lib.rs", name: "lib.rs", lines: "42", absolute: true } });
  const range = linkTarget("crates/hub/src/hub.rs:10-20");
  assert.deepEqual(range, { kind: "file", file: { path: "crates/hub/src/hub.rs", name: "hub.rs", lines: "10–20", absolute: false } });
  const drive = linkTarget("C:\\work\\a.rs");
  assert.equal(drive.kind === "file" && drive.file.absolute, true);
  assert.equal(drive.kind === "file" && drive.file.name, "a.rs");
});

test("link web chỉ nhận http/https", () => {
  assert.deepEqual(linkTarget("https://github.com/x/y"), { kind: "url", url: "https://github.com/x/y" });
  assert.deepEqual(linkTarget("HTTP://example.com"), { kind: "url", url: "http://example.com/" });
});

test("chặn scheme nguy hiểm, kể cả khi ngụy trang", () => {
  for (const href of [
    "javascript:alert(1)",
    " javascript:alert(1)",
    "JaVaScRiPt:alert(1)",
    "java\tscript:alert(1)",
    "java\nscript:alert(1)",
    "\u0001javascript:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "vbscript:msgbox(1)",
    "mailto:a@b.c",
    "tauri://localhost/x",
    "",
    "#heading",
    "//evil.example/x",
  ]) {
    assert.deepEqual(linkTarget(href), { kind: "none" }, href);
  }
  assert.deepEqual(linkTarget(null), { kind: "none" });
});

test("nhận ra file sẽ bị chạy khi mở", () => {
  assert.equal(isExecutable("C:/x/setup.EXE"), true);
  assert.equal(isExecutable("/tmp/run.sh"), true);
  assert.equal(isExecutable("/Applications/X.app"), true);
  assert.equal(isExecutable("C:/x/tool.py"), true);
  assert.equal(isExecutable("/a/agents.rs"), false);
  assert.equal(isExecutable("/a/README.md"), false);
  assert.equal(isExecutable("/a/.bashrc"), false);
});

test("file chữ thì mở, file chạy được thì không, file khác chỉ hiện trong thư mục", () => {
  assert.equal(fileAction("/a/crates/hub/src/agents.rs"), "open");
  assert.equal(fileAction("C:/x/README.MD"), "open");
  assert.equal(fileAction("/a/Makefile"), "open");
  assert.equal(fileAction("/a/run.sh"), "none");
  assert.equal(fileAction("C:/x/setup.exe"), "none");
  assert.equal(fileAction("/a/app.js"), "none");
  assert.equal(fileAction("/a/shot.png"), "reveal");
  assert.equal(fileAction("/a/page.html"), "reveal");
  assert.equal(fileAction("/a/noext"), "reveal");
});
