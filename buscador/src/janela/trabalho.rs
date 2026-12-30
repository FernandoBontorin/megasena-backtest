//! A thread da busca e as mensagens trocadas com a página.

use buscador::avaliacao::{avaliar, Concurso, Nota};
use buscador::busca::{carregar, nucleos, pasta_padrao, threads_padrao, Busca, Falha};
use buscador::estado;
use buscador::sorteio::dezenas_por_posicao;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Lotes menores que os da linha de comando: a tela atualiza e o botão Parar
/// responde em menos de um segundo.
const LOTE_POR_THREAD: u64 = 1024;
const ENTRE_GRAVACOES: Duration = Duration::from_secs(3);
const COLUNAS: usize = 40;

#[derive(Debug, PartialEq)]
pub enum Comando {
    /// A página carregou. Na primeira vez, a busca começa sozinha.
    Pronta,
    Parar,
    Continuar,
    Nucleos(usize),
    Ver(u64),
    Sair,
}

impl Comando {
    pub fn ler(texto: &str) -> Option<Self> {
        let (nome, valor) = texto.split_once(' ').unwrap_or((texto, ""));
        Some(match nome {
            "pronta" => Comando::Pronta,
            "parar" => Comando::Parar,
            "continuar" => Comando::Continuar,
            "nucleos" => Comando::Nucleos(valor.parse().ok()?),
            "ver" => Comando::Ver(valor.parse().ok()?),
            _ => return None,
        })
    }
}

pub fn rodar(
    comandos: &Receiver<Comando>,
    pasta: Option<PathBuf>,
    dados: Option<PathBuf>,
    mut enviar: impl FnMut(String),
) {
    let pasta = pasta.unwrap_or_else(pasta_padrao);
    let abrir = || -> Result<Busca, Falha> {
        // Uma busca iniciada na linha de comando mantém a configuração dela.
        let config = estado::ler(&pasta)?.map(|e| e.config).unwrap_or_default();
        Busca::abrir(carregar(dados.as_deref())?, &config, &pasta)
    };
    let mut busca: Option<Busca> = None;
    let mut threads = threads_padrao();
    let (mut rodando, mut iniciada) = (false, false);
    let mut por_segundo = 0.0;
    let mut gravado = Instant::now();

    loop {
        // Parada, a thread dorme até o próximo comando.
        let comando = if rodando {
            match comandos.try_recv() {
                Ok(c) => Some(c),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Comando::Sair),
            }
        } else {
            Some(comandos.recv().unwrap_or(Comando::Sair))
        };

        let passo = match comando {
            Some(Comando::Sair) => {
                if let Some(Err(e)) = busca.as_mut().map(Busca::salvar) {
                    eprintln!("Erro ao salvar: {e}");
                }
                return;
            }
            Some(Comando::Ver(seed)) => {
                if let Some(b) = &busca {
                    enviar(detalhe(b, seed).to_string());
                }
                continue;
            }
            Some(Comando::Parar) => {
                rodando = false;
                gravado = Instant::now();
                busca.as_mut().map_or(Ok(()), Busca::salvar)
            }
            Some(Comando::Nucleos(n)) => {
                threads = n.clamp(1, nucleos());
                Ok(())
            }
            Some(c @ (Comando::Pronta | Comando::Continuar)) => {
                if c == Comando::Continuar || !iniciada {
                    iniciada = true;
                    rodando = true;
                }
                if busca.is_some() {
                    Ok(())
                } else {
                    abrir().map(|b| busca = Some(b))
                }
            }
            None => busca.as_mut().map_or(Ok(()), |b| {
                let lote = b.avancar(LOTE_POR_THREAD * threads as u64, threads)?;
                // Média móvel, para o número não tremer na tela.
                por_segundo = if por_segundo == 0.0 {
                    lote.por_segundo
                } else {
                    por_segundo * 0.7 + lote.por_segundo * 0.3
                };
                if gravado.elapsed() >= ENTRE_GRAVACOES {
                    b.salvar()?;
                    gravado = Instant::now();
                }
                Ok(())
            }),
        };

        if let Err(e) = passo {
            // Solta a pasta. Continuar abre de novo, a partir do que está no disco.
            rodando = false;
            busca = None;
            enviar(json!({ "tipo": "erro", "mensagem": e.to_string() }).to_string());
        } else if let Some(b) = &busca {
            enviar(resumo(b, rodando, threads, por_segundo).to_string());
        }
    }
}

fn resumo(b: &Busca, rodando: bool, threads: usize, por_segundo: f64) -> Value {
    let e = &b.estado;
    let ranking: Vec<Value> = e
        .ranking
        .iter()
        .map(|n| {
            json!({
                "seed": n.seed,
                "total": n.total,
                "sequencia": n.sequencia,
                "posicao": n.posicao_da_sequencia(),
                "melhor": n.melhor,
                "melhor_concurso": n.melhor_concurso,
                "posicoes": n.posicoes,
            })
        })
        .collect();
    json!({
        "tipo": "estado",
        "rodando": rodando,
        "avaliadas": e.proxima_seed,
        "salvas": e.salvas,
        "descartadas": e.descartadas,
        "segundos": e.segundos,
        "por_segundo": por_segundo,
        "nucleos": threads,
        "nucleos_max": nucleos(),
        "sequencia_minima": e.config.sequencia,
        "concursos": b.concursos().len(),
        "ao_acaso": b.concursos().len() as f64 * e.config.dezenas as f64 / 10.0,
        "ranking": ranking,
    })
}

