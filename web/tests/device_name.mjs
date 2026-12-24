// The name a web device gives itself (`deviceName` in web/js/1b-session.js, from
// `ENV` in web/js/5c-install.js): the browser and the OS word shown in the device
// list and sent when pairing. An iPhone must stay "iPhone": its user agent also
// says "like Mac OS X", while an iPad asking for the desktop site says
// "MacIntel" with touch points.
//   node web/tests/device_name.mjs
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const read = (f) => fs.readFileSync(path.join(ROOT, "web/js", f), "utf8");
const INSTALL_JS = read("5c-install.js"), SESSION_JS = read("1b-session.js");

/** The device name the page computes for this browser (a fresh realm per case). */
function nameOf({ ua, platform = "", touch = 0, standalone = false }) {
  const ctx = vm.createContext({
    console, Map, Set, Date, JSON, Promise, Math, Object, String, Number, Array,
    navigator: { userAgent: ua, platform, maxTouchPoints: touch, standalone },
    matchMedia: () => ({ matches: false }),
    addEventListener: () => {},
    t: (s) => s,
    GL_PLATFORM: "", // the web app (1-core.js)
  });
  ctx.window = ctx;
  ctx.document = { querySelector: () => null };
  ctx.GLEANASH_VERSION = "";
  vm.runInContext(INSTALL_JS, ctx, { filename: "5c-install.js" });
  return vm.runInContext(SESSION_JS + "\ndeviceName()", ctx, { filename: "1b-session.js" });
}

const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";
const IPAD = "Mozilla/5.0 (iPad; CPU OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";
const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Safari/605.1.15";
const ANDROID = "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";
const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0";

const cases = [
  // The phone's UA says "like Mac OS X" and it has touch points: still an iPhone.
  ["iPhone Safari tab", { ua: IPHONE, platform: "iPhone", touch: 5 }, "Safari · iPhone"],
  ["iPhone installed app", { ua: IPHONE, platform: "iPhone", touch: 5, standalone: true }, "Gleanash · iPhone"],
  ["iPad Safari tab", { ua: IPAD, platform: "iPad", touch: 5 }, "Safari · iPad"],
  // iPadOS 13+ asking for the desktop site.
  ["iPad desktop site", { ua: MAC, platform: "MacIntel", touch: 5 }, "Safari · iPad"],
  ["Mac Safari", { ua: MAC, platform: "MacIntel", touch: 0 }, "Safari · Mac"],
  ["Android Chrome", { ua: ANDROID, platform: "Linux armv8l", touch: 5 }, "Chrome · Android"],
  ["Windows Edge", { ua: WINDOWS, platform: "Win32", touch: 0 }, "Edge · Windows"],
  ["iPod touch (no iPad word)", { ua: "Mozilla/5.0 (iPod touch; CPU iPhone OS 16_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/16.6 Mobile/15E148 Safari/604.1", platform: "iPhone", touch: 5 }, "Safari · iPhone"],
];

let failed = 0;
for (const [what, input, want] of cases) {
  const got = nameOf(input);
  const ok = got === want;
  if (!ok) failed++;
  console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok ? "" : `  — want ${JSON.stringify(want)}, got ${JSON.stringify(got)}`}`);
}

console.log(failed ? `\n${failed} FAILED` : "\nall passed");
process.exit(failed ? 1 : 0);
