//! Embeds the built Svelte 5 explorer (`web/build`) when present, or a minimal
//! fallback page when building Rust crates without Node.

fn main() {
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let web = manifest.join("../../web/build");
    if web.join("index.html").exists() {
        println!("cargo:rerun-if-changed=../../web/build");
        memory_serve::load_directory_with_embed("../../web/build", true);
    } else {
        println!("cargo:rerun-if-changed=../../web");
        let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("web-placeholder");
        std::fs::create_dir_all(&out).expect("create web-placeholder dir");
        std::fs::write(
            out.join("index.html"),
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Cadastrum</title></head><body><p>Cadastrum Web Explorer assets were not built into this binary. Build with <code>npm --prefix web run build</code> and rebuild.</p></body></html>",
        )
        .expect("write placeholder index.html");
        memory_serve::load_directory_with_embed(out, true);
    }
}
