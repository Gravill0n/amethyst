use std::path::PathBuf;

/// Extracted Emerald 2.1.1 pack from `AMETHYST_EMERALD_PACK`, or `None` (prints SKIPPED).
pub fn emerald_pack() -> Option<PathBuf> {
    let p = std::env::var_os("AMETHYST_EMERALD_PACK").map(PathBuf::from);
    if p.is_none() {
        println!("SKIPPED: set AMETHYST_EMERALD_PACK=<extracted Emerald 2.1.1 dir>");
    }
    p
}
