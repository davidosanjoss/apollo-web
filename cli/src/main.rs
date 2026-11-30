#![forbid(unsafe_code)]

use apollo_engine::{MAX_INPUT_BYTES, parse, render_text, tokenize};
use std::{env, fs::File, io::Read, path::Path, process::ExitCode};

#[cfg(feature = "desktop")]
mod cache;
#[cfg(feature = "desktop")]
mod desktop;
#[cfg(feature = "desktop")]
mod javascript;
#[cfg(feature = "desktop")]
mod network;
#[cfg(feature = "desktop")]
mod resources;
#[cfg(feature = "desktop")]
mod subresources;
#[cfg(feature = "desktop")]
mod worker;

const HELP: &str =
    "Uso: apollo <tokens|tree|text|window|window-url|window-web|window-js> <arquivo.html>
Os modos gráficos exigem --features desktop. Diagnóstico: apollo check-sandbox ou apollo check-javascript.
Listas de bloqueio: apollo update-filters.";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 1 && matches!(args[0].to_str(), Some("-h" | "--help")) {
        println!("{HELP}");
        return Ok(());
    }
    if args.len() == 1 && matches!(args[0].to_str(), Some("-V" | "--version")) {
        println!("Apollo Rust {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    #[cfg(feature = "desktop")]
    if args.len() == 1 && args[0] == "check-sandbox" {
        worker::Renderer::new(&desktop::FontPaths::system()?)?.audit()?;
        println!("Sandbox verificada: renderização, IPC, arquivos privados, ambiente e rede.");
        return Ok(());
    }
    #[cfg(feature = "desktop")]
    if args.len() == 1 && args[0] == "update-filters" {
        println!("{}", network::update_filters()?);
        return Ok(());
    }
    #[cfg(feature = "desktop")]
    if args.len() == 1 && args[0] == "check-javascript" {
        worker::Renderer::new(&desktop::FontPaths::system()?)?.audit_javascript()?;
        println!("QuickJS-NG verificado: sandbox, clique, timer e atualização do DOM.");
        return Ok(());
    }
    let [mode, path] = args.as_slice() else {
        return Err(HELP.into());
    };
    let mode = mode.to_str().ok_or(HELP)?;
    #[cfg(feature = "desktop")]
    if mode == "--audit-worker" {
        return worker::audit_child(path.to_str().ok_or(HELP)?).map_err(Into::into);
    }
    #[cfg(feature = "desktop")]
    if mode == "--discover-worker" {
        return worker::discover_child(path == "1").map_err(Into::into);
    }
    #[cfg(feature = "desktop")]
    if mode == "--module-worker" {
        return worker::module_child().map_err(Into::into);
    }
    #[cfg(feature = "desktop")]
    if mode == "--live-worker" {
        return worker::run_live().map_err(Into::into);
    }
    #[cfg(feature = "desktop")]
    if mode == "--render-worker" {
        return worker::run(path.to_str().ok_or(HELP)?).map_err(Into::into);
    }
    if matches!(mode, "window-url" | "window-web" | "window-js") {
        #[cfg(feature = "desktop")]
        return desktop::run_url(
            path.to_str().ok_or(HELP)?,
            if mode == "window-web" {
                network::Mode::Public
            } else {
                network::Mode::Loopback
            },
            mode == "window-js",
        )
        .map_err(Into::into);
        #[cfg(not(feature = "desktop"))]
        return Err("Compile com --features desktop para abrir a janela.".into());
    }
    let path = Path::new(path);
    if mode == "window" {
        #[cfg(feature = "desktop")]
        return desktop::run(path).map_err(Into::into);
        #[cfg(not(feature = "desktop"))]
        return Err("Compile com --features desktop para abrir a janela.".into());
    }
    if !matches!(mode, "tokens" | "tree" | "text") {
        return Err(HELP.into());
    }
    let input = read_html(path)?;
    match mode {
        "tokens" => println!("{:#?}", tokenize(&input)?),
        "tree" => println!("{:#?}", parse(&input)?),
        "text" => println!("{}", render_text(&parse(&input)?)),
        _ => unreachable!(),
    }
    Ok(())
}

fn read_html(path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    if !std::fs::metadata(path)?.is_file() {
        return Err("Escolha um arquivo HTML regular.".into());
    }
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(apollo_engine::Error::InputTooLarge.into());
    }
    Ok(String::from_utf8(bytes)?)
}
