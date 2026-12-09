import React from "react";
import ReactDOM from "react-dom/client";
import "@fontsource/be-vietnam-pro/400.css";
import "@fontsource/be-vietnam-pro/500.css";
import "@fontsource/be-vietnam-pro/600.css";
import "@fontsource/jetbrains-mono/400.css";
import "./styles.css";
import App from "./App";

// Chụm hai ngón trên touchpad đến dưới dạng wheel + Ctrl. Chặn ở mọi nơi để cả giao diện không bị
// phóng to; canvas tự xử lý sự kiện này để zoom artboard.
window.addEventListener("wheel", (e) => { if (e.ctrlKey || e.metaKey) e.preventDefault(); }, { passive: false });

// Thả file ra ngoài khung chat: mặc định webview mở file đó thay cho giao diện, nên chặn lại.
// Khung chat đã tự `preventDefault` thì để yên.
window.addEventListener("dragover", (e) => {
  if (e.defaultPrevented || !e.dataTransfer?.types.includes("Files")) return;
  e.preventDefault();
  e.dataTransfer.dropEffect = "none";
});
window.addEventListener("drop", (e) => {
  if (e.dataTransfer?.types.includes("Files")) e.preventDefault();
});

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
