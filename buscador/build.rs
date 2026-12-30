//! No Windows com o toolchain GNU, a janela precisa da WebView2Loader.dll ao
//! lado do executável. Ela vem na crate webview2-com-sys, e aqui é só copiada.
//! No toolchain MSVC a biblioteca é embutida, e nada precisa ser feito.

use std::env;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.lock");
    let var = |v: &str| env::var(v).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "windows" || var("CARGO_CFG_TARGET_ENV") != "gnu" {
        return;
    }
    if let Err(e) = copiar_dll(&var("CARGO_CFG_TARGET_ARCH")) {
        println!("cargo:warning=A janela não vai abrir sem a WebView2Loader.dll: {e}");
    }
}

fn copiar_dll(arquitetura: &str) -> Result<(), String> {
    let pasta = match arquitetura {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "x86",
        a => return Err(format!("arquitetura sem suporte: {a}")),
    };
    let trava = std::fs::read_to_string("Cargo.lock").map_err(|e| e.to_string())?;
    let versao = trava
        .split("[[package]]")
        .find(|p| p.contains("name = \"webview2-com-sys\""))
        .and_then(|p| p.split("version = \"").nth(1))
        .and_then(|p| p.split('"').next())
        .ok_or("webview2-com-sys não está no Cargo.lock")?;

    let origem = std::fs::read_dir(cargo_home()?.join("registry").join("src"))
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|r| {
            r.path().join(format!("webview2-com-sys-{versao}")).join(pasta).join("WebView2Loader.dll")
        })
        .find(|p| p.is_file())
        .ok_or("DLL não encontrada no registro do Cargo")?;

    // OUT_DIR fica em target/<perfil>/build/..., e o executável em target/<perfil>.
    let out = env::var("OUT_DIR").map_err(|e| e.to_string())?;
    let perfil = Path::new(&out)
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(Path::parent)
        .ok_or("pasta de saída inesperada")?;
    std::fs::copy(&origem, perfil.join("WebView2Loader.dll")).map_err(|e| e.to_string())?;
    Ok(())
}

fn cargo_home() -> Result<PathBuf, String> {
    env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(env::var_os("USERPROFILE")?).join(".cargo")))
        .ok_or("CARGO_HOME não definido".into())
}
