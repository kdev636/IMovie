//! Compiles the C media layer and links it against FFmpeg's libav* libraries,
//! located through pkg-config.

use std::path::PathBuf;

const LIBS: [&str; 4] = ["libavformat", "libavcodec", "libavutil", "libswscale"];

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let native = manifest.join("../../native");
    let source = native.join("clipwright_media.c");

    let mut build = cc::Build::new();
    build
        .file(&source)
        .include(&native)
        .warnings(true)
        .flag_if_supported("-std=c11");

    for lib in LIBS {
        match pkg_config::Config::new().probe(lib) {
            Ok(found) => {
                for path in found.include_paths {
                    build.include(path);
                }
            }
            Err(err) => panic!(
                "Clipwright needs the FFmpeg development package ({lib}). \
                 On Debian/Ubuntu: sudo apt install libavformat-dev libavcodec-dev \
                 libavutil-dev libswscale-dev. pkg-config said: {err}"
            ),
        }
    }
    build.compile("clipwright_media");

    // Linking directives for the FFmpeg libraries.
    for lib in LIBS {
        pkg_config::Config::new()
            .probe(lib)
            .expect("already probed above");
    }

    println!("cargo:rerun-if-changed={}", source.display());
    println!(
        "cargo:rerun-if-changed={}",
        native.join("clipwright_media.h").display()
    );
}
