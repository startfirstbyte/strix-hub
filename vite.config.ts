import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Cấu hình cho Tauri: cổng cố định, không xoá màn hình log của Tauri.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: { target: "es2022", sourcemap: false },
});
