import React from "react";
import { createRoot } from "react-dom/client";

import { App } from "./App";
import { createWebSocketDialer } from "./lib/channel";
import { PigeonClient } from "./lib/client";
import { MemoryStorage, defaultBrowserName, type StorageLike } from "./lib/storage";
import "./styles.css";

function pickStorage(): StorageLike {
  try {
    const storage = window.localStorage;
    const probe = "pigeon-storage-probe";
    storage.setItem(probe, "1");
    storage.removeItem(probe);
    return storage;
  } catch {
    // Private browsing: fall back to memory-only storage. Pairing must then be
    // redone on every visit; show a hint in the UI.
    return new MemoryStorage();
  }
}

function main(): void {
  const container = document.getElementById("root");
  if (!container) return;
  const scheme = window.location.protocol === "https:" ? "wss" : "ws";
  const client = new PigeonClient({
    dialer: createWebSocketDialer(`${scheme}://${window.location.host}/ws`),
    storage: pickStorage(),
    defaultDeviceName: defaultBrowserName(window.navigator.userAgent),
  });

  const fragment = window.location.hash;
  client.init(fragment === "" ? null : fragment);
  // The one-time pairing token lives in the fragment; drop it so it never
  // reaches the server, stays out of the address bar, and is not re-sent on
  // refresh.
  if (fragment !== "" && fragment !== "#") {
    window.history.replaceState(null, "", window.location.pathname);
  }

  const root = createRoot(container);
  root.render(
    <React.StrictMode>
      <App client={client} />
    </React.StrictMode>,
  );
  window.addEventListener("pagehide", () => client.stop());
}

main();
