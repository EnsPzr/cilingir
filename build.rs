//! vendor/ntfs-3g.tar.gz'yi doğrular, açar ve libntfs-3g + mkntfs'i statik derler.
use std::{env, path::PathBuf, process::Command};
const VER: &str = "2026.12.17";
const SHA: &str = "ef5265214fb71bcd3afebc03f6b2da613431d15c6500c3135a2dcf45591e026a";

fn main() {
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-changed=vendor/ntfs-3g.tar.gz");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let tar = "vendor/ntfs-3g.tar.gz";
    let sum = Command::new("shasum").args(["-a", "256", tar]).output().expect("shasum");
    assert!(sum.stdout.starts_with(SHA.as_bytes()), "{tar}: SHA-256 uyuşmuyor");
    assert!(Command::new("tar").args(["xzf", tar, "-C"]).arg(&out).status().unwrap().success());
    let n = out.join(format!("ntfs-3g-{VER}"));
    let base = || {
        let mut c = cc::Build::new();
        c.include("csrc").include(n.join("include/ntfs-3g"))
            .define("HAVE_CONFIG_H", None).define("_DARWIN_C_SOURCE", None)
            .opt_level(2).flag("-mmacosx-version-min=14.0");
        c
    };
    let mut lib = base();
    lib.warnings(false).flag("-w");
    for f in std::fs::read_dir(n.join("libntfs-3g")).unwrap() {
        let p = f.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        // Aygıt katmanı src/macio.rs'dedir.
        if name.ends_with(".c") && name != "unix_io.c" && name != "win32_io.c" { lib.file(p); }
    }
    lib.compile("ntfs3g");
    let mut mk = base();
    mk.warnings(false).flag("-w").define("main", "mkntfs_main");
    for f in ["attrdef", "boot", "sd", "mkntfs", "utils"] { mk.file(n.join(format!("ntfsprogs/{f}.c"))); }
    mk.compile("mkntfs");
    base().warnings(true).file("csrc/shim.c").compile("shim");
}
