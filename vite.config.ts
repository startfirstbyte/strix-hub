import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Configuration for Tauri: fixed port, not deleting Tauri's log screen.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: { target: "es2022", sourcemap: false },
});
