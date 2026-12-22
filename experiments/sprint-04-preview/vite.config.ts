import { fileURLToPath } from "node:url";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  root: fileURLToPath(new URL(".", import.meta.url)),
  base: "./",
  plugins: [react(), tailwindcss()],
  server: { host: "127.0.0.1", port: 4174, strictPort: true },
  build: { outDir: fileURLToPath(new URL("../../target/sprint-04-preview", import.meta.url)) },
});
