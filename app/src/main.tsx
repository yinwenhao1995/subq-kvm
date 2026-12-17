import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './index.css'
import App from './App.tsx'

// 文件：app/src/main.tsx
// 职责：React 前端入口。挂载根组件 App 到 index.html 中的 #root 节点。
// 副作用：导入全局样式 index.css；StrictMode 在开发模式下让组件渲染两次以
// 暴露副作用问题。非空断言（!）依赖 index.html 一定存在 #root，否则这里会抛错。

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