fn detalhe(b: &Busca, seed: u64) -> Value {
    let concursos = b.concursos();
    let n = avaliar(seed, concursos, b.estado.config.dezenas, &mut Vec::new());
    let proximo = b.todos.last().map_or(1, |c| c.concurso + 1);
    let fim = inicio_da_sequencia(&n, concursos) + n.sequencia as usize;
    // A maior sequência, com concursos em volta para dar contexto.
    let sobra = COLUNAS.saturating_sub(n.sequencia as usize) / 2;
    let fim_trecho = (fim + sobra).max(COLUNAS).min(concursos.len());
    json!({
        "tipo": "seed",
        "seed": n.seed,
        "total": n.total,
        "posicoes": n.posicoes,
        "acertos": n.acertos,
        "sequencias": n.sequencias,
        "concurso": proximo,
        "bilhete": nas_posicoes(&n, proximo),
        "posicao": n.posicao_da_sequencia(),
        "sequencia_de": concursos.get(fim - n.sequencia as usize).map(|c| c.concurso),
        "sequencia_ate": fim.checked_sub(1).map(|i| concursos[i].concurso),
        "ultimos": trecho(&n, &concursos[concursos.len().saturating_sub(COLUNAS)..]),
        "maior": trecho(&n, &concursos[fim_trecho.saturating_sub(COLUNAS)..fim_trecho]),
    })
}

/// As dezenas geradas, na ordem das posições fixas.
fn nas_posicoes(n: &Nota, concurso: u32) -> Vec<u8> {
    let d = dezenas_por_posicao(n.seed, concurso);
    n.posicoes.iter().map(|&p| d[p as usize - 1]).collect()
}

fn trecho(n: &Nota, concursos: &[Concurso]) -> Vec<Value> {
    concursos
        .iter()
        .map(|c| {
            json!({
                "concurso": c.concurso,
                "data": c.data,
                "sorteadas": c.dezenas,
                "geradas": nas_posicoes(n, c.concurso),
            })
        })
        .collect()
}

/// Índice do primeiro concurso da maior sequência da seed.
fn inicio_da_sequencia(n: &Nota, concursos: &[Concurso]) -> usize {
    let posicao = n.posicao_da_sequencia() as usize;
    let mut seguidos = 0;
    for (i, c) in concursos.iter().enumerate() {
        let certa = c.dezenas.contains(&dezenas_por_posicao(n.seed, c.concurso)[posicao - 1]);
        seguidos = if certa { seguidos + 1 } else { 0 };
        if seguidos == n.sequencia && certa {
            return i + 1 - seguidos as usize;
        }
    }
    0
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn le_os_comandos_da_pagina() {
        assert_eq!(Comando::ler("parar"), Some(Comando::Parar));
        assert_eq!(Comando::ler("ver 147123"), Some(Comando::Ver(147_123)));
        assert_eq!(Comando::ler("nucleos 4"), Some(Comando::Nucleos(4)));
        assert_eq!(Comando::ler("ver x"), None);
        assert_eq!(Comando::ler("sair"), None);
    }

    /// Dirige a thread como a página faria: abre, vê uma seed, para e continua.
    #[test]
    fn para_continua_e_salva_ao_sair() {
        let pasta = std::env::temp_dir().join(format!("buscador-janela-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pasta);
        let (tx, rx) = channel();
        let (saida, mensagens) = channel::<Value>();
        let p = pasta.clone();
        let t = std::thread::spawn(move || {
            rodar(&rx, Some(p), None, |j| {
                let _ = saida.send(serde_json::from_str(&j).unwrap());
            })
        });
        let esperar = |cond: &dyn Fn(&Value) -> bool| loop {
            let m = mensagens.recv_timeout(Duration::from_secs(120)).expect("sem resposta");
            assert_ne!(m["tipo"], "erro", "{m}");
            if cond(&m) {
                return m;
            }
        };
        tx.send(Comando::Nucleos(1)).unwrap();
        tx.send(Comando::Pronta).unwrap();
        let m = esperar(&|m| m["avaliadas"].as_u64() > Some(0));
        let seed = m["ranking"][0]["seed"].as_u64().unwrap();
        tx.send(Comando::Ver(seed)).unwrap();
        let d = esperar(&|m| m["tipo"] == "seed");
        assert_eq!(d["total"], m["ranking"][0]["total"]);

        // O trecho mostrado contém a maior sequência inteira, na mesma posição.
        let i = d["posicoes"].as_array().unwrap().iter().position(|p| *p == d["posicao"]).unwrap();
        let certas = d["maior"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| (d["sequencia_de"].as_u64()..=d["sequencia_ate"].as_u64()).contains(&c["concurso"].as_u64()))
            .filter(|c| c["sorteadas"].as_array().unwrap().contains(&c["geradas"][i]))
            .count();
        assert_eq!(certas as u64, d["sequencias"][i].as_u64().unwrap());

        tx.send(Comando::Parar).unwrap();
        let parado = esperar(&|m| m["rodando"] == false);
        assert!(mensagens.recv_timeout(Duration::from_millis(500)).is_err());
        let no_disco = || estado::ler(&pasta).unwrap().unwrap().proxima_seed;
        assert_eq!(Some(no_disco()), parado["avaliadas"].as_u64());
        tx.send(Comando::Continuar).unwrap();
        let m = esperar(&|m| m["avaliadas"].as_u64() > parado["avaliadas"].as_u64());
        tx.send(Comando::Sair).unwrap();
        t.join().unwrap();
        assert!(Some(no_disco()) >= m["avaliadas"].as_u64());
        std::fs::remove_dir_all(&pasta).unwrap();
    }
}
