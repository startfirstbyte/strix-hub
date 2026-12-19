import React from "react";
import ReactDOM from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import "@fontsource/be-vietnam-pro/400.css";
import "@fontsource/be-vietnam-pro/500.css";
import "@fontsource/be-vietnam-pro/600.css";
import "@fontsource/jetbrains-mono/400.css";
import "./styles.css";
import App from "./App";
import ErrorBoundary from "./components/shared/ErrorBoundary";
import { installGlobalErrorHandlers } from "./lib/uiErrors";
import { applyTheme, savedTheme } from "./lib/theme";

installGlobalErrorHandlers();
// Before the first render, so a saved theme does not flash the Auto palette on startup.
applyTheme(savedTheme());

// The two fingers on the touchpad come in the form of a wheel + Ctrl. Block
// everywhere so that the interface is not magnified; the canvas handles this event itself to zoom artboard.
window.addEventListener("wheel", (e) => { if (e.ctrlKey || e.metaKey) e.preventDefault(); }, { passive: false });

// Release the file outside the chat frame: by default webview opens that file instead of the interface, so it should be blocked.
// The chat room has `preventDefault` on its own.
window.addEventListener("dragover", (e) => {
  if (e.defaultPrevented || !e.dataTransfer?.types.includes("Files")) return;
  e.preventDefault();
  e.dataTransfer.dropEffect = "none";
});
window.addEventListener("drop", (e) => {
  if (e.dataTransfer?.types.includes("Files")) e.preventDefault();
});

// The Tauri bridge reaches the local Hub even when the device is offline.
const queryClient = new QueryClient({
  defaultOptions: {
    queries: { networkMode: "always", retry: false, refetchOnReconnect: false, refetchOnWindowFocus: false },
    mutations: { networkMode: "always", retry: false },
  },
});

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <ErrorBoundary>
      <QueryClientProvider client={queryClient}>
        <App />
      </QueryClientProvider>
    </ErrorBoundary>
  </React.StrictMode>,
);
