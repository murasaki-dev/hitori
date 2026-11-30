"use strict";

// Hitori Cookie Sync - MV3 service worker.
// Reads *.youtube.com and *.spotify.com cookies from this browser and PUTs them
// to the user's own Hitori server. Nothing is sent anywhere else.

const ALARM_NAME = "sync-cookies";
const SYNC_PERIOD_MINUTES = 12 * 60;
const YOUTUBE_ENDPOINT = "/api/downloads/cookies";
const SPOTIFY_ENDPOINT = "/api/downloads/spotify-cookies";
const BADGE_SUCCESS_COLOR = "#2e7d32";
const BADGE_ERROR_COLOR = "#c62828";

async function getSettings() {
  const stored = await chrome.storage.local.get([
    "serverUrl",
    "token",
    "autoSync",
    "syncYouTube",
    "syncSpotify",
  ]);
  return {
    serverUrl: typeof stored.serverUrl === "string" ? stored.serverUrl.trim() : "",
    token: typeof stored.token === "string" ? stored.token.trim() : "",
    autoSync: stored.autoSync === true,
    // Both services are enabled until the user turns them off in the popup.
    syncYouTube: stored.syncYouTube !== false,
    syncSpotify: stored.syncSpotify !== false,
  };
}

function normalizeServerUrl(serverUrl) {
  return serverUrl.trim().replace(/\/+$/, "");
}

function validateServerUrl(serverUrl) {
  if (!serverUrl) return "Server URL is not configured.";
  if (!/^https?:\/\//i.test(serverUrl)) {
    return "Server URL must start with http:// or https://.";
  }
  try {
    // Throws for malformed URLs.
    new URL(serverUrl);
  } catch (_error) {
    return "Server URL is not a valid URL.";
  }
  return null;
}

function errorMessage(error) {
  if (error && typeof error.message === "string" && error.message) return error.message;
  return String(error);
}

function mapSameSite(value) {
  if (value === "no_restriction") return "None";
  if (value === "lax") return "Lax";
  if (value === "strict") return "Strict";
  return "Lax";
}

async function setBadge(ok) {
  try {
    await chrome.action.setBadgeBackgroundColor({
      color: ok ? BADGE_SUCCESS_COLOR : BADGE_ERROR_COLOR,
    });
    if (chrome.action.setBadgeTextColor) {
      await chrome.action.setBadgeTextColor({ color: "#ffffff" });
    }
    // Persist until the next sync result (service workers may be torn down,
    // so a timed clear is not reliable).
    await chrome.action.setBadgeText({ text: ok ? "✓" : "!" });
  } catch (_error) {
    // Badge is cosmetic; never fail a sync because of it.
  }
}

/**
 * Build a Netscape cookies.txt document from the browser's YouTube cookies.
 * Returns { text, count }.
 */
async function collectYouTubeNetscapeCookies() {
  const cookies = await chrome.cookies.getAll({ domain: "youtube.com" });
  const usable = cookies.filter(
    (cookie) => cookie && typeof cookie.name === "string" && cookie.name.length > 0
  );

  usable.sort((a, b) => {
    const domain = a.domain.localeCompare(b.domain);
    if (domain !== 0) return domain;
    const path = (a.path || "/").localeCompare(b.path || "/");
    if (path !== 0) return path;
    return a.name.localeCompare(b.name);
  });

  const lines = ["# Netscape HTTP Cookie File"];

  for (const cookie of usable) {
    const domain = cookie.domain || "youtube.com";
    const includeSubdomains = cookie.hostOnly ? "FALSE" : "TRUE";
    const path = cookie.path || "/";
    const secure = cookie.secure ? "TRUE" : "FALSE";
    const expiration = cookie.expirationDate
      ? String(Math.floor(cookie.expirationDate))
      : "0";

    // Plain line (no #HttpOnly_ prefix) so the Hitori validator sees it.
    lines.push(
      [domain, includeSubdomains, path, secure, expiration, cookie.name, cookie.value].join("\t")
    );
  }

  return { text: `${lines.join("\n")}\n`, count: usable.length };
}

/**
 * Collect Spotify cookies in Obscura's JSON cookie format.
 * Returns { cookies, count, hasAuthCookie }.
 */
