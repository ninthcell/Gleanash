// ------------------------------------------------------------------ 다툼: devices disconnected each other
// `DS.member().contested`: [{at, sides: [{doc, member, name, open, this}], on, answered}], answered with
// `DS.answerContest(at.id || "", doc)`; both apps. A device still at the contested epoch (`on` null) is asked in
// a dialog and syncs no records until it answers. A device already on one side (`on`) is told in a band over the
// library, with "keep" and "switch to the other side"; the device list keeps the way to switch afterwards.

/** The contests the screen can act on: none while the device is removed or following. */
function contestList() {
  const m = DS.member();
  if (m.state === "removed" || m.state === "following") return [];
  return m.contested || [];
}
/** The question this device is stopped at (no side taken, one can be), or null. */
const contestAsking = () => contestList().find((c) => !c.on && c.sides.some((s) => s.open)) || null;
/** What the band says: the question, else the first contest passed that the user has not answered, else null. */
const contestPending = () => contestAsking() || contestList().find((c) => c.on && !c.answered) || null;

/** A side's device as the screen names it: "(이 기기)" for mine, part of the member id when two names are equal. */
function contestName(c, s) {
  const name = c.sides.some((x) => x !== s && x.name === s.name) ? `${s.name} · ${s.member.slice(0, 4)}` : s.name;
  return s.this ? t("{0} (이 기기)", name) : name;
}
function contestHeadline(c) {
  const names = c.sides.map((s) => contestName(c, s));
  return names.length === 2 ? t("{0}와(과) {1}이(가) 서로의 연결을 끊었습니다", names[0], names[1]) : t("여러 기기가 서로의 연결을 끊었습니다: {0}", names.join(", "));
}
const contestWarning = () => t("지금 손에 있는 기기 쪽을 고르세요. 잃어버린 기기 쪽을 고르면 그 기기가 앞으로의 기록을 읽습니다.");

// ---------------------------------------------------- when a device was last connected (shown with each side)
// Member id → time, kept by this screen: "log out" clears it with the other view settings.
let contestSeenAt = 0;
function contestSeenMap() {
  try { return JSON.parse(localStorage.getItem("memberSeen") || "{}") || {}; } catch (_) { return {}; }
}
/** Remember the devices connected now (at most every 10 s: called on every status change). */
function contestSeen() {
  const now = Date.now();
  if (!DS.ready() || now - contestSeenAt < 10000) return;
  const here = DS.devices().filter((d) => d.connected && d.member && !d.this);
  if (!here.length) return;
  contestSeenAt = now;
  const seen = contestSeenMap();
  for (const d of here) seen[d.member] = now;
  try { localStorage.setItem("memberSeen", JSON.stringify(seen)); } catch (_) { /* private mode */ }
}
/** When the side's device was last connected: "" when this screen cannot say. */
function contestWhen(s) {
  if (s.this) return "";
  if (DS.devices().some((d) => d.member === s.member && d.connected)) return t("지금 연결됨");
  const at = contestSeenMap()[s.member];
  return at ? t("마지막 연결: {0}", fmtDate(at)) : "";
}
/** The line under a side's button. "No record" only where it tells the sides apart. */
function contestSideNote(c, s) {
  const when = contestWhen(s) || (!s.this && c.sides.some((x) => contestWhen(x)) ? t("연결한 기록이 없습니다") : "");
  return [when, s.open ? "" : t("이 기기가 들어 있지 않아 고를 수 없습니다")].filter(Boolean).join(" · ");
}

// ---------------------------------------------------- answering
async function contestAnswer(c, doc) {
  try { await DS.answerContest(c.at.id || "", doc); } catch (e) { toast(e.message, "err"); }
  onMemberChanged();
}
/** "○○ 쪽으로 바꾸기" outside the question: say what it risks first. */
async function contestSwitch(c, s) {
  if (await askConfirm({ title: t("{0} 쪽으로 바꿀까요?", contestName(c, s)), body: contestWarning(), ok: t("바꾸기"), danger: true })) await contestAnswer(c, s.doc);
}

