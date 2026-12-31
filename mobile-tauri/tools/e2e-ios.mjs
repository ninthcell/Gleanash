// The iPhone app where it takes a finger, in a simulator of its own (ios/UITests/AppTests.swift, driven by XCUITest). Sharing:
//   - a photo from Photos, as it is, into a folder, with a new tag and a note; and a video, as it is
//   - a page from Safari: its address, and the picture the app finds there
//   - from the app itself, which stays in front and hears of it at once; and cancelled: nothing comes, nothing is left
//   - with no scrapbook on the device the share sheet says what to do first
// "Choose photos and videos" in the app: a photo and a video, as they are. A link in the app opens in the browser. A swipe from
// the screen's left edge opens the sidebar. On its side the page has the whole screen but for the camera's end. A window that
// iOS took away while the app lived on is made again.
// Builds the app (debug, with its test channel) and the web app when there is none. Nobody's simulator is touched: it makes one
// and deletes it. No input of this Mac is used.
//
//   node mobile-tauri/tools/e2e-ios.mjs [--sim UDID] [--only testName] [--shots DIR]
//
// --sim: that simulator, which stays. --shots: the screenshots the tests take.
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const arg = (n) => { const i = process.argv.indexOf(n); return i > 0 ? process.argv[i + 1] : ""; };
if (process.platform !== "darwin") { console.log("e2e-ios: macOS only, skipped"); process.exit(0); }
const TMP = fs.mkdtempSync(path.join(os.tmpdir(), "gl-ios-"));
const simctl = (...a) => execFileSync("xcrun", ["simctl", ...a], { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] }).trim();
const alive = (pid) => { try { process.kill(pid, 0); return true; } catch (e) { return e.code === "EPERM"; } };
const freePort = () => new Promise((r) => { const s = net.createServer(); s.listen(0, "127.0.0.1", () => { const { port } = s.address(); s.close(() => r(port)); }); });

if (!fs.existsSync(path.join(ROOT, "web", "dist", "index.html"))) execFileSync(process.execPath, [path.join(ROOT, "web", "build.mjs")], { stdio: "inherit" });

// ---- the page Safari shares, and its picture
const PAGE = '<!doctype html><meta charset="utf-8"><title>A page to share</title><meta name="viewport" content="width=device-width"><meta property="og:image" content="/og.png"><h1>A page to share</h1>';
const ICON = path.join(ROOT, "mobile-tauri", "ios", "App", "Assets.xcassets", "AppIcon.appiconset", "AppIcon.png");
const web = http.createServer((q, r) => {
  if (q.url === "/og.png") return r.writeHead(200, { "Content-Type": "image/png" }).end(fs.readFileSync(ICON));
  r.writeHead(q.url === "/page.html" ? 200 : 404, { "Content-Type": "text/html" }).end(PAGE);
});
await new Promise((r) => web.listen(0, "127.0.0.1", r));

// ---- the simulator: the newest iPhone of the newest iOS there is
let sim = arg("--sim"), made = false;
if (!sim) {
  const runtimes = JSON.parse(simctl("list", "-j", "runtimes", "available")).runtimes.filter((r) => r.name.startsWith("iOS"));
  const rt = runtimes.at(-1), dev = rt && rt.supportedDeviceTypes.find((d) => d.productFamily === "iPhone");
  if (!dev) { console.error("no iOS simulator (xcodebuild -downloadPlatform iOS)"); process.exit(2); }
  // (one of a run that was stopped)
  for (const d of Object.values(JSON.parse(simctl("list", "-j", "devices")).devices).flat()) {
    const pid = Number(/^gleanash-test-(\d+)$/.exec(d.name)?.[1]);
    if (pid && !alive(pid)) { if (d.state !== "Shutdown") simctl("shutdown", d.udid); simctl("delete", d.udid); }
  }
  sim = simctl("create", `gleanash-test-${process.pid}`, dev.identifier, rt.identifier);
  made = true;
  console.log(`${dev.name}, iOS ${rt.version}`);
}

let failed = true;
try {
  simctl("bootstatus", sim, "-b");
  // A video in the iPhone's own format, which a simulator's Photos app has none of.
  const video = path.join(TMP, "clip.mov");
  execFileSync("avconvert", ["-s", path.join(ROOT, "src", "testdata", "h264_320x180.mp4"), "-o", video, "-p", "PresetHEVCHighestQuality"], { stdio: "ignore" });
  simctl("addmedia", sim, video);
  const result = path.join(TMP, "result.xcresult"), log = path.join(TMP, "xcodebuild.log");
  const port = await freePort(), only = arg("--only");
  // (not a synchronous call: the page above is served from here meanwhile)
  let out = "";
  const code = await new Promise((done) => {
    const p = spawn("xcodebuild", [
      "test", "-project", path.join(ROOT, "mobile-tauri", "ios", "Gleanash.xcodeproj"), "-scheme", "Gleanash", "-configuration", "Debug", "-destination", `id=${sim}`,
      "-derivedDataPath", path.join(ROOT, "target", "ios"), "-resultBundlePath", result, "GLEANASH_APP_ID=app.gleanash.dev",
      ...(only ? [`-only-testing:GleanashUITests/AppTests/${only}`] : []),
    ], {
      stdio: ["ignore", "pipe", "pipe"],
      // (xcodebuild gives a variable named TEST_RUNNER_X to the tests as X)
      env: {
        ...process.env, TEST_RUNNER_GLEANASH_TEST_PORT: String(port), TEST_RUNNER_GLEANASH_TEST_PAGE: `http://127.0.0.1:${web.address().port}/page.html`,
        TEST_RUNNER_GLEANASH_TEST_VIDEO: String(fs.statSync(video).size),
      },
    });
    for (const s of [p.stdout, p.stderr]) s.setEncoding("utf8").on("data", (d) => { out += d; });
    p.on("close", done);
  });
  fs.writeFileSync(log, out);
  const said = out.split("\n").filter((l) => /^Test Case .*(passed|failed)|error: /.test(l));
  for (const l of said) console.log(l.replace(/^Test Case '-\[\S+ (\w+)\]' passed/, "  ok   $1").replace(/^Test Case '-\[\S+ (\w+)\]' failed/, "  FAIL $1").slice(0, 600));
  failed = code !== 0 || !said.some((l) => l.includes(" passed"));
  if (failed) console.log(said.length ? `log: ${log}` : out.split("\n").slice(-40).join("\n"));
  if (arg("--shots") && fs.existsSync(result)) {
    const dir = path.join(TMP, "shots");
    execFileSync("xcrun", ["xcresulttool", "export", "attachments", "--path", result, "--output-path", dir], { stdio: "ignore" });
    fs.mkdirSync(arg("--shots"), { recursive: true });
    for (const t of JSON.parse(fs.readFileSync(path.join(dir, "manifest.json"), "utf8"))) for (const a of t.attachments || []) {
      if (a.exportedFileName.endsWith(".png")) fs.copyFileSync(path.join(dir, a.exportedFileName), path.join(arg("--shots"), `${a.suggestedHumanReadableName.split("_")[0]}.png`));
    }
  }
} finally {
  web.close();
  if (made) { try { simctl("shutdown", sim); } catch (_) { /* not up */ } simctl("delete", sim); }
  if (!failed) fs.rmSync(TMP, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);
