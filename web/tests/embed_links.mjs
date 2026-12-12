// webUrl and embedLink of the page (web/js/1-core.js).
//   node web/tests/embed_links.mjs
// The cases are embed_links.json, which the desktop's twin (core/src/embedlink.rs) is tested on too.
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
let failed = 0;
const check = (name, ok, detail) => { if (!ok) failed++; console.log(`${ok ? "ok  " : "FAIL"} ${name}${!ok && detail !== undefined ? "  " + JSON.stringify(detail).slice(0, 600) : ""}`); };

// 1-core.js reads a little of the page as it loads; these stand in for it.
const ctx = vm.createContext({
  localStorage: { getItem: () => null, setItem: () => {} },
  document: { documentElement: { dataset: {} }, querySelectorAll: () => [] },
  window: {},
  navigator: { userAgent: "", platform: "", maxTouchPoints: 0 },
  location: { search: "" },
});
vm.runInContext(fs.readFileSync(path.join(ROOT, "web/js/1-core.js"), "utf8"), ctx, { filename: "1-core.js" });
const { webUrl, embedLink } = vm.runInContext("({ webUrl, embedLink })", ctx);

/** JSON with sorted keys, to compare objects across the two realms. */
const canon = (v) => JSON.stringify(v, (k, x) => (x && typeof x === "object" ? Object.fromEntries(Object.entries(x).sort()) : x));
const { cases } = JSON.parse(fs.readFileSync(path.join(ROOT, "web/tests/embed_links.json"), "utf8"));
check("embed_links.json has cases", cases.length >= 60, cases.length);
for (const c of cases) {
  // `pad_to`: the address filled up with "a" to this many characters (the length limit).
  const url = c.pad_to ? c.url + "a".repeat(c.pad_to - [...c.url].length) : c.url;
  const web = webUrl(url), link = embedLink(url);
  check(`${JSON.stringify(c.url)}${c.pad_to ? ` filled to ${c.pad_to}` : ""}`, web === c.web && canon(link) === canon(c.link), { web, link });
}
check("a value that is no string", [undefined, null, 5, {}].every((v) => webUrl(v) === false && embedLink(v) === null));

console.log(failed ? `\n${failed} FAILED` : `\nall ${cases.length} cases passed`);
process.exit(failed ? 1 : 0);
