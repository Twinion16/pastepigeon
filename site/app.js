(() => {
  const owner = "Twinion16";
  const repo = "pastepigeon";
  const releasePage = `https://github.com/${owner}/${repo}/releases`;
  const note = document.getElementById("release-note");
  const primary = document.getElementById("download-primary");
  const primaryLabel = document.getElementById("download-primary-label");
  const portable = document.getElementById("download-portable");
  const setup = document.getElementById("download-setup");
  const all = document.getElementById("download-all");

  function pickAsset(assets, pattern) {
    return assets.find((a) => pattern.test(a.name));
  }

  async function load() {
    try {
      const res = await fetch(`https://api.github.com/repos/${owner}/${repo}/releases?per_page=10`, {
        headers: { "Accept": "application/vnd.github+json" }
      });
      if (!res.ok) throw new Error("release fetch failed");
      const releases = await res.json();
      const release = Array.isArray(releases) ? releases.find((r) => !r.draft) : null;
      if (!release) throw new Error("no release");
      const assets = Array.isArray(release.assets) ? release.assets : [];
      const portableAsset = pickAsset(assets, /PastePigeon_.*_x64_portable\.exe$/i);
      const setupAsset = pickAsset(assets, /PastePigeon_.*_x64-setup\.exe$/i);
      const url = (portableAsset || setupAsset || {}).browser_download_url || release.html_url || releasePage;
      if (primary) primary.href = url;
      if (portable && portableAsset) portable.href = portableAsset.browser_download_url;
      if (setup && setupAsset) setup.href = setupAsset.browser_download_url;
      if (all) all.href = release.html_url || releasePage;
      const version = release.tag_name || release.name || "latest";
      if (primaryLabel) primaryLabel.textContent = portableAsset ? `Download ${version} for Windows` : `Get ${version} for Windows`;
      if (note) note.innerHTML = `Latest: <strong>${version}</strong>${release.prerelease ? " (pre-release)" : ""} · <a href="${release.html_url || releasePage}">Release notes</a> · <a href="${releasePage}">All releases</a>`;
    } catch (_e) {
      if (primary) primary.href = releasePage;
      if (all) all.href = releasePage;
      if (note) note.innerHTML = `Download from <a href="${releasePage}">GitHub Releases</a>.`;
    }
  }

  load();
})();
