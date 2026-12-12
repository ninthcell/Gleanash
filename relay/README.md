# Gleanash relay

Cloudflare Worker + Durable Object (WebSocket Hibernation API). Devices of one library meet in
a room, find each other, and the relay forwards their end-to-end authenticated frames (the
"tunnel") when no direct WebRTC path exists. It stores nothing, cannot read anything, and logs
nothing. Protocol: `docs/PROTOCOL.md` §1.

| file | |
|---|---|
| `src/index.js` | the Worker and the `Room` Durable Object |
| `wrangler.toml` | deploy configuration (two values to fill in) |
| `test/relay.test.mjs` | behaviour tests against a local `wrangler dev` |
| `test/dev.mjs` | starts the relay locally for tests (`node relay/test/dev.mjs 8811`) |

**Owner's own relay.** This folder is also published as a repository of its own,
<https://github.com/ninthcell/Gleanash-relay> (private for now; `wrangler.toml`, `src/index.js`,
`package.json` and `README.ko.md` sit at its top level). The desktop's in-app guide ("make your
own relay") points there, so a self-hosted relay starts from that repository, not from this
folder.

## Test locally

Node 18+ (22 used). No Cloudflare account needed.

```
cd relay
npm install
npm test                 # starts wrangler dev on 127.0.0.1:8811 and 8812, runs, stops them
```

The full peer suite (Rust and browser peers through this relay) is `net/tests/interop.mjs`.

## Deploy (owner, once)

In short:

You need a Cloudflare account. The free plan is enough (Durable Objects on the free plan must
be SQLite-backed; `wrangler.toml` declares that; nothing is ever written).

1. Fill in `wrangler.toml`:
   - `ALLOWED_ORIGINS` = the web app's origin, e.g. `https://gleanash.pages.dev` (several:
     comma separated; exact, with `https://`, no trailing slash). The desktop app sends no
     Origin and is always allowed.
   - Optional custom domain: uncomment `routes` and put your host (the zone must be on the
     same account), e.g. `relay.example.com`.
2. Log in and deploy:
   ```
   cd relay
   npm install
   npx wrangler login
   npx wrangler deploy
   ```
   Wrangler prints the address, `https://gleanash-relay.<your-subdomain>.workers.dev`.
   The relay origin for the apps is the same with `wss://`:
   `wss://gleanash-relay.<your-subdomain>.workers.dev` (or `wss://relay.example.com`).
3. Check: `curl https://gleanash-relay.<your-subdomain>.workers.dev/health` →
   `{"ok":true,"service":"gleanash-relay","protocol":1}`.
4. Give the relay origin to the apps: build both with it,
   `.\packaging\build-release.ps1 -Relay wss://gleanash-relay.<your-subdomain>.workers.dev -WebOrigin https://<project>.pages.dev`.
   It goes into the web app as its default (the web app's Content-Security-Policy allows any
   `wss:` address, so it is not listed there) and into the desktop app as its built-in
   default; the script warns when the web app origin is not in `ALLOWED_ORIGINS`. Each device
   follows the relay in its library record, so an existing library does not move when a later
   build has another default. The desktop changes the relay in its sync settings (it checks the
   new address first); the other devices follow the library record when they connect


   A relay of your own (any `wss://` address) works for the web app only if its
   `ALLOWED_ORIGINS` contains the origin the web app is served from. The same folder is also published as its own repository at
   <https://github.com/ninthcell/Gleanash-relay>.
5. Check that the web app origin is allowed: a WebSocket-upgrade request with that `Origin`
   to `/v1/room/<32 zeros>` answers `400` (allowed, no id) and with any other origin `403`

### Settings to check in the Cloudflare dashboard

- **Workers & Pages → gleanash-relay → Settings → Observability**: Workers Logs **off**
  (`wrangler.toml` sets `[observability] enabled = false`). Request logs would contain room ids
  in URLs. Do not run `wrangler tail` in normal operation for the same reason.
- **Durable Objects**: the namespace `gleanash-relay_Room` appears after the first deploy;
  nothing to configure. Storage stays at 0 bytes.
