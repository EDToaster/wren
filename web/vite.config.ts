import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// Relative base so the static build can be served from any sub-path
// (GitHub Pages, a file share, or `vite preview`).
export default defineConfig({
  base: "./",
  plugins: [react()],
  build: {
    target: "es2022",
    sourcemap: true,
  },
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
  },
});
