import { resolve } from "node:path";
import { readFile } from "node:fs/promises";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

function localOcrData(): Plugin {
  const languages = new Map(["eng", "chi_sim"].map((code) => [
    `${code}.traineddata.gz`,
    resolve(__dirname, "node_modules", "@tesseract.js-data", code, "4.0.0_best_int", `${code}.traineddata.gz`),
  ]));
  return {
    name: "local-ocr-data",
    configureServer(server) {
      server.middlewares.use("/ocr", (req, res, next) => {
        const file = languages.get(req.url?.slice(1) ?? "");
        if (!file) return next();
        void readFile(file).then((data) => {
          res.setHeader("Content-Type", "application/octet-stream");
          res.end(data);
        }, next);
      });
    },
    async generateBundle() {
      for (const [name, file] of languages) {
        this.emitFile({ type: "asset", fileName: `ocr/${name}`, source: await readFile(file) });
      }
    },
  };
}

export default defineConfig({
  plugins: [react(), tailwindcss(), localOcrData()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
  build: {
    rollupOptions: {
      input: {
        settings: resolve(__dirname, "settings.html"),
        screenshot: resolve(__dirname, "screenshot.html"),
      },
    },
  },
});
