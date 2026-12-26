//! Turns `brand.env` into compile-time variables.

fn main() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../brand.env");
    println!("cargo:rerun-if-changed={file}");
    let text = std::fs::read_to_string(file).expect("brand.env");
    for line in text.lines().filter(|l| l.starts_with("BRAND_")) {
        println!("cargo:rustc-env={line}");
    }
}
