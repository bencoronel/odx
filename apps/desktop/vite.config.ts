import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  build: { rollupOptions: { output: { manualChunks: (id: string) => {
    if (!id.includes("node_modules")) return;
    if (/node_modules\/(react|react-dom|scheduler)\//.test(id)) return "react";
    if (id.includes("@tauri-apps")) return "tauri";
    if (/node_modules\/(i18next|react-i18next)\//.test(id)) return "i18n";
  } } } },
  server: { strictPort: true },
  test: { environment: "jsdom", include: ["src/**/*.test.tsx", "src/**/*.test.ts"], setupFiles: ["src/test-setup.ts"] },
});
