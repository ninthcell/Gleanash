//! The core's Digest is exchanged between peers (hello, full reconcile): it
//! must never change. Fixed vectors, taken from the server-era
//! `shared::sync::Digest` the algorithm was copied from.

#[test]
fn digest_is_bit_identical_to_the_server_era_one() {
    let samples = [
        ("", "811c9dc59e3779b9"),
        ("a", "e40c292cd58629b7"),
        ("i{\"id\":\"x\",\"rev\":1,\"v\":\"Q2lwaGVy\"}", "b6776d8686eb4512"),
        ("n내 라이브러리", "32ea9fbb0dbe184e"),
        ("f😀\u{0}\u{ffff}", "d7c1528950f9a942"),
    ];
    for (s, hex) in samples {
        assert_eq!(gleanash_core::Digest::of(s).hex(), hex, "{s:?}");
    }
}
