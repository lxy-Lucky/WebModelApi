import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// 开发时把 /admin、/v1 代理到 Rust 数据面，
// 这样前端代码里永远用相对路径，不写死端口。
export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: {
    port: 5173,
    strictPort: true,
    proxy: {
      "/admin": { target: "http://127.0.0.1:5005", changeOrigin: true },
      "/v1": { target: "http://127.0.0.1:5005", changeOrigin: true },
    },
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
  },
});
