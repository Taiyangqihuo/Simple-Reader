<script>
  import { convertFileSrc, invoke } from "@tauri-apps/api/core";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { open } from "@tauri-apps/plugin-dialog";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import katex from "katex";
  import { onMount } from "svelte";

  const MARKDOWN_STYLE = `
    :root { color-scheme: light; }
    body {
      margin: 24px auto;
      max-width: 920px;
      padding: 0 20px 40px;
      color: #1f2937;
      font-family: system-ui, -apple-system, "Segoe UI", sans-serif;
      line-height: 1.65;
    }
    h1, h2, h3 { line-height: 1.3; }
    a { color: #4f46e5; }
    a img { pointer-events: none; }
    blockquote {
      margin: 16px 0;
      padding: 4px 16px;
      border-left: 4px solid #cbd5e1;
      color: #64748b;
    }
    pre {
      position: relative;
      margin: 16px 0;
      padding: 16px 18px;
      border-radius: 10px;
      background: #0f172a;
      color: #e5e7eb;
      overflow-x: auto;
      box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.06);
    }
    pre::before {
      content: "CODE";
      position: absolute;
      top: 6px;
      right: 10px;
      color: #94a3b8;
      font-size: 10px;
      letter-spacing: 0.08em;
    }
    pre code {
      padding: 0;
      border-radius: 0;
      background: transparent;
      color: inherit;
      font-family: "Cascadia Code", "Fira Code", Consolas, "Liberation Mono", monospace;
      font-size: 13.5px;
      line-height: 1.55;
    }
    :not(pre) > code {
      padding: 2px 6px;
      border-radius: 5px;
      background: #eef2ff;
      color: #3730a3;
      font-family: "Cascadia Code", "Fira Code", Consolas, "Liberation Mono", monospace;
      font-size: 0.92em;
    }
    .math-display {
      display: block;
      margin: 16px 0;
      overflow-x: auto;
      text-align: center;
    }
  `;

  /** @param {string} html */
  function renderMarkdownHtml(html) {
    const dom = new DOMParser().parseFromString(html, "text/html");

    dom.querySelectorAll("a").forEach((a) => {
      const href = a.getAttribute("href") ?? "";
      const hasImage = !!a.querySelector("img");
      const text = a.textContent?.trim() ?? "";
      if (hasImage && text === "") {
        a.replaceWith(...Array.from(a.childNodes));
        return;
      }
      if (href && !href.startsWith("#")) {
        a.setAttribute("data-reader-link", href);
        a.setAttribute("target", "_blank");
        a.setAttribute("rel", "noopener noreferrer");
      }
    });

    dom.querySelectorAll(".math-inline, .math-display").forEach((el) => {
      const display = el.classList.contains("math-display");
      const tex = (el.textContent ?? "").replace(
        /(\\begin\{[bpsv]?matrix\}[\s\S]*?\\end\{[bpsv]?matrix\})/g,
        (block) => block.replace(/(?<!\\)\\(?=\s)/g, "\\\\")
      );
      el.innerHTML = katex.renderToString(tex, {
        throwOnError: false,
        displayMode: display,
      });
    });
    return dom.body.innerHTML;
  }

  /**
   * @typedef {{ href: string, mime: string, bytes: number[] }} Resource
   * @typedef {{ html: string, resources: Resource[] }} PageData
   * @typedef {{ total: number, chapters: string[] }} EpubInfo
   * @typedef {'pdf' | 'epub' | 'md'} Kind
   * @typedef {{
   *   id: string, name: string, kind: Kind, path: string,
   *   pdfUrl: string, html: string, urls: string[],
   *   epubTotal: number, epubIndex: number, epubChapters: string[],
   *   pageInput: number, anchor: string,
   *   frame: HTMLIFrameElement | undefined,
   *   pageCache: Map<number, PageData>
   * }} Tab
   */

  let tabs = $state(/** @type {Tab[]} */ ([]));
  let activeId = $state("");
  let drawerOpen = $state(true);
  let errorMessage = $state("");
  let nextId = 1;

  /** @type {Tab | undefined} */
  let activeTab = $derived(tabs.find((tab) => tab.id === activeId));

  /**
   * @param {string} name
   * @param {Kind} kind
   * @param {string} path
   * @returns {Tab}
   */
  function createTab(name, kind, path) {
    return {
      id: `tab-${nextId++}`,
      name,
      kind,
      path,
      pdfUrl: "",
      html: "",
      urls: [],
      epubTotal: 0,
      epubIndex: 0,
      epubChapters: [],
      pageInput: 1,
      anchor: "",
      frame: undefined,
      pageCache: new Map(),
    };
  }

  /** @param {Tab} tab */
  function releaseUrls(tab) {
    for (const url of tab.urls) URL.revokeObjectURL(url);
    tab.urls = [];
  }

  /**
   * @param {string} html
   * @param {Resource[]} resources
   */
  function injectResources(html, resources) {
    /** @type {Map<string, string>} */
    const map = new Map();
    /** @type {string[]} */
    const urls = [];

    for (const r of resources) {
      const url = URL.createObjectURL(
        new Blob([new Uint8Array(r.bytes)], { type: r.mime })
      );
      urls.push(url);
      map.set(r.href, url);
    }

    for (const r of resources) {
      if (!r.mime.includes("css")) continue;
      let css = new TextDecoder().decode(new Uint8Array(r.bytes));
      for (const [href, url] of map) css = css.replaceAll(href, url);
      const url = URL.createObjectURL(new Blob([css], { type: "text/css" }));
      urls.push(url);
      map.set(r.href, url);
    }

    for (const [href, url] of map) html = html.replaceAll(href, url);
    return { html, urls };
  }

  /**
   * @param {Tab} tab
   * @param {PageData} page
   */
  function renderHtml(tab, page) {
    releaseUrls(tab);
    const result = injectResources(page.html, page.resources);
    tab.html = result.html;
    tab.urls = result.urls;
  }

  /** @param {string} path */
  async function openPath(path) {
    errorMessage = "";
    const ext = path.split(".").pop()?.toLowerCase() ?? "";
    /** @type {Kind | undefined} */
    let kind;
    if (ext === "pdf") kind = "pdf";
    else if (ext === "epub") kind = "epub";
    else if (ext === "md" || ext === "markdown") kind = "md";
    if (!kind) return;

    const name = path.split(/[\\/]/).pop() ?? path;
    tabs.push(createTab(name, kind, path));
    const tab = tabs[tabs.length - 1];
    activeId = tab.id;

    try {
      await openTab(tab);
    } catch (error) {
      console.error(error);
      const message = error instanceof Error ? error.message : String(error);
      errorMessage = `无法打开「${name}」：${message}`;
      closeTab(tab.id);
    }
  }

  async function openFile() {
    const path = await open({
      multiple: false,
      filters: [{ name: "支持的格式", extensions: ["pdf", "epub", "md", "markdown"] }],
    });
    if (typeof path !== "string") return;
    await openPath(path);
  }

  onMount(() => {
    const appWindow = getCurrentWindow();
    let shown = false;
    const show = async () => {
      if (shown) return;
      shown = true;
      try {
        await appWindow.show();
        await appWindow.setFocus();
      } catch (error) {
        console.error(error);
      }
    };

    let secondRaf = 0;
    const firstRaf = requestAnimationFrame(() => {
      secondRaf = requestAnimationFrame(show);
    });
    const fallback = setTimeout(show, 500);

    (async () => {
      const files = /** @type {string[]} */ (await invoke("take_initial_files"));
      for (const path of files) openPath(path);
    })().catch((error) => console.error(error));

    return () => {
      cancelAnimationFrame(firstRaf);
      cancelAnimationFrame(secondRaf);
      clearTimeout(fallback);
    };
  });

  /** @param {Tab} tab */
  async function openTab(tab) {
    if (tab.kind === "pdf") {
      await invoke("allow_asset", { path: tab.path });
      tab.pdfUrl = convertFileSrc(tab.path);
      return;
    }

    if (tab.kind === "epub") {
      /** @type {EpubInfo} */
      const info = await invoke("open_epub", { id: tab.id, path: tab.path });
      if (!tabs.some((item) => item.id === tab.id)) return;
      tab.epubTotal = info.total;
      tab.epubChapters = info.chapters;
      await loadPage(tab, 0);
      return;
    }

    /** @type {PageData} */
    const doc = await invoke("open_markdown", { path: tab.path });
    if (!tabs.some((item) => item.id === tab.id)) return;
    renderHtml(tab, {
      html: `<style>${MARKDOWN_STYLE}</style><link rel="stylesheet" href="/katex/katex.min.css">${renderMarkdownHtml(doc.html)}`,
      resources: doc.resources,
    });
  }

  /** @param {string} id */
  function closeTab(id) {
    const index = tabs.findIndex((tab) => tab.id === id);
    if (index < 0) return;

    const tab = tabs[index];
    releaseUrls(tab);
    if (tab.kind === "epub") {
      invoke("close_epub", { id: tab.id }).catch(() => {});
    }

    tabs.splice(index, 1);
    if (activeId === id) {
      activeId = tabs[Math.min(index, tabs.length - 1)]?.id ?? "";
    }
  }

  /**
   * @param {Tab} tab
   * @param {number} index
   */
  async function fetchPage(tab, index) {
    /** @type {PageData | undefined} */
    let page = tab.pageCache.get(index);
    if (!page) {
      page = /** @type {PageData} */ (
        await invoke("get_epub_page", { id: tab.id, index })
      );
      tab.pageCache.set(index, page);
    }
    return page;
  }

  /**
   * @param {Tab} tab
   * @param {number} index
   * @param {string} [anchor]
   */
  async function loadPage(tab, index, anchor = "") {
    if (index < 0 || index >= tab.epubTotal) return;

    const page = await fetchPage(tab, index);
    if (!tabs.some((item) => item.id === tab.id)) return;

    tab.anchor = anchor;
    renderHtml(tab, page);
    tab.epubIndex = index;
    tab.pageInput = index + 1;

    for (const next of [index - 1, index + 1]) {
      if (next >= 0 && next < tab.epubTotal && !tab.pageCache.has(next)) {
        fetchPage(tab, next).catch(() => {});
      }
    }
  }

  /** @param {Tab} tab */
  function goToPage(tab) {
    if (!Number.isInteger(tab.pageInput) || tab.pageInput < 1 || tab.pageInput > tab.epubTotal) {
      tab.pageInput = tab.epubIndex + 1;
      return;
    }
    loadPage(tab, tab.pageInput - 1);
  }

  /**
   * @param {Tab} tab
   * @param {Event} event
   */
  function onPageInput(tab, event) {
    tab.pageInput = Number(/** @type {HTMLInputElement} */ (event.currentTarget).value);
  }

  /**
   * @param {Tab} tab
   * @param {KeyboardEvent} event
   */
  function onPageKey(tab, event) {
    if (event.key === "Enter") {
      event.preventDefault();
      goToPage(tab);
    }
  }

  /** @param {Tab} tab */
  function onFrameLoad(tab) {
    const doc = tab.frame?.contentDocument;
    if (!doc) return;

    if (tab.kind === "md") {
      doc.addEventListener("click", onMarkdownClick);
      return;
    }

    doc.addEventListener("click", (event) => onFrameClick(event, doc, tab));

    if (tab.anchor) {
      doc.getElementById(tab.anchor)?.scrollIntoView();
      tab.anchor = "";
    }
  }

  /** @param {MouseEvent} event */
  async function onMarkdownClick(event) {
    const target = event.target;
    if (!target || /** @type {Node} */ (target).nodeType !== 1) return;

    const link = /** @type {Element} */ (target).closest("a[data-reader-link]");
    if (!link) return;

    event.preventDefault();
    const href = link.getAttribute("data-reader-link");
    if (!href) return;

    try {
      await openUrl(href);
    } catch (error) {
      console.error(error);
    }
  }

  /**
   * @param {MouseEvent} event
   * @param {Document} doc
   * @param {Tab} tab
   */
  async function onFrameClick(event, doc, tab) {
    const target = event.target;
    if (!target || /** @type {Node} */ (target).nodeType !== 1) return;

    const link = /** @type {Element} */ (target).closest("a");
    if (!link) return;

    const href = link.getAttribute("href");
    if (!href) return;

    if (/^(https?:|mailto:)/i.test(href)) {
      event.preventDefault();
      try {
        await openUrl(href);
      } catch (error) {
        console.error(error);
      }
      return;
    }

    if (/^(data:|javascript:)/i.test(href)) {
      event.preventDefault();
      return;
    }

    event.preventDefault();

    if (href.startsWith("#")) {
      doc.getElementById(href.slice(1))?.scrollIntoView();
      return;
    }

    /** @type {{ index: number, anchor: string | null } | null} */
    const linkTarget = await invoke("resolve_epub_link", {
      id: tab.id,
      href,
      from: tab.epubIndex,
    });
    if (!linkTarget) return;

    if (linkTarget.index === tab.epubIndex) {
      if (linkTarget.anchor) doc.getElementById(linkTarget.anchor)?.scrollIntoView();
      return;
    }

    await loadPage(tab, linkTarget.index, linkTarget.anchor ?? "");
  }
