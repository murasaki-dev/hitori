"use strict";

const serverUrlEl = document.getElementById("server-url");
const tokenEl = document.getElementById("token");
const youtubeEl = document.getElementById("sync-youtube");
const spotifyEl = document.getElementById("sync-spotify");
const autoSyncEl = document.getElementById("auto-sync");
const toggleTokenEl = document.getElementById("toggle-token");
const formEl = document.getElementById("settings-form");
const saveSyncEl = document.getElementById("save-sync");
const syncNowEl = document.getElementById("sync-now");
const statusEl = document.getElementById("status");

let busy = false;

function setStatus(text, kind) {
  statusEl.textContent = text;
  if (kind) {
    statusEl.dataset.kind = kind;
  } else {
    delete statusEl.dataset.kind;
  }
}

function setBusy(value) {
  busy = value;
  saveSyncEl.disabled = value;
  syncNowEl.disabled = value;
  youtubeEl.disabled = value;
  spotifyEl.disabled = value;
  autoSyncEl.disabled = value;
  formEl.setAttribute("aria-busy", value ? "true" : "false");
}

function formatTimestamp(unixSeconds) {
  if (!unixSeconds) return "";
  const date = new Date(unixSeconds * 1000);
  if (Number.isNaN(date.getTime())) return "";
  return date.toLocaleString();
}

function readServerUrl() {
  const raw = serverUrlEl.value.trim();
  if (!raw) throw new Error("Enter your Hitori server URL.");
  if (!/^https?:\/\//i.test(raw)) {
    throw new Error("Server URL must start with http:// or https://.");
  }

  const withoutTrailingSlash = raw.replace(/\/+$/, "");
  let parsed;
  try {
    parsed = new URL(withoutTrailingSlash);
  } catch (_error) {
    throw new Error("That server URL does not look valid.");
  }
  if (!parsed.hostname) throw new Error("That server URL does not look valid.");

  return { serverUrl: withoutTrailingSlash, origin: parsed.origin };
}

function servicesEnabled() {
  return youtubeEl.checked || spotifyEl.checked;
}

function persistServiceToggles() {
  try {
    void chrome.storage.local.set({
      syncYouTube: youtubeEl.checked,
      syncSpotify: spotifyEl.checked,
    });
  } catch (_error) {
    // Toggles are re-saved with the next Save & sync.
  }
}

function serviceLine(label, service) {
  if (!service) return `${label}: not enabled`;
  if (service.ok) {
    const cookies = `${service.count} ${service.count === 1 ? "cookie" : "cookies"}`;
    return service.hasAuthCookie === true
      ? `${label}: ${cookies} · signed in (sp_dc)`
      : `${label}: ${cookies}`;
  }
  if (!service.count) return `${label}: no cookies found`;
  return `${label}: failed — ${service.error || "unknown error"}`;
}

function describeResult(result) {
  const lines = [];
  if (result && result.youtube) lines.push(serviceLine("YouTube", result.youtube));
  if (result && result.spotify) lines.push(serviceLine("Spotify", result.spotify));
  return lines.join("\n");
}

async function loadSettings() {
  try {
    const stored = await chrome.storage.local.get([
      "serverUrl",
      "token",
      "autoSync",
      "syncYouTube",
      "syncSpotify",
      "lastSync",
      "lastError",
      "lastYouTubeEnabled",
      "lastYouTubeCount",
      "lastSpotifyEnabled",
      "lastSpotifyCount",
      "lastSpotifyAuth",
    ]);

    serverUrlEl.value = typeof stored.serverUrl === "string" ? stored.serverUrl : "";
    tokenEl.value = typeof stored.token === "string" ? stored.token : "";
    autoSyncEl.checked = stored.autoSync === true;
    youtubeEl.checked = stored.syncYouTube !== false;
    spotifyEl.checked = stored.syncSpotify !== false;

    if (stored.lastError) {
      setStatus(`Last sync failed: ${stored.lastError}`, "error");
    } else if (stored.lastSync) {
      const lines = [`Last synced: ${formatTimestamp(stored.lastSync)}`];
      if (stored.lastYouTubeEnabled !== false) {
        lines.push(
          stored.lastYouTubeCount > 0
            ? `YouTube: ${stored.lastYouTubeCount} cookies`
            : "YouTube: no cookies found"
        );
      }
      if (stored.lastSpotifyEnabled !== false) {
        const count = stored.lastSpotifyCount || 0;
        const auth = stored.lastSpotifyAuth ? " · signed in (sp_dc)" : "";
        lines.push(count > 0 ? `Spotify: ${count} cookies${auth}` : "Spotify: no cookies found");
      }
      setStatus(lines.join("\n"), "success");
    } else {
      setStatus("Not synced yet. Paste your server details, then choose Save & sync.");
    }
  } catch (error) {
    setStatus(`Could not load settings: ${error.message || error}`, "error");
  }
}

async function saveAndSync() {
  if (busy) return;

  let target;
  try {
    target = readServerUrl();
  } catch (error) {
    setStatus(error.message, "error");
    serverUrlEl.focus();
    return;
  }

  const token = tokenEl.value.trim();
  if (!token) {
    setStatus("Enter the extension pairing token from Hitori.", "error");
    tokenEl.focus();
    return;
  }

  if (!servicesEnabled()) {
    setStatus("Choose at least one service to sync: YouTube or Spotify.", "error");
    return;
  }

  setBusy(true);

  try {
    // Request host access from this user gesture before any other awaits.
    let granted = false;
    try {
      granted = await chrome.permissions.request({ origins: [`${target.origin}/*`] });
    } catch (error) {
      setStatus(`Could not request access to ${target.origin}: ${error.message || error}`, "error");
      return;
    }

    // Persist what the user entered even if the permission prompt was declined,
    // so the fields can be retried without re-typing.
    await chrome.storage.local.set({
      serverUrl: target.serverUrl,
      token,
      autoSync: autoSyncEl.checked,
      syncYouTube: youtubeEl.checked,
      syncSpotify: spotifyEl.checked,
    });

    if (!granted) {
      setStatus(
        `Access to ${target.origin} was not granted. Choose Save & sync again and allow access.`,
        "error"
      );
      return;
    }

    setStatus("Syncing YouTube and Spotify cookies…");

    const result = await chrome.runtime.sendMessage({ type: "sync" });
    const detail = describeResult(result);

    if (result && result.ok) {
      setStatus(
        `Synced at ${new Date().toLocaleTimeString()}.\n${detail}`,
        "success"
      );
    } else {
      const message = result && result.error ? result.error : "Sync failed.";
      setStatus(detail ? `${message}\n${detail}` : message, "error");
    }
  } catch (error) {
    setStatus(`Sync failed: ${error.message || error}`, "error");
  } finally {
    setBusy(false);
  }
}

formEl.addEventListener("submit", (event) => {
  event.preventDefault();
  saveAndSync();
});

syncNowEl.addEventListener("click", () => {
  saveAndSync();
});

youtubeEl.addEventListener("change", persistServiceToggles);
spotifyEl.addEventListener("change", persistServiceToggles);

toggleTokenEl.addEventListener("click", () => {
  const reveal = tokenEl.type === "password";
  tokenEl.type = reveal ? "text" : "password";
  toggleTokenEl.textContent = reveal ? "Hide" : "Show";
  toggleTokenEl.setAttribute("aria-pressed", reveal ? "true" : "false");
  toggleTokenEl.setAttribute("aria-label", reveal ? "Hide pairing token" : "Show pairing token");
});

loadSettings();
