use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets/tracktoast.ico");
    println!("cargo:rerun-if-changed=assets/tracktoast.rc");
    println!("cargo:rerun-if-changed=assets/tracktoast.manifest");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let target = env::var("TARGET").expect("target");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("out dir"));
    let result = if target.ends_with("msvc") {
        let res = out.join("tracktoast.res");
        let rc = env::var_os("RC").unwrap_or_else(|| "rc.exe".into());
        let status = Command::new(rc)
            .arg("/nologo")
            .arg(format!("/fo{}", res.display()))
            .arg("assets/tracktoast.rc")
            .status()
            .expect("Windows SDK resource compiler (rc.exe); run from Developer PowerShell for VS");
        assert!(status.success(), "resource compilation failed");
        res
    } else {
        let obj = out.join("tracktoast-icon.o");
        let windres = env::var_os("WINDRES").unwrap_or_else(|| {
            let arch = target.split('-').next().expect("arch");
            format!("{arch}-w64-mingw32-windres").into()
        });
        let status = Command::new(windres)
            .args(["-i", "assets/tracktoast.rc", "-o"])
            .arg(&obj)
            .status()
            .expect("windres (set WINDRES to the toolchain's resource compiler)");
        assert!(status.success(), "resource compilation failed");
        obj
    };
    println!("cargo:rustc-link-arg-bin=tracktoast={}", result.display());
}
