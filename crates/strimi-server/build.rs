/// The web app is built into the program, so a new build of it means a new program.
fn main() {
    println!("cargo::rerun-if-changed=../../apps/web/dist");
    println!("cargo::rerun-if-changed=build.rs");
}
