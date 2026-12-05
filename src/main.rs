#[cfg(unix)]
fn main() {
    kitty_preview::cli_main();
}

#[cfg(not(unix))]
fn main() {
    eprintln!("kitty-preview: the lf CLI requires Unix; use the library on this platform");
    std::process::exit(1);
}
