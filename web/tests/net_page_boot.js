"use strict";
// Events go to the orchestrator through the DevTools binding __ev (added before load).
// The handshake's ML-KEM is in the shared Rust wasm module (P-384 is Web Crypto);
// load it before the driver starts.
(async () => {
  try {
    await HCore.load("/assets/core.wasm");
  } catch (e) {
    __ev(JSON.stringify({ ev: "driver_error", error: "core.wasm: " + e.message }));
    return;
  }
  window.drive = makeDriver(HNet, (e) => { try { __ev(JSON.stringify(e)); } catch (_) { console.log(JSON.stringify(e)); } });
  window.ready = true;
})();
// Anything the Content-Security-Policy blocks fails the suite.
addEventListener("securitypolicyviolation", (e) => __ev(JSON.stringify({ ev: "driver_error", error: `CSP blocked ${e.violatedDirective} ${e.blockedURI}` })));
