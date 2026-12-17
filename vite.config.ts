import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: true,
    cors: false,
    fs: { allow: ["index.html", "src", "node_modules"] },
    watch: { ignored: ["**/src-tauri/**", "**/target/**"] },
    headers: {
      // React Refresh injects an inline preamble and Vite injects development CSS.
      "Content-Security-Policy": [
        "default-src 'none'",
        "script-src 'self' 'unsafe-inline'",
        "style-src 'self' 'unsafe-inline'",
        "connect-src 'self' ws://127.0.0.1:5173",
        "base-uri 'none'",
        "form-action 'none'",
        "frame-ancestors 'none'",
      ].join("; "),
    },
  },
});