async function collectSpotifyCookies() {
  const cookies = await chrome.cookies.getAll({ domain: "spotify.com" });
  const usable = cookies.filter(
    (cookie) =>
      cookie &&
      typeof cookie.name === "string" &&
      cookie.name.length > 0 &&
      typeof cookie.value === "string"
  );

  return {
    cookies: usable.map((cookie) => ({
      name: cookie.name,
      value: cookie.value,
      domain: (cookie.domain || "spotify.com").replace(/^\./, ""),
      path: cookie.path || "/",
      secure: Boolean(cookie.secure),
      httpOnly: Boolean(cookie.httpOnly),
      sameSite: mapSameSite(cookie.sameSite),
      expires: cookie.expirationDate ? Math.floor(cookie.expirationDate) : null,
      hostOnly: Boolean(cookie.hostOnly),
    })),
    count: usable.length,
    hasAuthCookie: usable.some((cookie) => cookie.name === "sp_dc"),
  };
}

/** PUT a JSON payload to one Hitori cookie endpoint. */
async function putJson(serverUrl, token, endpoint, body) {
  let response;
  try {
    response = await fetch(`${serverUrl}${endpoint}`, {
      method: "PUT",
      headers: {
        "Content-Type": "application/json",
        "X-Hitori-Cookie-Token": token,
      },
      body: JSON.stringify(body),
    });
  } catch (error) {
    return {
      ok: false,
      error: `Could not reach ${serverUrl}: ${errorMessage(error)}. Check the URL and that the server is running.`,
    };
  }

  let payload = null;
  try {
    payload = await response.json();
  } catch (_error) {
    payload = null;
  }

  if (!response.ok) {
    const serverError =
      payload && typeof payload.error === "string" && payload.error ? payload.error : "";
    const message =
      response.status === 401
        ? serverError || "Invalid or missing cookie pairing token."
        : serverError || `Server responded with HTTP ${response.status}.`;
    return { ok: false, error: message };
  }

  return { ok: true };
}

async function syncYouTubeCookies(serverUrl, token) {
  let collected;
  try {
    collected = await collectYouTubeNetscapeCookies();
  } catch (error) {
    return {
      ok: false,
      count: 0,
      error: `Could not read YouTube cookies: ${errorMessage(error)}`,
      hard: false,
    };
  }

  if (collected.count === 0) {
    return {
      ok: false,
      count: 0,
      error: "No YouTube cookies found. Sign in to YouTube in this browser, then try again.",
      hard: false,
    };
  }

  const result = await putJson(serverUrl, token, YOUTUBE_ENDPOINT, { content: collected.text });
  return result.ok
    ? { ok: true, count: collected.count, hard: false }
    : { ok: false, count: collected.count, error: result.error, hard: true };
}

async function syncSpotifyCookies(serverUrl, token) {
  let collected;
  try {
    collected = await collectSpotifyCookies();
  } catch (error) {
    return {
      ok: false,
      count: 0,
      hasAuthCookie: false,
      error: `Could not read Spotify cookies: ${errorMessage(error)}`,
      hard: false,
    };
  }

  if (collected.count === 0) {
    return {
      ok: false,
      count: 0,
      hasAuthCookie: false,
      error:
        "No Spotify cookies found. Sign in to open.spotify.com in this browser, then try again.",
      hard: false,
    };
  }

  const result = await putJson(serverUrl, token, SPOTIFY_ENDPOINT, {
    cookies: collected.cookies,
  });
  return result.ok
    ? { ok: true, count: collected.count, hasAuthCookie: collected.hasAuthCookie, hard: false }
    : {
        ok: false,
        count: collected.count,
        hasAuthCookie: collected.hasAuthCookie,
        error: result.error,
        hard: true,
      };
}

async function recordFailure(message) {
  try {
    await chrome.storage.local.set({ lastError: message });
  } catch (_error) {
    // Storage failures should not mask the original error.
  }
  await setBadge(false);
  return { ok: false, youtube: null, spotify: null, error: message };
}

/** Persist the sync summary and update the toolbar badge. */
async function finishSync(summary) {
  try {
    await chrome.storage.local.set({
      lastSync: Math.floor(Date.now() / 1000),
      lastError: summary.ok ? null : summary.error || "Sync failed.",
      lastYouTubeEnabled: summary.youtube !== null,
      lastYouTubeCount: summary.youtube && typeof summary.youtube.count === "number"
        ? summary.youtube.count
        : 0,
      lastSpotifyEnabled: summary.spotify !== null,
      lastSpotifyCount: summary.spotify && typeof summary.spotify.count === "number"
        ? summary.spotify.count
        : 0,
      lastSpotifyAuth: Boolean(summary.spotify && summary.spotify.hasAuthCookie),
    });
  } catch (_error) {
    // Sync itself succeeded; ignore bookkeeping failure.
  }

  await setBadge(summary.ok === true);
  return summary;
}

/**
 * Validate settings, collect enabled services independently, PUT them to Hitori.
 * Returns { ok, youtube, spotify, error? }.
 */
