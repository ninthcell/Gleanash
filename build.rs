fn main() {
    // Build-time defaults of the sync settings (src/sync.rs).
    println!("cargo:rerun-if-env-changed=GLEANASH_RELAY");
    println!("cargo:rerun-if-env-changed=GLEANASH_WEB_ORIGIN");
    // The desktop update (src/update.rs): this exe's release number and the manifest's address.
    println!("cargo:rerun-if-env-changed=GLEANASH_RELEASE_SEQ");
    println!("cargo:rerun-if-env-changed=GLEANASH_UPDATE_URL");
}
