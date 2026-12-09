import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// The development server listens on this machine only.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { host: "127.0.0.1", port: 1420, strictPort: true },
  build: { target: "es2022", chunkSizeWarningLimit: 1500 },
});
