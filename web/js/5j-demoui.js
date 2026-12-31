// ------------------------------------------------------------------ the demo scrapbook on screen
// What the demo (1b-session.js `startDemo`) shows around its entries: the "Demo" pill, the band under the header, the start
// dialog that says what works and what does not, the end ("end the demo" in place of "log out") and the one question before
// the tab goes when a picture was added. What the demo hides is decided where it is drawn (`DS.isDemo()` in 2-main.js, 5f-tabs.js,
// 5g-safety.js, 5c-install.js). The iPhone app shows the same around its backend's demo, in words that name no tab.
const DEMO_UI = { added: false, on: false };

/** The pill that stands where the sync status line would (the demo has none). */
const demoPillHtml = () => `<span class="d-demo" id="demo-pill" title="${esc(t("데모 스크랩북은 닫으면 지워집니다"))}">${t("데모")}</span>`;

/** The band under the header: what this is, where to get the app, the link that opens the start dialog again. */
function demoBandHtml() {
  if (!DS.isDemo()) return "";
  return `<div class="demo-band" id="demo-band" role="note"><p>${esc(NATIVE() ? t("데모 스크랩북입니다. 끝내면 사라집니다.") : t("데모 스크랩북입니다. 탭을 닫으면 사라집니다."))}</p>
    <div class="demo-links">${NATIVE() ? "" : windowsGetHtml(" sm")}<button class="demo-link st" type="button" id="demo-what">${esc(t("데모에서 되는 것"))}</button></div></div>`;
}
function bindDemoBand() {
  const b = document.getElementById("demo-what");
  if (b) b.onclick = () => demoIntro();
}

/** The demo is on screen (6-boot.js `enterLibrary`): the start dialog, every time, and the question before the tab goes. */
function demoUiStart() {
  if (!DEMO_UI.on) { DEMO_UI.on = true; addEventListener("beforeunload", demoAsk); }
  demoIntro();
}
/** The demo ends (1b-session.js `endDemo`): the browser's own question is not wanted for a page that leaves on purpose. */
function demoUiStop() {
  DEMO_UI.on = false;
  removeEventListener("beforeunload", demoAsk);
}
/** A picture was added to the demo (the data source's `addFile`): leaving it now loses the picture, so ask once. */
function demoNoteAdded() { DEMO_UI.added = true; }
/** Reload, close or leave: the pictures added here go with the tab (the same question as 1a-publicpc.js `publicPcAsk`). */
function demoAsk(e) {
  if (NATIVE() || !L.demo || !DEMO_UI.added) return;
  e.preventDefault();
  e.returnValue = "";
}

/**
 * The start dialog: what works and what does not. Opens at every start of the demo (the demo keeps nothing, so there is no
 * "do not show again"), closes by its button, Esc, back and the outside (the layer rules of docs), and the
 * first focus is on its button. Nothing in it waits for the entries: they are filled behind it.
 */
function demoIntro() {
  if (!DS.isDemo() || document.getElementById("demo-intro")) return null;
  const app = NATIVE();
  const sh = openSheet(`<div class="dialog demo-intro"><span class="dlg-ic">${ico("image")}</span><h3>${t("데모 스크랩북")}</h3>
    <section class="demo-yes" aria-labelledby="demo-yes-h"><h4 id="demo-yes-h">${ico("check")}${t("되는 것")}</h4><ul>
      <li>${t("둘러보기와 검색 (폴더·태그·별점·색)")}</li><li>${t("사진·영상 크게 보기")}</li><li>${t("무드보드")}</li><li>${t("이름·태그·폴더 편집")}</li><li>${t("내 사진 붙여넣기·추가")}</li></ul></section>
    <section class="demo-no" aria-labelledby="demo-no-h"><h4 id="demo-no-h">${ico("close")}${t("안 되는 것")}</h4><ul>
      <li>${t("다른 기기와 연결·동기화")}</li><li>${app ? t("저장 (데모를 끝내면 모두 사라집니다)") : t("저장 (탭을 닫거나 새로 고치면 모두 사라집니다)")}</li>${app ? "" : `<li>${t("비밀번호와 잠금 폴더")}</li>`}</ul></section>
    <p class="body-text demo-get">${app ? t("내 스크랩북은 데모를 끝낸 뒤 첫 화면에서 만들거나 연결합니다.") : t("내 스크랩북은 Windows용 Gleanash에서 만들고, 이 브라우저와 휴대폰을 연결합니다.")}</p>${app ? "" : windowsGetHtml(" sm")}
    <div class="actions"><button class="btn primary st" type="button" id="demo-go">${t("둘러보기 시작")}</button></div></div>`,
  null, { cls: "dlg", label: t("데모 스크랩북") });
  sh.id = "demo-intro";
  $("#demo-go", sh).onclick = () => closeTop();
  setTimeout(() => { const b = $("#demo-go", sh); if (b && sh.isConnected) b.focus({ preventScroll: true }); }, 50);
  return sh;
}

/** "End the demo" (the demo's "log out", also the more sheet's last row): asks only when a picture would be lost. */
async function demoEndAsk() {
  closeAll();
  if (DEMO_UI.added) {
    await new Promise((r) => setTimeout(r, 300)); // the layers settle before the next one opens
    const ok = await askConfirm({ title: t("데모 끝내기"), body: t("이 데모에 추가한 사진은 사라지고 되찾을 수 없습니다."), ok: t("데모 끝내기"), danger: true });
    if (!ok) return;
  }
  DS.endDemo();
}
