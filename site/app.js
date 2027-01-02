(() => {
  "use strict";

  const OWNER = "Twinion16";
  const REPO = "pastepigeon";
  const RELEASES_URL = `https://github.com/${OWNER}/${REPO}/releases`;
  const API_URL = `https://api.github.com/repos/${OWNER}/${REPO}/releases?per_page=10`;

  const byId = (id) => document.getElementById(id);

  function safeHttpsUrl(url) {
    if (typeof url !== "string") return null;
    try {
      const parsed = new URL(url);
      return parsed.protocol === "https:" ? parsed.href : null;
    } catch {
      return null;
    }
  }

  function formatSize(bytes) {
    if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes <= 0) return "";
    const mib = bytes / (1024 * 1024);
    if (mib >= 1) return `${mib.toFixed(1)} MiB`;
    const kib = Math.max(1, Math.round(bytes / 1024));
    return `${kib} KiB`;
  }

  function formatDate(iso) {
    if (typeof iso !== "string" || !iso) return "";
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return "";
    return date.toLocaleDateString(undefined, {
      year: "numeric",
      month: "short",
      day: "numeric",
    });
  }

  function pickAsset(assets, patterns) {
    for (const pattern of patterns) {
      const match = assets.find((item) => item && typeof item.name === "string" && pattern.test(item.name));
      if (match) return match;
    }
    return null;
  }

  function setStatusMessage(container, prefix, linkText, linkUrl, suffix) {
    if (!container) return;
    container.textContent = "";
    if (prefix) container.appendChild(document.createTextNode(prefix));
    if (linkText && linkUrl) {
      const a = document.createElement("a");
      a.href = linkUrl;
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      a.textContent = linkText;
      container.appendChild(a);
    }
    if (suffix) container.appendChild(document.createTextNode(suffix));
  }

  function applyAssetLink(anchorId, asset, fallbackUrl, metaId, nameId) {
    const anchor = byId(anchorId);
    const url = asset ? safeHttpsUrl(asset.browser_download_url) : null;
    if (anchor) {
      anchor.href = url || fallbackUrl;
      if (!url) {
        anchor.target = "_blank";
        anchor.rel = "noopener noreferrer";
      }
    }
    if (nameId && asset && asset.name) {
      const nameEl = byId(nameId);
      if (nameEl) nameEl.textContent = asset.name;
    }
    if (metaId && asset) {
      const metaEl = byId(metaId);
      const size = formatSize(asset.size);
      if (metaEl && size) {
        metaEl.textContent = metaId.endsWith("-meta") ? `${asset.name} · ${size}` : size;
      }
    }
  }

  async function loadLatestRelease() {
    const releaseNote = byId("release-note");
    const downloadMeta = byId("download-meta");
    const primaryBtn = byId("download-primary");
    const primaryLabel = byId("download-primary-label");
    const stickyLabel = byId("sticky-version-label");
    const allBtn = byId("download-all");

    const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
    const timer = controller ? window.setTimeout(() => controller.abort(), 8000) : null;

    try {
      const res = await fetch(API_URL, {
        headers: { Accept: "application/vnd.github+json" },
        signal: controller ? controller.signal : undefined,
      });

      if (res.status === 403 || res.status === 429) {
        throw new Error("rate_limit");
      }
      if (!res.ok) {
        throw new Error(`http_${res.status}`);
      }

      const releases = await res.json();
      const release = Array.isArray(releases) ? releases.find((r) => r && !r.draft) : null;
      if (!release) {
        throw new Error("no_release");
      }

      const assets = Array.isArray(release.assets) ? release.assets : [];
      const setupAsset = pickAsset(assets, [
        /^PastePigeon-Windows-x64-setup\.exe$/i,
        /^PastePigeon-.*-setup\.exe$/i,
        /^PastePigeon.*setup.*\.exe$/i,
      ]);
      const portableAsset = pickAsset(assets, [
        /^PastePigeon-Windows-x64-portable\.exe$/i,
        /^PastePigeon-.*-portable\.exe$/i,
        /^PastePigeon.*portable.*\.exe$/i,
      ]);
      const cliWinAsset = pickAsset(assets, [
        /^pigeon-cli-Windows-x64\.exe$/i,
        /^pigeon-cli-windows.*\.exe$/i,
        /^pigeon.*windows.*\.exe$/i,
      ]);
      const cliLinuxAsset = pickAsset(assets, [
        /^pigeon-cli-linux-x64$/i,
        /^pigeon-cli-linux.*$/i,
        /^pigeon.*linux.*$/i,
      ]);
      const checksumAsset = pickAsset(assets, [/^SHA256SUMS\.txt$/i, /sha256/i]);

      const releasePage = safeHttpsUrl(release.html_url) || RELEASES_URL;
      const version = release.tag_name || release.name || "latest";
      const published = formatDate(release.published_at);
      const kindLabel = release.prerelease ? " (pre-release)" : "";

      const primaryAsset = setupAsset || portableAsset;
      const primaryHref = (primaryAsset && safeHttpsUrl(primaryAsset.browser_download_url)) || releasePage;
      if (primaryBtn) primaryBtn.href = primaryHref;
      if (primaryLabel) {
        primaryLabel.textContent = primaryAsset ? `Download ${version}` : `Get ${version} on GitHub`;
      }
      if (stickyLabel) {
        stickyLabel.textContent = `${version}${kindLabel}`;
      }
      if (allBtn) {
        allBtn.href = RELEASES_URL;
      }

      applyAssetLink("download-setup", setupAsset, releasePage, "dl-setup-size", "dl-setup-name");
      applyAssetLink("download-portable", portableAsset, releasePage, "dl-portable-size", "dl-portable-name");
      applyAssetLink("download-cli-win", cliWinAsset, releasePage, "dl-cli-win-meta", null);
      applyAssetLink("download-cli-linux", cliLinuxAsset, releasePage, "dl-cli-linux-meta", null);
      applyAssetLink("download-checksums", checksumAsset, releasePage, "dl-sums-size", "dl-sums-name");

      const firstCliSize = [cliWinAsset, cliLinuxAsset]
        .map((a) => (a ? formatSize(a.size) : ""))
        .filter(Boolean)
        .join(" / ");
      const cliSizeEl = byId("dl-cli-size");
      if (cliSizeEl && firstCliSize) cliSizeEl.textContent = firstCliSize;

      const copySetupBtn = document.querySelector(".copy-cmd[data-copy*='certutil']");
      if (copySetupBtn && setupAsset && setupAsset.name) {
        copySetupBtn.setAttribute("data-copy", `certutil -hashfile ${setupAsset.name} SHA256`);
      }

      const dateBit = published ? ` · Published ${published}` : "";
      if (releaseNote) {
        releaseNote.textContent = "";
        const strong = document.createElement("strong");
        strong.textContent = version;
        releaseNote.appendChild(document.createTextNode("Latest: "));
        releaseNote.appendChild(strong);
        releaseNote.appendChild(document.createTextNode(`${kindLabel}${dateBit} · `));
        const notesLink = document.createElement("a");
        notesLink.href = releasePage;
        notesLink.target = "_blank";
        notesLink.rel = "noopener noreferrer";
        notesLink.textContent = "Release notes";
        releaseNote.appendChild(notesLink);
        releaseNote.appendChild(document.createTextNode(" · "));
        const allLink = document.createElement("a");
        allLink.href = RELEASES_URL;
        allLink.target = "_blank";
        allLink.rel = "noopener noreferrer";
        allLink.textContent = "All releases";
        releaseNote.appendChild(allLink);
      }

      if (downloadMeta) {
        setStatusMessage(
          downloadMeta,
          `Release ${version}${kindLabel}${dateBit} · Unsigned pre-release binaries · `,
          "Release notes",
          releasePage,
          ""
        );
      }
    } catch (err) {
      const isRateLimit = err && err.message === "rate_limit";
      const fallbackMsg = isRateLimit
        ? "GitHub API rate limit reached — download directly from "
        : "Download the latest builds directly from ";

      if (primaryBtn) {
        primaryBtn.href = RELEASES_URL;
        primaryBtn.target = "_blank";
        primaryBtn.rel = "noopener noreferrer";
      }
      if (releaseNote) {
        setStatusMessage(releaseNote, fallbackMsg, "GitHub Releases", RELEASES_URL, ".");
      }
      if (downloadMeta) {
        setStatusMessage(
          downloadMeta,
          isRateLimit
            ? "GitHub API rate-limited this IP — links below open "
            : "Live asset lookup unavailable — links below open ",
          "GitHub Releases",
          RELEASES_URL,
          "."
        );
      }
    } finally {
      if (timer) window.clearTimeout(timer);
    }
  }

  function initMobileNav() {
    const toggle = byId("nav-toggle");
    const menu = byId("mobile-nav");
    if (!toggle || !menu) return;

    function setOpen(open) {
      toggle.setAttribute("aria-expanded", String(open));
      menu.hidden = !open;
    }

    toggle.addEventListener("click", () => {
      const isOpen = toggle.getAttribute("aria-expanded") === "true";
      setOpen(!isOpen);
    });

    menu.addEventListener("click", (event) => {
      if (event.target && event.target.closest("a")) {
        setOpen(false);
      }
    });

    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && !menu.hidden) {
        setOpen(false);
        toggle.focus();
      }
    });

    window.addEventListener("resize", () => {
      if (window.innerWidth > 820 && !menu.hidden) {
        setOpen(false);
      }
    });
  }

  function initDiagramTabs() {
    const tabs = Array.from(document.querySelectorAll(".mode-tab[role='tab']"));
    const panels = Array.from(document.querySelectorAll(".diagram-panel[role='tabpanel']"));
    if (!tabs.length || !panels.length) return;

    function selectTab(nextTab, moveFocus) {
      const targetId = nextTab.getAttribute("aria-controls");
      for (const tab of tabs) {
        const active = tab === nextTab;
        tab.setAttribute("aria-selected", String(active));
        tab.classList.toggle("is-active", active);
        tab.tabIndex = active ? 0 : -1;
      }
      for (const panel of panels) {
        panel.hidden = panel.id !== targetId;
      }
      if (moveFocus) nextTab.focus();
    }

    for (const tab of tabs) {
      tab.addEventListener("click", () => selectTab(tab, false));
      tab.addEventListener("keydown", (event) => {
        const index = tabs.indexOf(tab);
        if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
          event.preventDefault();
          const delta = event.key === "ArrowRight" ? 1 : -1;
          const next = tabs[(index + delta + tabs.length) % tabs.length];
          selectTab(next, true);
        }
      });
    }
  }

  function initCopyButtons() {
    const buttons = document.querySelectorAll(".copy-cmd[data-copy]");
    for (const btn of buttons) {
      btn.addEventListener("click", async () => {
        const value = btn.getAttribute("data-copy");
        if (!value) return;
        const original = btn.textContent;
        try {
          if (navigator.clipboard && navigator.clipboard.writeText) {
            await navigator.clipboard.writeText(value);
          } else {
            throw new Error("clipboard_unavailable");
          }
          btn.textContent = "Copied";
        } catch {
          btn.textContent = "Select text";
        }
        window.setTimeout(() => {
          btn.textContent = original;
        }, 1800);
      });
    }
  }

  function initStickyMobileCta() {
    const sticky = byId("mobile-sticky-cta");
    const heroCta = byId("hero-cta");
    const downloadSection = byId("download");
    if (!sticky || !heroCta || !downloadSection || typeof IntersectionObserver === "undefined") {
      return;
    }

    let heroVisible = true;
    let downloadVisible = false;

    function sync() {
      const show = !heroVisible && !downloadVisible;
      sticky.hidden = !show;
      sticky.classList.toggle("is-visible", show);
    }

    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.target === heroCta) heroVisible = entry.isIntersecting;
          if (entry.target === downloadSection) downloadVisible = entry.isIntersecting;
        }
        sync();
      },
      { threshold: 0.05 }
    );

    observer.observe(heroCta);
    observer.observe(downloadSection);
  }

  initMobileNav();
  initDiagramTabs();
  initCopyButtons();
  initStickyMobileCta();
  loadLatestRelease();
})();
