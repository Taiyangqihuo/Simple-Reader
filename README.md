# Simple Reader

一个基于 Tauri 的最简阅读器，用 Rust 做解析、前端做展示，可直接在应用窗口内阅读 PDF、Markdown 和 EPUB。

## 支持格式

- PDF：直接调用 WebView2 内置 PDF 查看器显示
- Markdown：使用 `pulldown-cmark` 解析渲染，支持本地图片
- EPUB：使用 `rbook` 解析，按章节加载，支持目录跳转，图片/CSS/字体按需以 Blob 注入

## 技术栈

Tauri 2 · SvelteKit · Svelte 5 · Rust

## 运行

```bash
npm install
npm run tauri dev
```
