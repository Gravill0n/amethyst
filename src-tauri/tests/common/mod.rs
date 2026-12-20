use std::path::PathBuf;

/// Extracted Emerald 2.1.1 pack from `AMETHYST_EMERALD_PACK`. Panics when unset: the tests that
/// call this are `#[ignore]`d, so they only run when asked for (`-- --include-ignored`).
pub fn emerald_pack() -> PathBuf {
    std::env::var_os("AMETHYST_EMERALD_PACK")
        .map(PathBuf::from)
        .expect("set AMETHYST_EMERALD_PACK=<extracted Emerald 2.1.1 dir> to run the pack tests")
}
