// The rx root on renderpc (copies, caches, tools): the one line of tools/rx-root.txt,
// which tools/rx.sh and tools/rx.ps1 read too. RX_ROOT overrides it (rx sets it in a run).
import fs from "node:fs";

export const rxRoot = () => (process.env.RX_ROOT || fs.readFileSync(new URL("./rx-root.txt", import.meta.url), "utf8")).trim().replace(/\\/g, "/").replace(/\/+$/, "");
