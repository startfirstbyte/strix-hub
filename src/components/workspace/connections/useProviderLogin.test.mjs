import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (
      specifier.startsWith(".") &&
      !specifier.endsWith(".ts") &&
      !specifier.endsWith(".tsx") &&
      !specifier.endsWith(".mjs") &&
      context.parentURL?.startsWith("file:")
    ) {
      const base = new URL(specifier, context.parentURL);
      for (const ext of [".ts", ".tsx"]) {
        const candidate = new URL(base.href + ext);
        if (existsSync(fileURLToPath(candidate))) {
          return nextResolve(candidate.href, context);
        }
      }
    }
    return nextResolve(specifier, context);
  },
});

import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { parseHTML } from "linkedom";

const { useProviderLogin } = await import("./useProviderLogin.ts");

function setupDom() {
  const { window } = parseHTML("<!doctype html><html><body><div id='root'></div></body></html>");
  globalThis.window = window;
  globalThis.document = window.document;
  globalThis.HTMLElement = window.HTMLElement;
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  return window.document.getElementById("root");
}

function createHarness() {
  let emit = () => {};
  const calls = { start: [], cancel: [], refresh: [] };
  const transport = {
    startLogin: async (provider, session) => {
      calls.start.push({ provider, session });
    },
    cancelLogin: async (provider) => {
      calls.cancel.push(provider);
    },
    sendLoginInput: async () => {},
    refreshProvider: async (provider) => {
      calls.refresh.push(provider);
      return { provider, path: "/bin/claude", version: "1.0", models: [], logged_in: true, login_expires_at: null };
    },
    listenLoginEvents: async (onEvent) => {
      emit = onEvent;
      return () => {
        emit = () => {};
      };
    },
    openBrowser: async () => {},
  };
  return { transport, calls, emit: (ev) => emit(ev) };
}

test("useProviderLogin ignores late events after cancellation and cancels on unmount", async () => {
  const rootEl = setupDom();
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const { transport, calls, emit } = createHarness();
  let api;

  function Harness() {
    api = useProviderLogin(transport);
    return null;
  }

  const root = createRoot(rootEl);
  await act(async () => {
    root.render(
      React.createElement(QueryClientProvider, { client }, React.createElement(Harness)),
    );
  });

  assert.equal(api.eventsReady, true);

  await act(async () => {
    api.startSignIn("claude_code");
  });
  assert.equal(calls.start.length, 1);
  const session = calls.start[0].session;

  await act(async () => {
    api.cancelSignIn();
  });
  assert.deepEqual(calls.cancel, ["claude_code"]);
  assert.equal(api.login.phase.kind, "error");

  // Late event for the cancelled session must be ignored.
  await act(async () => {
    emit({ provider: "claude_code", session, kind: "done", success: true, message: null });
  });
  assert.equal(api.login.phase.kind, "error");
  assert.equal(calls.refresh.length, 0);

  // Starting a new attempt and unmounting mid-flow must cancel the active provider.
  await act(async () => {
    api.startSignIn("codex");
  });
  await act(async () => {
    root.unmount();
  });
  assert.deepEqual(calls.cancel, ["claude_code", "codex"]);
});

test("useProviderLogin keeps a running sign-in when the caller passes a new transport each render", async () => {
  const rootEl = setupDom();
  const { transport, calls, emit } = createHarness();
  let listens = 0;
  const listen = transport.listenLoginEvents;
  transport.listenLoginEvents = (onEvent) => {
    listens += 1;
    return listen(onEvent);
  };
  let api;

  function Harness() {
    api = useProviderLogin({ ...transport });
    return null;
  }

  const root = createRoot(rootEl);
  await act(async () => {
    root.render(React.createElement(Harness));
  });
  await act(async () => {
    api.startSignIn("claude_code");
  });
  const session = calls.start[0].session;

  assert.deepEqual(calls.cancel, []);
  assert.equal(listens, 1);
  await act(async () => {
    emit({ provider: "claude_code", session, kind: "done", success: true, message: null });
  });
  assert.equal(api.login.phase.kind, "success");
  await act(async () => {
    root.unmount();
  });
});
