// Llamble news on llamble.com: what Llamble staff publish in Staffbench, read from the store.
// Markdown is turned into a few safe tags after every character of the text is escaped.
(() => {
  const STORE = "https://store.llamble.com";
  const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
  const inline = (s) =>
    esc(s)
      .replace(/`([^`]+)`/g, "<code>$1</code>")
      .replace(/\*\*([^*]+)\*\*/g, "<b>$1</b>")
      .replace(/(^|[^*])\*([^*]+)\*/g, "$1<i>$2</i>")
      .replace(/\[([^\]]+)\]\((https:\/\/[^\s)]+)\)/g, '<a href="$2" rel="noopener">$1</a>');
  const md = (text) => {
    const out = [];
    let list = null;
    const flush = () => {
      if (list) out.push("<ul>" + list.map((l) => "<li>" + inline(l) + "</li>").join("") + "</ul>");
      list = null;
    };
    for (const block of String(text || "").replace(/\r/g, "").split(/\n{2,}/)) {
      for (const line of block.split("\n")) {
        const h = line.match(/^(#{1,3})\s+(.*)/);
        const li = line.match(/^\s*[-*]\s+(.*)/);
        if (li) {
          (list = list || []).push(li[1]);
          continue;
        }
        flush();
        if (h) out.push(`<h${h[1].length + 2}>${inline(h[2])}</h${h[1].length + 2}>`);
        else if (line.trim()) out.push("<p>" + inline(line) + "</p>");
      }
      flush();
    }
    return out.join("");
  };
  const day = (unix) => new Date(unix * 1000).toLocaleDateString(undefined, { year: "numeric", month: "long", day: "numeric" });
  const card = (p, full) => {
    const tags = (p.important ? '<span class="news-tag imp">Important</span>' : "") + (p.pinned ? '<span class="news-tag">Pinned</span>' : "");
    const upd = p.update_to ? `<p class="news-upd">Update your Llamble to ${esc(p.update_to)} or newer.</p>` : "";
    const body = full ? md(p.body) : "<p>" + esc(String(p.body || "").replace(/^\s*[-*]\s+/gm, "").replace(/[#*_`>\[\]]/g, "").replace(/\s*\n+\s*/g, " · ").slice(0, 200)) + (String(p.body || "").length > 200 ? "…" : "") + "</p>";
    const img = p.image && /^https:\/\//.test(p.image) ? `<img src="${esc(p.image)}" alt="" loading="lazy" />` : "";
    const title = full ? esc(p.title) : `<a href="news.html#${encodeURIComponent(p.id)}">${esc(p.title)}</a>`;
    return `<article class="news-post${p.important ? " important" : ""}" id="${esc(p.id)}">${img}<div class="news-meta">${tags}<span>${day(p.publish_at)}</span></div><h3>${title}</h3>${upd}${body}</article>`;
  };
  async function show(el) {
    const full = el.dataset.full === "1";
    const limit = Number(el.dataset.limit || 20);
    try {
      const r = await fetch(`${STORE}/api/news?limit=${limit}`, { credentials: "omit" });
      if (!r.ok) throw new Error(String(r.status));
      const items = (await r.json()).items || [];
      if (!items.length) {
        el.innerHTML = '<p class="muted">No news yet.</p>';
        return;
      }
      el.innerHTML = items.map((p) => card(p, full)).join("");
      if (full && location.hash) document.getElementById(decodeURIComponent(location.hash.slice(1)))?.scrollIntoView();
    } catch {
      el.innerHTML = '<p class="muted">The news couldn\'t be loaded right now.</p>';
    }
  }
  document.querySelectorAll("[data-llamble-news]").forEach(show);
})();
