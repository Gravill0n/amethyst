mod common;

use amethyst::pack::Pack;

#[test]
fn emerald_opens_with_three_ap_variants() {
    let Some(dir) = common::emerald_pack() else {
        return;
    };
    let pack = Pack::open(&dir).unwrap();
    assert_eq!(pack.manifest.package_uid, "ap_emerald");
    let ap = pack.manifest.variants.iter().filter(|v| v.is_ap()).count();
    assert_eq!(ap, 3);
    assert_eq!(pack.variant, "standard");
    assert!(pack.matches_game("Pokemon Emerald"));
}
