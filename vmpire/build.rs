//! vmpire-login alone uses PAM. By the library's own name: the packages with
//! its headers are not needed to build VMpire.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-link-arg-bin=vmpire-login=-l:libpam.so.0");
}