// ---------------------------------------------------- the notice (the band over the library and the device list)
/** One contest as a notice. The buttons name their contest and side; `bindContest` wires them. */
function contestNoticeHtml(c, id) {
  const btn = (act, label, s) => `<button class="btn sm st" data-contest="${act}" data-at="${esc(c.at.id || "")}"${s ? ` data-doc="${esc(s.doc)}"` : ""}>${esc(label)}</button>`;
  let sub, buttons = "";
  if (!c.on) {
    sub = t("고를 때까지 이 기기는 기록을 주고받지 않습니다.");
    buttons = btn("ask", t("고르기"));
  } else {
    const mine = c.sides.find((s) => s.doc === c.on);
    sub = mine ? t("이 기기는 {0} 쪽을 따릅니다", contestName(c, mine)) : "";
    if (!c.answered && mine && mine.open) buttons = btn("keep", t("이대로"), mine);
    buttons += c.sides.filter((s) => s.doc !== c.on && s.open).map((s) => btn("switch", t("{0} 쪽으로 바꾸기", contestName(c, s)), s)).join("");
  }
  return `<div class="notice ${c.on && c.answered ? "" : "warn"} contest-notice" ${id ? `id="${id}"` : ""} role="status">${ico("alert")}<div><b>${esc(contestHeadline(c))}</b><br>${esc(sub)}${buttons ? `<div class="actions">${buttons}</div>` : ""}</div></div>`;
}
function bindContest(root) {
  root.querySelectorAll("[data-contest]").forEach((b) => (b.onclick = () => {
    const c = contestList().find((x) => (x.at.id || "") === b.dataset.at);
    if (!c) return;
    const s = c.sides.find((x) => x.doc === b.dataset.doc);
    if (b.dataset.contest === "ask") openContestQuestion(c);
    else if (!s) return;
    else if (b.dataset.contest === "keep") contestAnswer(c, s.doc);
    else contestSwitch(c, s);
  }));
}
/** The device list's notices: the contest to answer, and the answered ones that can still be changed. */
function contestDevicesHtml() {
  return contestList().filter((c) => !c.on || !c.answered || c.sides.some((s) => s.doc !== c.on && s.open)).map((c) => contestNoticeHtml(c)).join("");
}
/** The band at the top of the content, in every view (put there again after each draw). */
function mountContestBand() {
  const content = $("#content");
  if (!content) return;
  let el = $("#member-contest", content);
  const c = contestPending();
  if (!c) { if (el) el.parentElement.remove(); return; }
  const html = contestNoticeHtml(c, "member-contest");
  if (el && el.parentElement.dataset.sig === html) return;
  const box = el ? el.parentElement : document.createElement("div");
  box.className = "contest-band";
  box.dataset.sig = html;
  box.innerHTML = html;
  if (!el) content.prepend(box);
  bindContest(box);
}

// ---------------------------------------------------- the question (a device that has not taken a side)
let contestSheet = null; // {sh, at, sig}
const contestAsked = new Set(); // epochs asked once in this window: "나중에" leaves the band
function contestQuestionHtml(c) {
  const sides = c.sides.map((s) => `<button class="btn st contest-side" data-doc="${esc(s.doc)}" data-member="${esc(s.member)}" ${s.open ? "" : "disabled"}><span>${esc(t("{0} 쪽 따르기", contestName(c, s)))}</span><small>${esc(contestSideNote(c, s))}</small></button>`).join("");
  return `<div class="dialog"><span class="dlg-ic warn">${ico("alert")}</span><h3>${esc(contestHeadline(c))}</h3>
    <p class="body-text"><b>${esc(t("어느 쪽을 따를까요?"))}</b> ${esc(contestWarning())}</p>
    <p class="body-text">${esc(t("고를 때까지 이 기기는 기록을 주고받지 않습니다."))}</p>
    <div class="stack">${sides}<button class="btn ghost st" id="contest-later">${t("나중에 고르기")}</button></div></div>`;
}
/** Draws the question's body, again when a side opened or a name arrived. */
function paintContestQuestion(c) {
  const q = contestSheet, sig = contestQuestionHtml(c);
  if (!q || q.sig === sig) return;
  q.sig = sig;
  const body = $(".contest-body", q.sh);
  body.innerHTML = sig;
  $("#contest-later", body).onclick = () => closeLayer(q.sh);
  body.querySelectorAll(".contest-side").forEach((b) => (b.onclick = async () => {
    body.querySelectorAll("button").forEach((x) => (x.disabled = true));
    closeLayer(q.sh);
    await contestAnswer(c, b.dataset.doc);
  }));
}
function openContestQuestion(c) {
  if (contestSheet) return;
  contestAsked.add(c.at.id || "");
  const sh = openSheet(`<div class="contest-body"></div>`, () => { contestSheet = null; }, { cls: "dlg", label: contestHeadline(c) });
  sh.id = "contest-dialog";
  contestSheet = { sh, at: c.at.id || "", sig: "" };
  paintContestQuestion(c);
}
/** The membership state changed, or the library was drawn: the band, and the question (opened once by itself). */
function contestUi() {
  if (!DS.ready() || !$("#content")) return;
  keepGridSteady(mountContestBand);
  const c = contestAsking();
  if (contestSheet) {
    if (c && (c.at.id || "") === contestSheet.at) paintContestQuestion(c);
    else closeLayer(contestSheet.sh); // answered elsewhere (another tab), or no longer a question
  } else if (c && !contestAsked.has(c.at.id || "")) {
    contestAsked.add(c.at.id || "");
    setTimeout(() => { const now = contestAsking(); if (now) openContestQuestion(now); }, 0); // not inside a draw
  }
}
