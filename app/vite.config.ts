import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// 文件：app/vite.config.ts
// 职责：前端构建配置（Vite）。属于 app 前端的构建入口，被 npm run build / dev 读取。
// 输入：无运行时输入；输出：Vite 配置对象。当前只启用 React 插件，负责 JSX/TSX
// 转换与开发期热更新，没有自定义代理、别名或打包策略。

// https://vite.dev/config/
export default defineConfig({
  plugins: [react()],
})
