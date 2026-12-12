<script>
  import { convertFileSrc, invoke } from "@tauri-apps/api/core";
  import { open } from "@tauri-apps/plugin-dialog";

  /**
   * @typedef {{ href: string, mime: string, bytes: number[] }} Resource
   * @typedef {{ html: string, resources: Resource[] }} PageData
   * @typedef {{ total: number, chapters: string[] }} EpubInfo
   */

  let pdfUrl = $state("");
  let epubHtml = $state("");
  let epubTotal = $state(0);
  let epubIndex = $state(0);
  let epubChapters = $state(/** @type {string[]} */ ([]));
  let mdHtml = $state("");
  let mdLoaded = $state(false);
  let drawerOpen = $state(true);
  let pageInput = $state(1);

  /** @type {HTMLIFrameElement | undefined} */
  let epubFrame = $state();

  /** @type {string[]} */
  let resourceUrls = [];

  /** @type {Map<number, PageData>} */
  let pageCache = new Map();

  let pendingAnchor = "";

  function revokeResources() {
    for (const url of resourceUrls) URL.revokeObjectURL(url);
    resourceUrls = [];
  }

  /**
   * @param {string} html
   * @param {Resource[]} resources
   */
  function injectResources(html, resources) {
    /** @type {Map<string, string>} */
    const urls = new Map();
    for (const r of resources) {
      const url = URL.createObjectURL(
        new Blob([new Uint8Array(r.bytes)], { type: r.mime })
      );
      resourceUrls.push(url);
      urls.set(r.href, url);
    }

    for (const r of resources) {
      if (!r.mime.includes("css")) continue;
      let css = new TextDecoder().decode(new Uint8Array(r.bytes));
      for (const [href, url] of urls) css = css.replaceAll(href, url);
      const url = URL.createObjectURL(new Blob([css], { type: "text/css" }));
      resourceUrls.push(url);
      urls.set(r.href, url);
    }

    for (const [href, url] of urls) html = html.replaceAll(href, url);
    return html;
  }

  function resetView() {
    revokeResources();
    pageCache.clear();
    if (pdfUrl.startsWith("blob:")) URL.revokeObjectURL(pdfUrl);
    pdfUrl = "";
    epubHtml = "";
    epubTotal = 0;
    epubChapters = [];
    mdHtml = "";
    mdLoaded = false;
    pendingAnchor = "";
  }

  async function openFile() {
    const path = await open({
      multiple: false,
      filters: [{ name: "支持的格式", extensions: ["pdf", "epub", "md", "markdown"] }],
    });
    if (typeof path !== "string") return;

    const ext = path.split(".").pop()?.toLowerCase() ?? "";
    if (ext === "pdf") await openPdf(path);
    else if (ext === "epub") await openEpub(path);
    else if (ext === "md" || ext === "markdown") await openMarkdown(path);
  }

  /** @param {string} path */
  async function openPdf(path) {
    resetView();
    await invoke("allow_asset", { path });
    pdfUrl = convertFileSrc(path);
  }

  /** @param {string} path */
  async function openEpub(path) {
    resetView();
    /** @type {EpubInfo} */
    const info = await invoke("open_epub", { path });
    epubTotal = info.total;
    epubChapters = info.chapters;
    pageInput = 1;
    drawerOpen = true;
    await loadPage(0);
  }

  /** @param {string} path */
  async function openMarkdown(path) {
    resetView();
    /** @type {PageData} */
    const doc = await invoke("open_markdown", { path });
    mdHtml = injectResources(doc.html, doc.resources);
    mdLoaded = true;
  }

  /** @param {number} index */
  async function fetchPage(index) {
    /** @type {PageData | undefined} */
    let page = pageCache.get(index);
    if (!page) {
      page = /** @type {PageData} */ (await invoke("get_epub_page", { index }));
      pageCache.set(index, page);
    }
    return page;
  }

  /**
   * @param {number} index
   * @param {string} [anchor]
   */
  async function loadPage(index, anchor = "") {
    if (index < 0 || index >= epubTotal) return;

    const page = await fetchPage(index);
    revokeResources();
    pendingAnchor = anchor;
    epubHtml = injectResources(page.html, page.resources);
    epubIndex = index;
    pageInput = index + 1;

    for (const next of [index - 1, index + 1]) {
      if (next >= 0 && next < epubTotal && !pageCache.has(next)) {
        fetchPage(next).catch(() => {});
      }
    }
  }

  function goToPage() {
    if (!Number.isInteger(pageInput) || pageInput < 1 || pageInput > epubTotal) {
      pageInput = epubIndex + 1;
      return;
    }
    loadPage(pageInput - 1);
  }

  /** @param {KeyboardEvent} event */
  function onPageKey(event) {
    if (event.key === "Enter") {
      event.preventDefault();
      goToPage();
    }
  }

  function onFrameLoad() {
    const doc = epubFrame?.contentDocument;
    if (!doc) return;

    doc.addEventListener("click", (event) => onFrameClick(event, doc));

    if (pendingAnchor) {
      doc.getElementById(pendingAnchor)?.scrollIntoView();
      pendingAnchor = "";
    }
  }

  /**
   * @param {MouseEvent} event
   * @param {Document} doc
   */
  async function onFrameClick(event, doc) {
    const target = event.target;
    if (!target || /** @type {Node} */ (target).nodeType !== 1) return;

    const link = /** @type {Element} */ (target).closest("a");
    if (!link) return;

    const href = link.getAttribute("href");
    if (!href || /^(https?:|mailto:|data:|javascript:)/i.test(href)) return;
    event.preventDefault();

    if (href.startsWith("#")) {
      doc.getElementById(href.slice(1))?.scrollIntoView();
      return;
    }

    /** @type {{ index: number, anchor: string | null } | null} */
    const linkTarget = await invoke("resolve_epub_link", { href, from: epubIndex });
    if (!linkTarget) return;

    if (linkTarget.index === epubIndex) {
      if (linkTarget.anchor) doc.getElementById(linkTarget.anchor)?.scrollIntoView();
      return;
    }

    await loadPage(linkTarget.index, linkTarget.anchor ?? "");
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
  </header>

  {#if epubTotal > 0}
    <div class="pager">
      <button class="icon-btn" title="目录" onclick={() => (drawerOpen = !drawerOpen)}>☰</button>
      <button onclick={() => loadPage(epubIndex - 1)} disabled={epubIndex === 0}>上一页</button>
      <div class="page-box">
        <input
          class="page-input"
          type="number"
          min="1"
          max={epubTotal}
          bind:value={pageInput}
          onkeydown={onPageKey}
        />
        <span>/ {epubTotal}</span>
      </div>
      <button onclick={() => loadPage(epubIndex + 1)} disabled={epubIndex === epubTotal - 1}>下一页</button>
    </div>
  {/if}

  <div class="content">
    {#if epubTotal > 0}
      <aside class="drawer" class:closed={!drawerOpen}>
        <div class="drawer-inner">
          {#each epubChapters as title, i}
            <button
              class="chapter"
              class:active={i === epubIndex}
              title={title}
              onclick={() => loadPage(i)}
            >
              {title}
            </button>
          {/each}
        </div>
      </aside>
    {/if}

    <main>
      {#if pdfUrl}
        <embed src={pdfUrl} type="application/pdf" class="viewer" />
      {:else if epubTotal > 0}
        <iframe
          bind:this={epubFrame}
          onload={onFrameLoad}
          srcdoc={epubHtml}
          title="EPUB"
          class="viewer"
        ></iframe>
      {:else if mdLoaded}
        <iframe srcdoc={mdHtml} title="Markdown" class="viewer"></iframe>
      {/if}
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
    padding: 0 10px;
    background: #ffffff;
    border-bottom: 1px solid #e7e5e4;
  }

  .open-btn {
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
  }

  .viewer {
    display: block;
    width: 100%;
    height: 100%;
    border: 0;
  }
</style>
