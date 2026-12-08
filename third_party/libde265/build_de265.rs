//! Compiles the bundled libde265 (HEVC decoder) as a static library.
//! Used by Shear's build.rs (and by test harnesses on Linux).
use std::path::Path;

pub fn build(root: &Path) {
    let src = root.join("libde265");
    let target = std::env::var("TARGET").unwrap_or_default();
    let windows = target.contains("windows");
    let msvc = target.contains("msvc");
    let x86 = target.starts_with("x86_64") || target.starts_with("i686");

    let mut files: Vec<_> = std::fs::read_dir(&src)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "cc"))
        // The encoder API isn't needed.
        .filter(|p| p.file_name().is_some_and(|n| n != "en265.cc"))
        .collect();
    files.sort();

    let base = |b: &mut cc::Build| {
        b.cpp(true)
            .include(root)
            .include(&src)
            .define("LIBDE265_STATIC_BUILD", None)
            .define("HAVE_STDINT_H", None)
            .warnings(false)
            .opt_level(3);
        if msvc {
            b.flag("/EHsc").flag("/std:c++14");
        } else {
            b.flag("-std=c++11").flag("-fno-strict-aliasing");
        }
        if !windows {
            b.define("HAVE_POSIX_MEMALIGN", None).define("HAVE_ALLOCA_H", None);
        }
        if x86 {
            b.define("HAVE_SSE4_1", None);
        }
    };

    let mut b = cc::Build::new();
    base(&mut b);
    b.files(&files);
    if windows {
        b.file(root.join("extra/win32cond.c"));
        b.include(root.join("extra"));
    }
    if windows && !msvc {
        // MinGW: link libstdc++ statically (no DLL next to shear.exe).
        b.cpp_link_stdlib(None);
    }
    if x86 {
        b.file(src.join("x86/sse.cc"));
    }
    // The main library first, then the SSE kernels it calls (link order).
    b.compile("de265");
    if x86 {
        // SSE4.1 kernels; the decoder only calls them when the CPU has SSE4.1.
        let mut s = cc::Build::new();
        base(&mut s);
        s.file(src.join("x86/sse-motion.cc")).file(src.join("x86/sse-dct.cc"));
        if !msvc {
            s.flag("-msse4.1");
        }
        if windows && !msvc {
            s.cpp_link_stdlib(None);
        }
        s.compile("de265_sse");
    }
    if windows && !msvc {
        println!("cargo:rustc-link-lib=static=stdc++");
    }
    println!("cargo:rerun-if-changed={}", root.display());
}
