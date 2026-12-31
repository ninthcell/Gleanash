// The app is Rust (mobile-tauri/src/app.rs, `gleanash_main`), linked in as a static library; the Swift files beside this one
// are what it needs of UIKit.
#import "Bridge.h"

int main(int argc, char *argv[]) {
  gleanash_main();
  return 0;
}