async function syncCookies() {
  let settings;
  try {
    settings = await getSettings();
  } catch (error) {
    return recordFailure(`Could not read extension settings: ${errorMessage(error)}`);
  }

  const urlError = validateServerUrl(settings.serverUrl);
  if (urlError) return recordFailure(urlError);

  if (!settings.token) {
    return recordFailure("Pairing token is not configured.");
  }

  if (!settings.syncYouTube && !settings.syncSpotify) {
    return recordFailure("Both YouTube and Spotify cookie sync are disabled.");
  }

  const serverUrl = normalizeServerUrl(settings.serverUrl);
  let origin;
  try {
    origin = new URL(serverUrl).origin;
  } catch (_error) {
    return recordFailure("Server URL is not a valid URL.");
  }

  try {
    const granted = await chrome.permissions.contains({ origins: [`${origin}/*`] });
    if (!granted) {
      return recordFailure(
        `The extension does not have permission to access ${origin}. Open the popup and click "Save & sync" to grant it.`
      );
    }
  } catch (_error) {
    // If the permissions API is unavailable, let fetch decide.
  }

  const summary = { ok: false, youtube: null, spotify: null };
  const errors = [];
  let hardFailure = false;

  if (settings.syncYouTube) {
    const { hard, ...youtube } = await syncYouTubeCookies(serverUrl, settings.token);
    summary.youtube = youtube;
    if (hard) hardFailure = true;
    if (!youtube.ok && youtube.error) errors.push(`YouTube: ${youtube.error}`);
  }

  if (settings.syncSpotify) {
    const { hard, ...spotify } = await syncSpotifyCookies(serverUrl, settings.token);
    summary.spotify = spotify;
    if (hard) hardFailure = true;
    if (!spotify.ok && spotify.error) errors.push(`Spotify: ${spotify.error}`);
  }

  const enabled = [summary.youtube, summary.spotify].filter(Boolean);
  const successes = enabled.filter((service) => service.ok).length;
  const totalFound = enabled.reduce((sum, service) => sum + (service.count || 0), 0);

  if (hardFailure) {
    summary.ok = false;
    summary.error = errors.join(" ") || "An enabled cookie sync failed.";
  } else if (successes === 0) {
    summary.ok = false;
    summary.error =
      totalFound === 0
        ? "No cookies found for the selected services. Sign in to the service you want to sync, then try again."
        : errors.join(" ") || "Cookie sync failed.";
  } else {
    summary.ok = true;
  }

  return finishSync(summary);
}

async function configureAlarm() {
  const settings = await getSettings();
  const shouldRun =
    settings.autoSync &&
    !!settings.serverUrl &&
    !!settings.token &&
    (settings.syncYouTube || settings.syncSpotify);

  if (!shouldRun) {
    await chrome.alarms.clear(ALARM_NAME);
    return;
  }

  const existing = await chrome.alarms.get(ALARM_NAME);
  if (existing && existing.periodInMinutes === SYNC_PERIOD_MINUTES) return;

  await chrome.alarms.create(ALARM_NAME, { periodInMinutes: SYNC_PERIOD_MINUTES });
}

async function refreshScheduleAndMaybeSync() {
  const settings = await getSettings();
  const configured = !!settings.serverUrl && !!settings.token;
  const hasService = settings.syncYouTube || settings.syncSpotify;

  if (!configured || !settings.autoSync || !hasService) {
    await chrome.alarms.clear(ALARM_NAME);
    return;
  }

  await configureAlarm();
  await syncCookies();
}

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  if (message && message.type === "sync") {
    syncCookies()
      .then((result) => sendResponse(result))
      .catch((error) =>
        sendResponse({ ok: false, youtube: null, spotify: null, error: errorMessage(error) })
      );
    return true; // Keep the message channel open for the async response.
  }
  return false;
});

chrome.alarms.onAlarm.addListener(async (alarm) => {
  if (alarm.name !== ALARM_NAME) return;

  const settings = await getSettings();
  if (
    !settings.autoSync ||
    !settings.serverUrl ||
    !settings.token ||
    (!settings.syncYouTube && !settings.syncSpotify)
  ) {
    await chrome.alarms.clear(ALARM_NAME);
    return;
  }

  await syncCookies();
});

chrome.storage.onChanged.addListener((changes, areaName) => {
  if (areaName !== "local") return;
  if (
    "autoSync" in changes ||
    "serverUrl" in changes ||
    "token" in changes ||
    "syncYouTube" in changes ||
    "syncSpotify" in changes
  ) {
    configureAlarm().catch(() => {});
  }
});

chrome.runtime.onStartup.addListener(() => {
  refreshScheduleAndMaybeSync().catch(() => {});
});

chrome.runtime.onInstalled.addListener(() => {
  refreshScheduleAndMaybeSync().catch(() => {});
});
