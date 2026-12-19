//! Checks GitHub as if this were version ARG: `cargo run -p updater --example check -- 2.0.0-alpha.1`
fn main() {
    let current = std::env::args().nth(1).unwrap_or_else(|| "0.0.0".into());
    match updater::check(&updater::agent(), &current) {
        Ok(Some(r)) => println!("{current} -> {} {:?}", r.version, r.installer),
        Ok(None) => println!("{current}: up to date"),
        Err(e) => println!("{current}: {e}"),
    }
}
