(() => {
  const owner = "Twinion16";
  const repo = "pastepigeon";
  const releasePage = `https://github.com/${owner}/${repo}/releases`;
  const note = document.getElementById("release-note");
  const primary = document.getElementById("download-primary");
  const primaryLabel = document.getElementById("download-primary-label");
  const all = document.getElementById("download-all");

  // Each entry maps a release asset to its download card. The regexes are
  // anchored on the names produced by .github/workflows/release.yml, with a
  // looser fallback for older or renamed assets.
  const downloads = [
    {
      link: "download-portable",
      file: "file-portable",
      label: "Portable executable",
      patterns: [/^PastePigeon-.*-portable\.exe$/i, /^PastePigeon.*portable.*\.exe$/i],
    },
    {
      link: "download-setup",
      file: "file-setup",
      label: "PastePigeon setup",
      patterns: [/^PastePigeon-.*-setup\.exe$/i, /^PastePigeon.*setup.*\.exe$/i],
    },
    {
      link: "download-cli-windows",
      file: "file-cli-windows",
      label: "pigeon for Windows",
      patterns: [/^pigeon-cli-Windows-x64\.exe$/i, /^pigeon.*windows.*\.exe$/i],
    },
    {
      link: "download-cli-linux",
      file: "file-cli-linux",
      label: "pigeon for Linux",
      patterns: [/^pigeon-cli-linux-x64$/i, /^pigeon.*linux.*$/i],
    },
    {
      link: "download-checksums",
      file: "file-checksums",
      label: "SHA-256 checksums",
      patterns: [/^SHA256SUMS\.txt$/i, /sha256/i],
    },
  ];

  function pickAsset(assets, patterns) {
    for (const pattern of patterns) {
      const found = assets.find((asset) => asset && typeof asset.name === "string" && pattern.test(asset.name));
      if (found) return found;
    }
    return null;
  }

  function setLink(el, href) {
    if (!el) return;
    el.href = href;
  }

  function setNote(parts) {
    if (!note) return;
    note.replaceChildren();
    for (const part of parts) {
      if (typeof part === "string") {
        note.append(document.createTextNode(part));
      } else {
        const a = document.createElement("a");
        a.href = part.href;
        a.textContent = part.text;
        if (part.external) {
          a.target = "_blank";
          a.rel = "noopener";
        }
        note.append(a);
      }
    }
  }

  function resetToReleasePage() {
    setLink(primary, releasePage);
    setLink(all, releasePage);
    for (const item of downloads) {
      const link = document.getElementById(item.link);
      if (link) link.href = releasePage;
    }
    setNote(["Download from ", { text: "GitHub Releases", href: releasePage, external: true }, "."]);
  }

  async function load() {
    try {
      const res = await fetch(`https://api.github.com/repos/${owner}/${repo}/releases?per_page=10`, {
        headers: { Accept: "application/vnd.github+json" },
      });
      if (!res.ok) throw new Error("release fetch failed");
      const releases = await res.json();
      const release = Array.isArray(releases) ? releases.find((r) => r && !r.draft) : null;
      if (!release) throw new Error("no release");
      const assets = Array.isArray(release.assets) ? release.assets : [];
      const releaseUrl = release.html_url || releasePage;
      const version = release.tag_name || release.name || "latest";

      const resolved = {};
      for (const item of downloads) {
        const asset = pickAsset(assets, item.patterns);
        const link = document.getElementById(item.link);
        const file = document.getElementById(item.file);
        if (asset) {
          resolved[item.link] = asset;
          const href = asset.browser_download_url || releaseUrl;
          setLink(link, href);
          if (file && typeof asset.name === "string") file.textContent = asset.name;
          if (link) link.classList.remove("is-missing");
        } else {
          setLink(link, releaseUrl);
          if (file) file.textContent = "See Releases page";
          if (link) link.classList.add("is-missing");
        }
      }

      const portableAsset = resolved["download-portable"];
      const setupAsset = resolved["download-setup"];
      setLink(
        primary,
        (portableAsset || setupAsset || {}).browser_download_url || releaseUrl || releasePage,
      );
      setLink(all, releaseUrl);
      if (primaryLabel) {
        primaryLabel.textContent = portableAsset
          ? `Download ${version} for Windows`
          : `Get ${version} for Windows`;
      }
      setNote([
        "Latest: ",
        { text: version, href: releaseUrl, external: true },
        release.prerelease ? " (pre-release)" : "",
        " · ",
        { text: "Release notes", href: releaseUrl, external: true },
        " · ",
        { text: "All releases", href: releasePage, external: true },
      ]);
    } catch (_e) {
      resetToReleasePage();
    }
  }

  load();
})();
