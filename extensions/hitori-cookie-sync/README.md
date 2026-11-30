# Hitori Cookie Sync

A tiny Chrome/Edge (Manifest V3) extension that copies your signed-in YouTube
and Spotify cookies into your self-hosted Hitori server in one click. Hitori's
downloaders (`yt-dlp` / `spotDL`) can then get past YouTube bot checks on a
headless machine, and Obscura can load full Spotify playlists instead of the
100-track unauthenticated embed.

No cookie export, conversion tools, or file digging: the extension reads your
YouTube and Spotify cookies directly from the browser.

## Install

1. Open `chrome://extensions` (or `edge://extensions`).
2. Turn on **Developer mode**.
3. Click **Load unpacked** and select this folder (`extensions/hitori-cookie-sync`).
4. After updating the extension files, click **Reload** on the extension card so
   the new version (`1.1.0`) and Spotify permissions take effect.

The extension needs access to `*.youtube.com` and `*.spotify.com` to read those
cookies. It asks for access to your Hitori origin (for example
`http://192.168.0.171:8100`) when you save your server URL.

## Configure

1. In Hitori, go to **Settings → General & Library → Downloads & Acquisition**.
2. Copy the **Extension pairing token** and the server URL shown there.
3. Open the extension popup, paste both values, and choose **Save & sync**.
4. Allow the host-permission prompt for your Hitori URL.

Use the **YouTube cookies** and **Spotify cookies** checkboxes to choose which
services sync; both are enabled by default. The same pairing token authorizes
both.

That's it. The popup shows the last sync time, per-service cookie counts, and
any error returned by the server. Neither YouTube nor Spotify is modified; the
cookies stay in your browser and on your own server.

### Spotify cookies

Hitori previews Spotify playlists through Obscura. Without cookies, Spotify's
public embed only exposes about 100 tracks. Syncing your logged-in Spotify
cookies (including the `sp_dc` auth cookie) lets Obscura expand full playlists up
to 5,000 tracks without Spotify API keys. The popup status shows
`Spotify: N cookies · signed in (sp_dc)` when the auth cookie was included; if it
says `no cookies found` or the settings page reports `missing sp_dc`, sign in to
`open.spotify.com` in this browser profile and sync again.

### Auto-sync

Tick **Auto-sync every 12 hours** to refresh the cookies on the server while the
browser is open. The extension also runs a sync when the browser starts, if
auto-sync is enabled, a service is selected, and the server URL plus token are
configured.

The badge on the extension icon shows `✓` after a successful sync and `!` after
a failure, until the next attempt. Services sync independently: a signed-out
Spotify account does not block YouTube cookies, and vice versa.

## Security notes

- The server URL and pairing token are stored in `chrome.storage.local`, local to
  this browser profile.
- The extension only reads cookies scoped to `*.youtube.com` and
  `*.spotify.com`, and only sends them to the Hitori URL you configured, using
  the `X-Hitori-Cookie-Token` header.
- YouTube cookies are sent as Netscape `cookies.txt` content to
  `PUT /api/downloads/cookies`; Spotify cookies are sent as an Obscura JSON
  cookie list to `PUT /api/downloads/spotify-cookies`.
- Remove the pairing token in Hitori to revoke the extension's access. The next
  sync will then fail with `401`, and you can remove the token from the popup as
  well.

## Troubleshooting

- **`Invalid or missing cookie pairing token`** — copy a fresh token from
  Hitori's Downloads & Acquisition settings and save again. Tokens are
  invalidated when regenerated or removed.
- **No YouTube cookies found** — sign in to YouTube in this browser profile and
  try again.
- **No Spotify cookies found** — sign in to `open.spotify.com` in this browser
  profile, then reopen the popup and choose **Save & sync**.
- **Spotify saved but playlists still stop at 100** — the `sp_dc` auth cookie was
  missing. Sync while signed in to Spotify; Hitori's settings badge should read
  `Signed in · N cookies`.
- **Could not reach the server / permission error** — check the URL includes
  `http://` or `https://`, that the Hitori server is reachable from this
  machine, and that you allowed the host-permission prompt. Re-run **Save &
  sync** to prompt again.
- **Spotify options are missing** — reload the unpacked extension at
  `chrome://extensions` after updating the files.