- **Security → WAF → Rate limiting rules** (**required for a public launch**; needs a custom
  domain, not available on `workers.dev`; the free plan allows one rule): one rule on the
  WebSocket upgrade, e.g. at most 60 requests per 10 s per IP to a path starting with `/v1/room/`,
  block for 10 s. Limits connection attempts (pairing-code guessing, room-full abuse, an
  attacker opening many rooms) before they reach the Worker. The in-relay limits below are per
  room and per connection; only this rule is per IP.md` step 1.
- **Plan**: turn on **Workers Paid ($5/month)** from the first day of a public launch. The
  free plan's 100,000 requests/day ends at roughly 1,000 active users even in the optimistic
  case, and when it runs out the relay stops for everyone that day.
- **Usage**: free plan — 100,000 requests/day (incoming WebSocket messages count 1/20 each) and
  13,000 GB-s/day of Durable Object duration. Hibernated rooms cost nothing. A measurement
  estimates ~0.3 % of a free day's requests per GB tunnelled at 64 KB messages; tunnel messages
  are batched (`docs/PROTOCOL.md` §4), so small sync traffic costs far less.

### Limits (`[vars]` in `wrangler.toml`)

| var | default | |
|---|---|---|
| `MAX_PEERS` | 16 | connections per room |
| `MAX_MESSAGE_BYTES` | 262144 | per WebSocket message, routing header included |
| `DAILY_BYTES` | 8589934592 | soft per-room cap per UTC day, in memory (resets when the room goes idle) |
| `DAILY_MESSAGES` | 200000 | soft per-room cap on incoming messages per UTC day, in memory like `DAILY_BYTES`. Pings (answered by the runtime) are not counted. Over it: `error daily messages`, close `4030`, the same code as `DAILY_BYTES` |
| `RATE_PER_SEC` / `RATE_BURST` | 300 / 600 | messages per connection (token bucket) |
| `STALE_MS` | 60000 | a silent connection may be replaced by another instance of its id |
| `BLOB_CAP` | 10485760 | per BLOB chunk, `offset + payload` bytes: an over-cap chunk is not forwarded and its sender is closed with `4031` |

`BLOB_CAP` is a media-blind backstop on sealed bytes, not a video classifier. The relay cannot
tell a video from an image or a preview and reads no item id, MIME, file size or per-file state;
it only refuses a BLOB whose sealed end passes the cap. Set it at least as high as the clients'
direct-only threshold.

Why these values (P4): 20 incoming messages bill as one request,
so `DAILY_MESSAGES` bounds a room to 10,000 billed requests a day (about $0.05/month on Workers
Paid). A normal user's room sees well under 2,000 messages a day; 8 GiB tunnelled in 64 KiB
chunks is 131,072 data messages, and 200,000 leaves room for BATCH, credit and ack messages on
top, so a real transfer is not cut off before `DAILY_BYTES` is. `RATE_PER_SEC` 300: a 5 MB/s
tunnel needs about 80 messages/s at 64 KiB per message. Both counters are soft: they live in
memory and reset when a room hibernates (the relay never writes storage), so they limit abuse
cost, they are not a hard guarantee. If you change a value, change this paragraph too.

Change them in `wrangler.toml` and run `npx wrangler deploy` again (or set them as variables in
the dashboard). A value is used only if it is a finite positive number: `Infinity`, `0` or an
empty value falls back to the default. To lift a cap, put a large number.

**How many devices.** The defaults are sized for one person's or one family's devices: 16 at once
per library. Devices form a full mesh (every device keeps a session with every other), and an
idle pair that cannot connect directly sends about 1,340 messages an hour through the relay, so
messages grow with the square of the device count. With the caps raised, about 30 devices at
once can exhaust a free plan's daily requests (and every Worker on that account stops until
00:00 UTC); 100 devices hold up on Workers Paid only while little is edited, because one room is
one Durable Object. A library shared by a whole community is not a supported use.

### Updating

`npx wrangler deploy` again. Open WebSockets are cut when a new version deploys; clients
reconnect with backoff and their sessions resume (no data loss, `docs/PROTOCOL.md` §5).
