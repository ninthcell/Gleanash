// The device list's logical-device projection (web/js/1f-devices.js):
// one row per member, offline members kept, only a user's 연결 끊기 hidden;
// temporary devices and which of them to offer to disconnect.
//   node web/tests/device_list.mjs
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const ctx = vm.createContext({ console, Map, Set, Array, Object, String, Number, Math, JSON });
vm.runInContext(fs.readFileSync(path.join(ROOT, "web/js/1f-devices.js"), "utf8"), ctx, { filename: "1f-devices.js" });
const view = (o) => JSON.parse(JSON.stringify(ctx.deviceListView(o)));
let failed = 0;
const check = (name, ok, detail) => { if (!ok) failed++; console.log(`${ok ? "ok  " : "FAIL"} ${name}${!ok && detail !== undefined ? "  " + JSON.stringify(detail).slice(0, 600) : ""}`); };
const me = { id: "desk-new", member: "me", kind: "desktop", role: "archive", name: "My PC" };
const members = new Set(["me", "phone", "old", "offline"]);
const removed = new Set(["gone"]);

// Two records of this desktop (a rotation), the current one wrongly saying
// web: one self row, desktop, with the desktop record's name.
let rows = view({
  records: [
    { id: "desk-new", name: "Chrome · Windows", kind: "web", role: "cache", created: 2, member: "me" },
    { id: "desk-old", name: "My PC", kind: "desktop", role: "archive", created: 1, member: "me" },
  ],
  peers: [], links: new Map(), memberIds: members, removedIds: removed, me,
});
check("self: one row", rows.length === 1 && rows[0].this, rows);
check("self: local kind wins over the stale record", rows[0].kind === "desktop", rows);
check("self: the desktop record's name, current id", rows[0].name === "My PC" && rows[0].id === "desk-new", rows);

// A phone with an old record and a connected current one: one row, online.
rows = view({
  records: [
    { id: "desk-new", name: "My PC", kind: "desktop", role: "archive", created: 1, member: "me" },
    { id: "ph-old", name: "Phone", kind: "web", role: "cache", created: 1, member: "phone" },
    { id: "ph-new", name: "Phone", kind: "web", role: "cache", created: 2, member: "phone" },
  ],
  peers: [{ device: "ph-new", name: "Phone", kind: "web", role: "cache", path: "direct", sync: "in_sync", transfers: [] }],
  links: new Map([["ph-new", { connected: true, path: "direct", sync: "in_sync", transfers: [] }]]),
  memberIds: members, removedIds: removed, me,
});
check("rotation: one row per member", rows.length === 2 && rows.filter((r) => r.member === "phone").length === 1, rows);
check("rotation: the connected record is the row", rows.find((r) => r.member === "phone").id === "ph-new" && rows.find((r) => r.member === "phone").connected, rows);

// Offline members stay; a removed member is hidden; a not-yet-admitted
// device (not a member, not removed) stays; records without member stay.
rows = view({
  records: [
    { id: "off", name: "Old laptop", kind: "desktop", role: "archive", created: 3, member: "offline" },
    { id: "gone1", name: "Lost PC", kind: "desktop", role: "archive", created: 4, member: "gone" },
    { id: "gone2", name: "Lost PC", kind: "desktop", role: "archive", created: 5, member: "gone" },
    { id: "new", name: "Restored PC", kind: "desktop", role: "archive", created: 6, member: "outsider" },
    { id: "legacy", name: "Legacy", kind: "desktop", role: "archive", created: 7, member: null },
  ],
  peers: [], links: new Map(), memberIds: members, removedIds: removed, me,
});
const ids = rows.map((r) => r.id);
check("offline member stays", ids.includes("off"), rows);
check("an offline member can still be disconnected", rows.find((r) => r.id === "off").canDisconnect === true, rows);
check("disconnected member's records are hidden", !ids.includes("gone1") && !ids.includes("gone2"), rows);
check("a not-yet-admitted device stays, without 연결 끊기", ids.includes("new") && rows.find((r) => r.id === "new").canDisconnect === false, rows);
check("a record without a member stays", ids.includes("legacy"), rows);

// A re-admitted member is a current member again: shown even though a rekey
// once removed it.
rows = view({
  records: [{ id: "back", name: "Back", kind: "desktop", role: "archive", created: 1, member: "gone" }],
  peers: [], links: new Map(), memberIds: new Set(["me", "gone"]), removedIds: removed, me,
});
check("a re-admitted member is shown", rows.length === 1 && rows[0].id === "back", rows);

// No name yet: the platform word, never the raw device id.
rows = view({
  records: [{ id: "raw-id-123", name: "", kind: "desktop", role: "archive", created: 1, member: "phone" }],
  peers: [], links: new Map(), memberIds: members, removedIds: removed, me,
});
check("an unnamed device shows its platform, not its id", rows.length === 1 && rows[0].name === "데스크톱", rows);

// A connected peer whose record has not arrived is one row; when the record
// arrives it joins that row instead of adding another.
const peer = { device: "p1", name: "New phone", kind: "web", role: "cache", path: "relay", sync: "in_sync", transfers: [{ id: "x" }] };
rows = view({ records: [], peers: [peer], links: new Map(), memberIds: members, removedIds: removed, me });
check("peer without a record: one row", rows.length === 1 && rows[0].id === "p1" && rows[0].connected && rows[0].transfers.length === 1, rows);
rows = view({
  records: [{ id: "p1", name: "New phone", kind: "web", role: "cache", created: 9, member: "phone" }],
  peers: [peer], links: new Map([["p1", { connected: true, path: "relay", sync: "in_sync", transfers: [{ id: "x" }] }]]),
  memberIds: members, removedIds: removed, me,
});
check("its record joins the same row", rows.length === 1 && rows[0].id === "p1" && rows[0].member === "phone", rows);

