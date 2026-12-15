import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// https://v2.tauri.app/start/frontend/vite/
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  // Dev server only on the IPv4 loopback, on the exact port of tauri.conf.json's devUrl
  // (http://127.0.0.1:1420: "localhost" may resolve to ::1 first, where nothing listens).
  // strictPort: fail instead of silently moving to another port the app would not load.
  server: {
    host: "127.0.0.1",
    port: 1420,
    strictPort: true,
    // The backend's sources and build output are not part of the web app.
    watch: { ignored: ["**/src-tauri/**", "**/.cache/**"] },
  },
  envPrefix: ["VITE_", "TAURI_ENV_*"],
  build: {
    target: "es2021",
    sourcemap: false,
    // No inline scripts: keeps the CSP strict (script-src 'self').
    assetsInlineLimit: 0,
  },
  test: { environment: "node", globals: true },
});
