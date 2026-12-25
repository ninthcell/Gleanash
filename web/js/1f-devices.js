// ------------------------------------------------------------------ the device list as logical devices
// A `d` record is per device id, and device
// ids rotate (unclean close, copy/restore, rekey, duplicate id), so a physical
// device can have several live records. The screen must show one row per
// logical device (the member id), keep offline devices, and hide only members
// a rekey on this device's path removed (a user's 연결 끊기). Records without
// a member id cannot be attributed: they stay one row per device id.
//
// deviceListView(o) is pure (no globals):
//   records: [{id, name, kind, role, created, temp, member, by}]
//   peers:   [{device, name, kind, role, path, sync, transfers}] (connected now)
//   links:   Map device id -> {connected, path, sync, transfers}
//   memberIds: Set of the current epoch's member ids, or null when unknown
//   removedIds: Set of member ids removed on this device's path, or null
//   me:      {id, member, kind, role, name} of this device
//   removing: a membership change is in progress (no 연결 끊기 buttons)
// Returns rows for 5f-tabs.js's deviceRowHtml (`current`: a member of the current epoch; `temp`: a temporary device of the
// public-PC mode, when it connected in ms, else 0).
/**
 * The key epoch a replica id was made in: [n, fingerprint] (`<base>0<n>_<fp>`; core `id_label`, the same rules), [0, ""]
 * for epoch 0 or an id that does not parse.
 */
function deviceIdEpoch(id) {
  const i = String(id || "").indexOf("0");
  if (i <= 0) return [0, ""];
  const tag = id.slice(i + 1), u = tag.indexOf("_");
  const num = u < 0 ? tag : tag.slice(0, u), fp = u < 0 ? "" : tag.slice(u + 1);
  if (u >= 0 && !fp) return [0, ""];
  if (!/^[1-9][0-9]*$/.test(num)) return [0, ""];
  return [+num, fp];
}
/** A device's platform as a user-facing word (never a raw id). */
function deviceKindLabel(kind) {
  if (kind === "ios") return "iOS";
  const ko = kind === "desktop" ? "데스크톱" : kind === "web" ? "웹" : "기기";
  return typeof t === "function" ? t(ko) : ko;
}
/** The name to show for a device row: its name, else its platform. */
function deviceDisplayName(d) {
  return (d && d.name) || deviceKindLabel(d && d.kind);
}
function deviceListView(o) {
  const records = (o.records || []).filter((r) => r && r.id);
  const peers = (o.peers || []).filter((p) => p && p.device);
  const links = o.links || new Map();
  const me = o.me || {};
  const fallbackName = o.fallbackName || deviceKindLabel;
  const selfKey = me.member ? `m:${me.member}` : `d:${me.id}`;
  const keyOf = (r) => (r.id === me.id ? selfKey : r.member ? `m:${r.member}` : `d:${r.id}`);
  const groups = new Map();
  const group = (key) => {
    let g = groups.get(key);
    if (!g) { g = { key, records: [], peers: [] }; groups.set(key, g); }
    return g;
  };
  for (const r of records) group(keyOf(r)).records.push(r);
  for (const p of peers) {
    const r = records.find((x) => x.id === p.device);
    if (r) group(keyOf(r)).peers.push(p);
    else if (p.device !== me.id) group(`d:${p.device}`).peers.push(p);
  }
  const connectedLink = (id) => {
    const l = links.get(id);
    return l && l.connected ? l : null;
  };
  // After a 연결 끊기 this device's id is of the new key epoch; a member with no record under an id of that epoch has
  // not taken the new key yet (a device moves its record to a new id when it follows, 1e-member.js `moveDevice`).
  const [myN, myFp] = deviceIdEpoch(me.id);
  const out = [];
  for (const g of groups.values()) {
    const self = g.key === selfKey;
    // A member is hidden only when a rekey on this device's path removed it
    // and it is not a current member again (re-admitted). Offline members,
    // records without a member, and not-yet-admitted devices stay visible.
    let rep = null;
    if (self) {
      const mine = g.records.filter((r) => r.id === me.id || !me.member || r.member === me.member);
      rep = mine.find((r) => r.id === me.id && r.kind === me.kind)
        || mine.find((r) => r.kind === me.kind)
        || mine.find((r) => r.id === me.id)
        || mine.slice().sort((a, b) => (b.created || 0) - (a.created || 0))[0]
        || g.records[0];
    } else {
      rep = g.records.find((r) => connectedLink(r.id))
        || g.records.slice().sort((a, b) => (b.created || 0) - (a.created || 0))[0];
    }
    const peer = g.peers[0];
    if (!rep && peer) rep = { id: peer.device, name: peer.name || fallbackName(peer.kind), kind: peer.kind, role: peer.role, created: 0, member: null, by: "" };
    if (!rep) continue;
    const member = self ? (me.member || rep.member || null) : (rep.member || null);
    if (!self && member && o.removedIds && o.removedIds.has(member) && !(o.memberIds && o.memberIds.has(member))) continue;
    let link = connectedLink(rep.id);
    if (!link) {
      for (const r of g.records) {
        link = connectedLink(r.id);
        if (link) break;
      }
    }
    if (!link && peer) link = { connected: true, path: peer.path, sync: peer.sync, transfers: peer.transfers || [] };
    out.push({
      id: self ? me.id : rep.id,
      name: self ? (rep.name || me.name || fallbackName(me.kind)) : (rep.name || fallbackName(rep.kind)),
      kind: self ? me.kind : rep.kind,
      role: self ? (rep.role || me.role) : rep.role,
      this: self,
      created: rep.created || 0,
      // Any of its records: a temporary identity is never an ordinary device.
      temp: g.records.reduce((at, r) => Math.max(at, r.temp || 0), 0),
      member: member || null,
      by: self ? "" : (rep.by || (g.records.find((r) => r.by) || {}).by || ""),
      canDisconnect: !self && !!member && !!o.memberIds && o.memberIds.has(member) && !o.removing,
      // A member of the current epoch (this device always is): what the relay's per-room connection cap is counted against
      // (5d-devices.js). With no member list known (epoch 0) every row counts.
      current: self || !o.memberIds || (!!member && o.memberIds.has(member)),
      // A current member none of whose records is of this device's key epoch (epoch 0: never).
      behind: !self && myN > 0 && !!member && !!o.memberIds && o.memberIds.has(member)
        && !g.records.some((r) => { const [n, fp] = deviceIdEpoch(r.id); return n === myN && fp === myFp; }),
      connected: !!link,
      path: link ? link.path || "" : "",
      sync: link ? link.sync || "" : "",
      transfers: link ? link.transfers || [] : [],
    });
  }
  out.sort((a, b) => (b.this - a.this) || (a.created - b.created) || a.name.localeCompare(b.name));
  return out;
}
/** A temporary device connected longer ago than this is offered for 연결 끊기. */
const TEMP_STALE_MS = 12 * 3600 * 1000;
/** The rows to offer "모두 연결 끊기" for: temporary, connected over 12 hours ago, not connected now, and 연결 끊기 possible. */
function staleTempDevices(rows, now) {
  return (rows || []).filter((d) => d.temp && d.canDisconnect && !d.connected && now - d.temp > TEMP_STALE_MS);
}