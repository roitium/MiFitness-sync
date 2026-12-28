import { defineConfig } from "vite";

export default defineConfig({
  root: "frontend",
  publicDir: "public",
  base: "/",
  build: {
    outDir: "../dist",
    emptyOutDir: true,
    assetsDir: "assets",
    cssCodeSplit: false,
    sourcemap: false,
    target: "es2020",
  },
});