// Temporary devices (the public-PC mode): "모두 연결 끊기" is offered only for those connected over 12 hours ago and not now.
const H = 3600 * 1000, NOW = 100 * H;
const pc = (id, temp, extra = {}) => ({ id, name: "Chrome · Windows", kind: "web", role: "cache", created: 1, member: id, ...(temp === null ? {} : { temp }), ...extra });
rows = view({
  records: [
    pc("t-old1", NOW - 13 * H),
    pc("t-old2", NOW - 48 * H),
    pc("t-edge", NOW - 12 * H),
    pc("t-new", NOW - H),
    pc("t-online", NOW - 48 * H),
    pc("t-out", NOW - 48 * H), // not a member of this epoch: nothing to disconnect
    pc("t-gone", NOW - 48 * H),
    pc("old-format", null), // a record written before the field existed
    pc("zero", 0),
    // A rotated temporary device: the newer record has not got the mark.
    { ...pc("rot-a", NOW - 20 * H), member: "t-rot", created: 1 },
    { ...pc("rot-b", null), member: "t-rot", created: 2 },
  ],
  peers: [], links: new Map([["t-online", { connected: true, path: "relay", sync: "in_sync", transfers: [] }]]),
  memberIds: new Set(["me", "t-old1", "t-old2", "t-edge", "t-new", "t-online", "old-format", "zero", "t-rot"]),
  removedIds: new Set(["t-gone"]), me,
});
const of = (m) => rows.find((r) => r.member === m);
check("temp: the row carries when it connected", of("t-old1").temp === NOW - 13 * H && of("t-new").temp === NOW - H, rows);
check("temp: a record without the field (or 0) is an ordinary device", of("old-format").temp === 0 && of("zero").temp === 0 && of("old-format").canDisconnect, rows);
check("temp: any record of the member marks the row", of("t-rot").temp === NOW - 20 * H, rows);
const stale = (list, now) => JSON.parse(JSON.stringify(ctx.staleTempDevices(list, now))).map((r) => r.member).sort();
check("offered: temporary, over 12 hours, offline, a member", JSON.stringify(stale(rows, NOW)) === JSON.stringify(["t-old1", "t-old2", "t-rot"]), stale(rows, NOW));
check("not offered at exactly 12 hours; offered just after", stale(rows, NOW + 1).includes("t-edge") && !stale(rows, NOW).includes("t-edge"), stale(rows, NOW + 1));
rows = view({ records: [pc("t-old1", NOW - 48 * H)], peers: [], links: new Map(), memberIds: new Set(["me", "t-old1"]), removedIds: null, removing: true, me });
check("not offered while a membership change is in progress", stale(rows, NOW).length === 0, rows);
rows = view({ records: [{ ...pc("desk-new", NOW - 48 * H), member: "me" }], peers: [], links: new Map(), memberIds: members, removedIds: null, me });
check("never this device", rows[0].this && rows[0].temp > 0 && stale(rows, NOW).length === 0, rows);

// After a 연결 끊기 the members that have not taken the new key (no record under an id of this device's epoch).
check("ids: the epoch of a replica id, as core id_label", JSON.stringify(["abc", "abc01_fpfp", "abc012", "abc01_", "abc00", "0ab"].map((x) => ctx.deviceIdEpoch(x))) === JSON.stringify([[0, ""], [1, "fpfp"], [12, ""], [0, ""], [0, ""], [0, ""]]));
rows = view({
  records: [
    { id: "desknew01_fpfp", name: "My PC", kind: "desktop", role: "archive", created: 1, member: "me" },
    { id: "phoneold", name: "Phone", kind: "web", role: "cache", created: 1, member: "phone" },
    { id: "phonenew01_fpfp", name: "Phone", kind: "web", role: "cache", created: 2, member: "phone" },
    { id: "laptop", name: "Laptop", kind: "desktop", role: "archive", created: 3, member: "offline" },
    { id: "laptop01_other", name: "Laptop 2", kind: "desktop", role: "archive", created: 4, member: "old" }, // another branch's epoch 1
    { id: "restored", name: "Restored", kind: "desktop", role: "archive", created: 5, member: "outsider" },
  ],
  peers: [], links: new Map(), memberIds: members, removedIds: removed, me: { ...me, id: "desknew01_fpfp" },
});
const behind = rows.filter((r) => r.behind).map((r) => r.member).sort();
check("behind: members with no record of this epoch; never this device, nor a non-member", JSON.stringify(behind) === JSON.stringify(["offline", "old"]), rows);
rows = view({ records: [{ id: "phoneold", name: "Phone", kind: "web", role: "cache", created: 1, member: "phone" }], peers: [], links: new Map(), memberIds: members, removedIds: removed, me });
check("behind: never in epoch 0", rows.every((r) => !r.behind), rows);

console.log(failed ? `\n${failed} FAILED` : "\nall passed");
process.exit(failed ? 1 : 0);