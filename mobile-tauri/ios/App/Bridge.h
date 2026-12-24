// The functions Rust (mobile-tauri/src/app.rs) and Swift call on each other. All plain C.
#ifndef GLEANASH_BRIDGE_H
#define GLEANASH_BRIDGE_H

#include <stdbool.h>
#include <stdint.h>

// Rust, called from here.

/// The app: runs until the process ends.
void gleanash_main(void);
/// The app left the screen; `task` is the background time it was given.
void gl_background(uint64_t task);
/// The background time is over.
void gl_hurry(void);
/// The app comes back to the screen.
void gl_foreground(void);
/// The app ends.
void gl_terminate(void);
/// The share extension put something into the inbox.
void gl_shared(void);
/// The page, or a frame in it, asked for a new window at `address`.
void gl_new_window(const char *address);
/// The share sheet `token` is closed; `shared`: the files went somewhere.
void gl_share_done(uint64_t token, bool shared);

#endif
