import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import fs from "node:fs";
import path from "node:path";

/** Serves & bundles jassub (libass WASM + WebWorker + default font) cleanly at `/jassub/*`. */
function jassubAssetsPlugin(): Plugin {
  const srcDir = path.resolve(__dirname, "node_modules/jassub/dist");

  return {
    name: "prism-jassub-assets",
    configureServer(server) {
      server.middlewares.use("/jassub", (req, res, next) => {
        const cleanUrl = (req.url ?? "/").split("?")[0];
        const filePath = path.join(srcDir, cleanUrl);
        if (!filePath.startsWith(srcDir) || !fs.existsSync(filePath) || fs.statSync(filePath).isDirectory()) {
          return next();
        }
        if (filePath.endsWith(".wasm")) res.setHeader("Content-Type", "application/wasm");
        else if (filePath.endsWith(".js")) res.setHeader("Content-Type", "application/javascript");
        else if (filePath.endsWith(".woff2")) res.setHeader("Content-Type", "font/woff2");
        fs.createReadStream(filePath).pipe(res);
      });
    },
    closeBundle() {
      const outDir = path.resolve(__dirname, "dist/jassub");
      if (fs.existsSync(srcDir)) {
        fs.cpSync(srcDir, outDir, { recursive: true });
      }
    },
  };
}

export default defineConfig({
  plugins: [react(), tailwindcss(), jassubAssetsPlugin()],
  worker: {
    format: "es",
  },
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },
  server: {
    port: 5173,
    proxy: {
      "/api": {
        target: "http://127.0.0.1:8096",
        changeOrigin: true,
      },
    },
  },
});
