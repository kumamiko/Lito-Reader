use std::{env, path::PathBuf, process::Command};
fn main() {
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }
    for f in [
        "assets/windows.rc",
        "assets/reader.ico",
        "assets/reader.manifest",
    ] {
        println!("cargo:rerun-if-changed={f}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let msvc = env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc";
    let output = out.join(if msvc { "app.res" } else { "app.o" });
    let status = if msvc {
        Command::new("rc.exe")
            .args(["/nologo", "/fo"])
            .arg(&output)
            .arg("assets/windows.rc")
            .status()
    } else {
        let name = env::var("WINDRES").unwrap_or_else(|_| {
            if cfg!(windows) {
                "windres"
            } else {
                "x86_64-w64-mingw32-windres"
            }
            .to_string()
        });
        Command::new(name)
            .args(["-O", "coff", "-i", "assets/windows.rc", "-o"])
            .arg(&output)
            .status()
    };
    assert!(
        status
            .expect("Windows resource compiler required (rc or windres)")
            .success()
    );
    println!("cargo:rustc-link-arg-bin=LitoReader={}", output.display());
    if msvc {
        println!("cargo:rustc-link-arg-bin=LitoReader=/MANIFEST:NO");
    }
}
