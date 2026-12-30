fn main() {
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .flag_if_supported("/std:c++latest")
        .flag_if_supported("/utf-8")
        .flag_if_supported("/permissive-")
        .flag_if_supported("/Zc:__cplusplus")
        .flag_if_supported("/EHsc")
        .flag_if_supported("-std=c++23")
        .define("UNICODE", None)
        .define("_UNICODE", None)
        .define("NOMINMAX", None)
        .include("vendor/anitomy/include")
        .include("vendor/anisthesia/include")
        .include("cpp")
        .file("vendor/anisthesia/src/matroska.cpp")
        .file("vendor/anisthesia/src/player.cpp")
        .file("vendor/anisthesia/src/util.cpp")
        .file("cpp/tora_ffi.cpp");

    // Apple's C++ library has no `std::views::adjacent` / `enumerate`, which Anitomy needs. A macOS build
    // leaves the parser out: filenames then parse to nothing. Enough for the native UI prototype, which
    // never parses one; not for a release. TORA_ANITOMY=1 / 0 forces it in / out.
    let macos = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "macos");
    let anitomy = std::env::var("TORA_ANITOMY").map_or(!macos, |v| v != "0");
    if !anitomy {
        build.define("TORA_NO_ANITOMY", None);
        println!("cargo:warning=built without Anitomy: filenames are not parsed (TORA_ANITOMY=1 to include it)");
    }
    println!("cargo:rerun-if-env-changed=TORA_ANITOMY");

    #[cfg(target_os = "windows")]
    {
        build
            .file("vendor/anisthesia/src/win_open_files.cpp")
            .file("vendor/anisthesia/src/win_platform.cpp")
            .file("vendor/anisthesia/src/win_strategies.cpp")
            .file("vendor/anisthesia/src/win_ui_automation.cpp")
            .file("vendor/anisthesia/src/win_util.cpp")
            .file("vendor/anisthesia/src/win_windows.cpp");
    }

    build.compile("tora_cpp_ffi");

    #[cfg(target_os = "windows")]
    {
        println!("cargo:rustc-link-lib=user32");
        println!("cargo:rustc-link-lib=ole32");
        println!("cargo:rustc-link-lib=oleaut32");
        println!("cargo:rustc-link-lib=uuid");
    }

    println!("cargo:rerun-if-changed=cpp/tora_ffi.h");
    println!("cargo:rerun-if-changed=cpp/tora_ffi.cpp");
    // The vendored libraries are header-only: a sync must rebuild the FFI (a directory is watched whole)
    println!("cargo:rerun-if-changed=vendor/anitomy/include");
    println!("cargo:rerun-if-changed=vendor/anisthesia/include");
    println!("cargo:rerun-if-changed=vendor/anisthesia/data/players.anisthesia");
    println!("cargo:rerun-if-changed=vendor/anime-relations/anime-relations.txt");

    tauri_build::build()
}
