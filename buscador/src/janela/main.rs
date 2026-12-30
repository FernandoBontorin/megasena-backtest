//! Janela do buscador: a mesma busca da linha de comando, com ranking ao vivo.
//!
//! A busca roda em uma thread própria. Ela recebe comandos da página por um
//! canal e devolve JSON, que a janela entrega à função `receber` da página.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("A janela só existe no Windows. Use o comando buscador.");
    std::process::exit(1);
}

#[cfg(windows)]
mod trabalho;

#[cfg(windows)]
fn main() {
    if let Err(e) = janela::abrir() {
        eprintln!("Erro: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod janela {
    use crate::trabalho::{self, Comando};
    use buscador::busca::Falha;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::window::{Icon, WindowBuilder};
    use wry::{WebContext, WebViewBuilder};

    pub fn abrir() -> Result<(), Falha> {
        let (mut pasta, mut dados) = (None, None);
        let mut args = std::env::args().skip(1);
        while let Some(a) = args.next() {
            let v = args.next().map(PathBuf::from);
            match a.as_str() {
                "--pasta" => pasta = v,
                "--dados" => dados = v,
                _ => return Err(format!("opção desconhecida: {a}. Use --pasta ou --dados").into()),
            }
        }

        let eventos = EventLoopBuilder::<String>::with_user_event().build();
        let janela = WindowBuilder::new()
            .with_title(concat!("Buscador de seeds da Mega-Sena ", env!("CARGO_PKG_VERSION")))
            .with_inner_size(LogicalSize::new(1280.0, 890.0))
            .with_min_inner_size(LogicalSize::new(420.0, 560.0))
            .with_window_icon(icone())
            .build(&eventos)?;

        let (enviar, comandos) = mpsc::channel();
        let da_pagina = enviar.clone();
        // Sem isto, o WebView2 criaria a pasta dele ao lado do programa.
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let mut contexto = WebContext::new(local.map(|p| p.join("megasena-backtest-buscador")));
        let pagina = WebViewBuilder::new_with_web_context(&mut contexto)
            .with_html(include_str!("janela.html"))
            .with_ipc_handler(move |r| {
                if let Some(c) = Comando::ler(r.body()) {
                    let _ = da_pagina.send(c);
                }
            })
            .build(&janela)?;

        let saida = eventos.create_proxy();
        let mut busca = Some(std::thread::spawn(move || {
            trabalho::rodar(&comandos, pasta, dados, |json| {
                let _ = saida.send_event(json);
            });
        }));

        eventos.run(move |evento, _, fluxo| {
            *fluxo = ControlFlow::Wait;
            match evento {
                Event::UserEvent(json) => {
                    let _ = pagina.evaluate_script(&format!("receber({json})"));
                }
                Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                    // Espera o lote atual terminar e ser salvo antes de sair.
                    janela.set_visible(false);
                    let _ = enviar.send(Comando::Sair);
                    if let Some(b) = busca.take() {
                        let _ = b.join();
                    }
                    *fluxo = ControlFlow::Exit;
                }
                _ => {}
            }
        })
    }

    /// Um quadrinho do volante marcado à caneta.
    fn icone() -> Option<Icon> {
        const L: i32 = 32;
        let mut rgba = Vec::with_capacity((L * L * 4) as usize);
        for y in 0..L {
            for x in 0..L {
                let borda = x.min(y).min(L - 1 - x).min(L - 1 - y) < 3;
                let xis = (x - y).abs() < 3 || (x + y - (L - 1)).abs() < 3;
                rgba.extend(match (borda, xis) {
                    (true, _) => [0x20, 0x98, 0x69, 255],
                    (_, true) => [0x1d, 0x3f, 0xae, 255],
                    _ => [0xfc, 0xfe, 0xfc, 255],
                });
            }
        }
        Icon::from_rgba(rgba, L as u32, L as u32).ok()
    }
}