</script>

<div class="app">
  <header class="topbar">
    <button class="open-btn" onclick={openFile}>
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <path d="m6 14 1.45-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.55 6a2 2 0 0 1-1.94 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.93a2 2 0 0 1 1.66.9l.82 1.2a2 2 0 0 0 1.66.9H18a2 2 0 0 1 2 2v2"></path>
      </svg>
      打开文件
    </button>

    <div class="tabs">
      {#each tabs as tab (tab.id)}
        <div class="tab" class:active={tab.id === activeId}>
          <button class="tab-main" title={tab.path} onclick={() => (activeId = tab.id)}>
            {tab.name}
          </button>
          <button class="tab-close" title="关闭" onclick={() => closeTab(tab.id)}>×</button>
        </div>
      {/each}
    </div>
  </header>

  {#if errorMessage}
    <div class="error-banner" role="alert">
      <span>{errorMessage}</span>
      <button class="error-close" aria-label="关闭错误提示" onclick={() => (errorMessage = "")}>×</button>
    </div>
  {/if}

  {#if activeTab?.kind === "epub"}
    {@const epubTab = activeTab}
    {#if epubTab.epubTotal > 0}
      <div class="pager">
        <button class="icon-btn" title="目录" onclick={() => (drawerOpen = !drawerOpen)}>☰</button>
        <button onclick={() => loadPage(epubTab, epubTab.epubIndex - 1)} disabled={epubTab.epubIndex === 0}>上一页</button>
        <div class="page-box">
          <input
            class="page-input"
            type="number"
            min="1"
            max={epubTab.epubTotal}
            value={epubTab.pageInput}
            oninput={(event) => onPageInput(epubTab, event)}
            onkeydown={(event) => onPageKey(epubTab, event)}
          />
          <span>/ {epubTab.epubTotal}</span>
        </div>
        <button onclick={() => loadPage(epubTab, epubTab.epubIndex + 1)} disabled={epubTab.epubIndex === epubTab.epubTotal - 1}>下一页</button>
      </div>
    {/if}
  {/if}

  <div class="content">
    {#if activeTab?.kind === "epub" && activeTab.epubTotal > 0}
      {@const epubTab = activeTab}
      <aside class="drawer" class:closed={!drawerOpen}>
        <div class="drawer-inner">
          {#each epubTab.epubChapters as title, i}
            <button
              class="chapter"
              class:active={i === epubTab.epubIndex}
              title={title}
              onclick={() => loadPage(epubTab, i)}
            >
              {title}
            </button>
          {/each}
        </div>
      </aside>
    {/if}

    <main>
      {#each tabs as tab (tab.id)}
        <div class="viewer-layer" class:active={tab.id === activeId}>
          {#if tab.kind === "pdf" && tab.pdfUrl}
            <embed src={tab.pdfUrl} type="application/pdf" class="viewer" />
          {:else if tab.kind === "epub" && tab.html}
            <iframe
              bind:this={tab.frame}
              onload={() => onFrameLoad(tab)}
              srcdoc={tab.html}
              title={tab.name}
              class="viewer"
            ></iframe>
          {:else if tab.kind === "md" && tab.html}
            <iframe
              bind:this={tab.frame}
              onload={() => onFrameLoad(tab)}
              srcdoc={tab.html}
              title={tab.name}
              class="viewer"
            ></iframe>
          {/if}
        </div>
      {/each}
    </main>
  </div>
</div>

<style>
  :global(html),
  :global(body) {
    margin: 0;
    height: 100%;
    overflow: hidden;
  }

  :global(body) {
    font-family: system-ui, -apple-system, "Segoe UI", sans-serif;
    color: #1c1917;
    background: #f5f5f4;
  }

  :global(*) {
    box-sizing: border-box;
  }

  .app {
    display: flex;
    flex-direction: column;
    height: 100vh;
  }

  .topbar {
    height: 48px;
    flex: none;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 10px;
    background: #ffffff;
    border-bottom: 1px solid #e7e5e4;
  }

  .error-banner {
    flex: none;
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 12px;
    background: #fef2f2;
    border-bottom: 1px solid #fecaca;
    color: #991b1b;
    font-size: 13px;
    line-height: 1.5;
    word-break: break-word;
  }

  .error-close {
    flex: none;
    padding: 0 2px;
    border: 0;
    background: transparent;
    color: inherit;
    font-size: 16px;
    line-height: 1;
    cursor: pointer;
  }

  .open-btn {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 7px 12px;
    border: 0;
    border-radius: 7px;
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: 14px;
    cursor: pointer;
  }

  .open-btn:hover {
    background: #f5f5f4;
  }

  .tabs {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 6px;
    overflow-x: auto;
  }

  .tab {
    flex: none;
    display: flex;
    align-items: center;
    max-width: 220px;
    height: 32px;
    border-radius: 7px;
    border: 1px solid transparent;
    background: transparent;
  }

  .tab.active {
    background: #eef2ff;
    border-color: #c7d2fe;
  }

  .tab-main {
    max-width: 170px;
    padding: 5px 8px;
    border: 0;
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: 13px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    cursor: pointer;
  }

  .tab.active .tab-main {
    color: #3730a3;
  }

  .tab-close {
    padding: 2px 7px;
    margin-right: 3px;
    border: 0;
    border-radius: 5px;
    background: transparent;
    color: #78716c;
    font-size: 15px;
    line-height: 1;
    cursor: pointer;
  }

  .tab-close:hover {
    background: #e0e7ff;
    color: #3730a3;
  }

  .pager {
    height: 44px;
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 12px;
    background: #fafaf9;
    border-bottom: 1px solid #e7e5e4;
  }

  .pager button {
    padding: 5px 12px;
    border: 1px solid #d6d3d1;
    border-radius: 7px;
    background: #ffffff;
    color: inherit;
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .pager button:hover:not(:disabled) {
    background: #f5f5f4;
  }

  .pager button:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .pager .icon-btn {
    width: 30px;
    padding: 5px 0;
    font-size: 15px;
  }

  .page-box {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    color: #57534e;
  }

  .page-input {
    width: 54px;
    padding: 5px 6px;
    border: 1px solid #d6d3d1;
    border-radius: 7px;
    background: #ffffff;
    font: inherit;
    font-size: 13px;
    text-align: center;
  }

  .page-input:focus {
    outline: 2px solid #6366f1;
    outline-offset: 1px;
  }

  .content {
    flex: 1;
    display: flex;
    min-height: 0;
  }

  .drawer {
    width: 244px;
    flex: none;
    overflow: hidden;
    background: #ffffff;
    transition: width 0.18s ease;
  }

  .drawer.closed {
    width: 0;
  }

  .drawer-inner {
    width: 244px;
    height: 100%;
    overflow-y: auto;
    padding: 8px;
    border-right: 1px solid #e7e5e4;
  }

  .chapter {
    display: block;
    width: 100%;
    padding: 8px 10px;
    border: 0;
    border-radius: 7px;
    background: transparent;
    color: #44403c;
    font: inherit;
    font-size: 13px;
    text-align: left;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    cursor: pointer;
  }

  .chapter:hover {
    background: #f5f5f4;
  }

  .chapter.active {
    background: #eef2ff;
    color: #3730a3;
    font-weight: 600;
  }

  main {
    flex: 1;
    min-width: 0;
    min-height: 0;
    position: relative;
  }

  .viewer-layer {
    position: absolute;
    inset: 0;
    visibility: hidden;
    pointer-events: none;
  }

  .viewer-layer.active {
    visibility: visible;
    pointer-events: auto;
  }

  .viewer {
    display: block;
    width: 100%;
    height: 100%;
    border: 0;
  }
</style>
