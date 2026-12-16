import { defineConfig } from "vite";
import solid from "vite-plugin-solid";

// Tauri expects a fixed port in dev and serves `dist` in production.
export default defineConfig({
  plugins: [solid()],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  build: { target: "es2022", outDir: "dist", emptyOutDir: true },
});
