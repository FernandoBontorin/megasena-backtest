//! A thread da busca e as mensagens trocadas com a página.

use buscador::avaliacao::{
    avaliar, mais_comuns, mesclar, preco, Concurso, Par, COMBINACOES, MAIOR_BILHETE, MENOR_BILHETE,
    PRECO_BASE, VALORES,
};
use buscador::busca::{carregar, pasta_padrao, Busca, Falha, Lote, Ranking};
use buscador::estado::{self, nucleos, TAMANHO_RANKING};
use buscador::faixas;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

const ENTRE_GRAVACOES: Duration = Duration::from_secs(3);
/// A tela muda até 5 vezes por segundo.
const ENTRE_AVISOS: Duration = Duration::from_millis(200);
const COLUNAS: usize = 40;

#[derive(Debug, PartialEq)]
pub enum Comando {
    /// A página carregou. Na primeira vez, a busca começa sozinha.
    Pronta,
    Parar,
    Continuar,
    /// Núcleos do processador em uso, ou 0.
    Nucleos(usize),
    /// Uso da placa de vídeo, em %, ou 0.
    Gpu(u32),
    /// Tamanho do bilhete, que escolhe um dos rankings.
    Dezenas(usize),
    /// Bilhete com as melhores posições de todas as seeds, ou de uma seed só.
    Mesclado(bool),
    VerMesclado,
    /// Ordena as seeds pelos prêmios destas faixas ou, com 0, pelos acertos.
    Premio(usize),
    /// Seeds do topo de cada ranking nos bilhetes das dezenas mais comuns.
    Comuns(usize),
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
            "dezenas" => Comando::Dezenas(valor.parse().ok()?),
            "gpu" => Comando::Gpu(valor.parse().ok()?),
            "modo" => Comando::Mesclado(valor == "mesclado"),
            "premio" => Comando::Premio(valor.parse().ok().filter(|f| *f <= COMBINACOES)?),
            "comuns" => {
                Comando::Comuns(valor.parse().ok().filter(|n| (1..=TAMANHO_RANKING).contains(n))?)
            }
            "ver-mesclado" => Comando::VerMesclado,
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
    let (mut rodando, mut iniciada) = (false, false);
    let mut velocidade = Velocidade::default();
    let mut gravado = Instant::now();
    let mut avisado: Option<Instant> = None;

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

        // Só os lotes seguidos são muitos. A resposta a um comando sai na hora.
        let avisar = comando.is_some() || avisado.is_none_or(|a| a.elapsed() >= ENTRE_AVISOS);
        let passo = match comando {
            Some(Comando::Sair) => {
                if let Some(Err(e)) = busca.as_mut().map(Busca::salvar) {
                    eprintln!("Erro ao salvar: {e}");
                }
                return;
            }
            Some(Comando::Ver(seed)) => {
                if let Some(b) = &busca {
                    enviar(da_seed(b, seed).to_string());
                }
                continue;
            }
            Some(Comando::VerMesclado) => {
                if let Some(b) = busca.as_ref().filter(|b| !b.pares().is_empty()) {
                    enviar(detalhe(b, None, &bilhete_mesclado(b)).to_string());
                }
                continue;
            }
            Some(Comando::Mesclado(sim)) => {
                busca.as_mut().map_or(Ok(()), |b| {
                    b.estado.mesclado = sim;
                    if rodando { Ok(()) } else { b.salvar() }
                })
            }
            Some(Comando::Premio(faixas)) => {
                busca.as_mut().map_or(Ok(()), |b| {
                    b.estado.por_premio = faixas > 0;
                    if faixas > 0 {
                        b.estado.faixas = faixas;
                    }
                    if rodando { Ok(()) } else { b.salvar() }
                })
            }
            Some(Comando::Comuns(n)) => {
                busca.as_mut().map_or(Ok(()), |b| {
                    b.estado.seeds_comuns = n;
                    if rodando { Ok(()) } else { b.salvar() }
                })
            }
            Some(Comando::Parar) => {
                rodando = false;
                gravado = Instant::now();
                busca.as_mut().map_or(Ok(()), Busca::salvar)
            }
            Some(c @ (Comando::Nucleos(_) | Comando::Gpu(_))) => {
                velocidade = Velocidade::default();
                busca.as_mut().map_or(Ok(()), |b| {
                    match c {
                        Comando::Gpu(uso) => b.usar(uso, b.estado.nucleos),
                        Comando::Nucleos(n) => b.usar(b.estado.uso_gpu, n),
                        _ => {}
                    }
                    // Parada, a busca não grava sozinha.
                    if rodando { Ok(()) } else { b.salvar() }
                })
            }
            Some(Comando::Dezenas(n)) => {
                busca.as_mut().map_or(Ok(()), |b| {
                    b.estado.dezenas = n.clamp(MENOR_BILHETE, MAIOR_BILHETE);
                    if rodando { Ok(()) } else { b.salvar() }
                })
            }
            Some(c @ (Comando::Pronta | Comando::Continuar)) => {
                if c == Comando::Continuar || !iniciada {
                    iniciada = true;
                    rodando = true;
                }
                if busca.is_some() {
                    Ok(())
                } else {
                    velocidade = Velocidade::default();
                    abrir().map(|b| busca = Some(b))
                }
            }
            None => busca.as_mut().map_or(Ok(()), |b| {
                velocidade.somar(&b.avancar(b.proximo_lote(velocidade.total))?);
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
        } else if let Some(b) = busca.as_ref().filter(|_| avisar) {
            avisado = Some(Instant::now());
            enviar(resumo(b, rodando, &velocidade).to_string());
        }
    }
}

/// Seeds por segundo em média móvel, para os números não tremerem na tela.
#[derive(Default)]
struct Velocidade {
    total: f64,
    na_gpu: f64,
}

impl Velocidade {
    fn somar(&mut self, lote: &Lote) {
        let peso = if self.total == 0.0 { 1.0 } else { 0.3 };
        self.total += (lote.por_segundo - self.total) * peso;
        self.na_gpu += (lote.na_gpu - self.na_gpu) * peso;
    }
}

fn resumo(b: &Busca, rodando: bool, velocidade: &Velocidade) -> Value {
    let e = &b.estado;
    let ranking = match (e.mesclado, e.por_premio) {
        (true, _) => ranking_de_pares(b),
        (_, true) => ranking_de_premios(b),
        _ => ranking_de_seeds(b),
    };
    let posicoes = if e.mesclado { 1 } else { e.dezenas };
    json!({
        "tipo": "estado",
        "rodando": rodando,
        "avaliadas": e.avaliadas(),
        "recusadas": b.recusadas,
        "maquinas": maquinas(b),
        // Segundos desde que alguém conferiu quais estão ligadas.
        "frota_ha": b.frota.as_ref().map(faixas::Frota::idade),
        "salvas": e.salvas,
        "descartadas": e.descartadas,
        "segundos": e.segundos,
        "por_segundo": velocidade.total,
        "na_gpu": velocidade.na_gpu,
        "gpu": b.gpu(),
        "falha_da_gpu": b.falha_da_gpu,
        "uso_gpu": if b.gpu().is_some() { e.uso_gpu } else { 0 },
        "nucleos": e.nucleos,
        "nucleos_max": nucleos(),
        "sequencia_minima": e.config.sequencia,
        "concursos": b.concursos().len(),
        "dezenas": e.dezenas,
        "dezenas_min": MENOR_BILHETE,
        "dezenas_max": MAIOR_BILHETE,
        "preco_base": PRECO_BASE,
        "mesclado": e.mesclado,
        "por_premio": e.por_premio,
        "faixas": e.faixas,
        "valores": VALORES,
        // O que custaria jogar o bilhete em todos os concursos da busca.
        "gasto": preco(e.dezenas) * b.concursos().len() as u64,
        "por_rever": b.por_rever(),
        "proximo": proximo(b),
        // Acertos esperados em cada linha do ranking.
        "ao_acaso": b.concursos().len() as f64 * posicoes as f64 / 10.0,
        "ranking": ranking,
        "comuns": comuns(b),
        "seeds_comuns": e.seeds_comuns,
        "seeds_comuns_max": TAMANHO_RANKING,
    })
}

/// Um bilhete por ranking de seeds, e um com os dois juntos, das dezenas que mais
/// aparecem no topo deles para o próximo concurso. Só lê os rankings prontos.
fn comuns(b: &Busca) -> Value {
    let (concurso, seeds) = (proximo(b), b.estado.seeds_comuns);
    let premios: Vec<Vec<u8>> =
        b.premiadas().iter().take(seeds).map(|p| p.nota.bilhete(concurso)).collect();
    let acertos: Vec<Vec<u8>> =
        b.ranking().iter().take(seeds).map(|n| n.bilhete(concurso)).collect();
    let bilhete = |rankings: &[&Vec<Vec<u8>>]| {
        let linhas = rankings.iter().flat_map(|r| r.iter().map(Vec::as_slice).enumerate());
        json!({
            "linhas": rankings.iter().map(|r| r.len()).sum::<usize>(),
            "dezenas": mais_comuns(linhas, b.estado.dezenas),
        })
    };
    json!({
        "premios": bilhete(&[&premios]),
        "acertos": bilhete(&[&acertos]),
        "todos": bilhete(&[&premios, &acertos]),
    })
}

/// As máquinas extras ligadas e as que já entregaram algo, as ligadas primeiro.
fn maquinas(b: &Busca) -> Vec<Value> {
    let ligadas = b.frota.as_ref().map_or(&[][..], |f| &f.maquinas);
    let unidas = &b.estado.unidas;
    let mut todas: Vec<(bool, u32)> = ligadas.iter().map(|m| (true, m.faixa)).collect();
    let so_unida = |u: &&faixas::Unida| !ligadas.iter().any(|m| m.faixa == u.faixa);
    todas.extend(unidas.iter().filter(so_unida).map(|u| (false, u.faixa)));
    todas.sort_unstable_by(|a, b| b.cmp(a));
    todas
        .into_iter()
        .map(|(ligada, faixa)| {
            let u = unidas.iter().find(|u| u.faixa == faixa);
            let avaliadas = u.map_or(0, |u| u.salvas + u.descartadas);
            json!({
                "faixa": faixa,
                "tipo": ligadas.iter().find(|m| m.faixa == faixa).map(|m| &m.tipo),
                "ligada": ligada,
                "avaliadas": avaliadas,
                "por_segundo": u.filter(|u| u.segundos > 0.0).map(|u| avaliadas as f64 / u.segundos),
                "avanco": avaliadas as f64 / faixas::TAMANHO as f64,
            })
        })
        .collect()
}

fn ranking_de_seeds(b: &Busca) -> Vec<Value> {
    b.ranking()
        .iter()
        .map(|n| {
            json!({
                "seed": n.seed,
                "total": n.total,
                "sequencia": n.sequencia,
                "posicao": n.posicao_da_sequencia(),
                "posicoes": n.posicoes,
                "ha": ha(b, Ranking::Acertos(b.estado.dezenas), n.seed, 0),
            })
        })
        .collect()
}

/// Segundos desde que a linha entrou no ranking, ou nada se já estava nele ao
/// abrir o programa.
fn ha(b: &Busca, ranking: Ranking, seed: u64, posicao: u8) -> Option<u64> {
    b.descoberta(ranking, seed, posicao).map(|q| q.elapsed().as_secs())
}

fn ranking_de_premios(b: &Busca) -> Vec<Value> {
    let ranking = Ranking::Premios(b.estado.dezenas, b.estado.faixas);
    b.premiadas()
        .iter()
        .map(|p| {
            json!({
                "seed": p.nota.seed,
                "total": p.nota.total,
                "ganho": p.ganho,
                "premios": p.premios(),
                "posicoes": p.nota.posicoes,
                "ha": ha(b, ranking, p.nota.seed, 0),
            })
        })
        .collect()
}

fn ranking_de_pares(b: &Busca) -> Vec<Value> {
    let usados = mesclar(b.pares(), b.estado.dezenas, proximo(b));
    let ultimo = usados.last().copied().unwrap_or(0);
    b.pares()
        .iter()
        .enumerate()
        .map(|(i, p)| {
            json!({
                "seed": p.seed,
                "total": p.acertos,
                "sequencia": p.sequencia,
                "posicao": p.posicao,
                "dezena": p.dezena(proximo(b)),
                "ha": ha(b, Ranking::Pares, p.seed, p.posicao),
                "no_bilhete": usados.contains(&i),
                // Foi pulada porque uma posição melhor já tinha dado a dezena.
                "repetida": i < ultimo && !usados.contains(&i),
            })
        })
        .collect()
}

fn proximo(b: &Busca) -> u32 {
    b.todos.last().map_or(1, |c| c.concurso + 1)
}

fn bilhete_mesclado(b: &Busca) -> Vec<Par> {
    let usados = mesclar(b.pares(), b.estado.dezenas, proximo(b));
    usados.into_iter().map(|i| b.pares()[i]).collect()
}

fn da_seed(b: &Busca, seed: u64) -> Value {
    let n = avaliar(seed, b.concursos(), b.estado.dezenas);
    let pares: Vec<Par> = n
        .posicoes
        .iter()
        .zip(n.acertos.iter().zip(&n.sequencias))
        .map(|(&posicao, (&acertos, &sequencia))| Par { seed, posicao, acertos, sequencia })
        .collect();
    detalhe(b, Some(seed), &pares)
}

/// O bilhete e o histórico de cada posição dele. `seed` é `None` no mesclado.
fn detalhe(b: &Busca, seed: Option<u64>, pares: &[Par]) -> Value {
    let concursos = b.concursos();
    let maior = pares.iter().map(|p| p.sequencia).max().unwrap_or(0);
    let recorde = pares.iter().position(|p| p.sequencia == maior).unwrap_or(0);
    let fim = inicio_da_sequencia(&pares[recorde], concursos) + maior as usize;
    // A maior sequência, com concursos em volta para dar contexto.
    let sobra = COLUNAS.saturating_sub(maior as usize) / 2;
    let fim_trecho = (fim + sobra).max(COLUNAS).min(concursos.len());
    let distribuicao = distribuir(pares, concursos);
    let recentes = &concursos[concursos.len().saturating_sub(COLUNAS)..];
    let linhas: Vec<Value> = pares
        .iter()
        .map(|p| {
            json!({
                "seed": p.seed,
                "posicao": p.posicao,
                "acertos": p.acertos,
                "sequencia": p.sequencia,
                "dezena": p.dezena(proximo(b)),
            })
        })
        .collect();
    json!({
        "tipo": "bilhete",
        "seed": seed,
        "mesclado": seed.is_none(),
        "dezenas": b.estado.dezenas,
        "concurso": proximo(b),
        "linhas": linhas,
        "recorde": recorde,
        "premios": distribuicao[4..],
        // Médias por concurso, com a dezena repetida contando uma vez só.
        "media": media(&distribuicao),
        "media_recente": media(&distribuir(pares, recentes)),
        "historico": concursos.len(),
        "sequencia_de": concursos.get(fim - maior as usize).map(|c| c.concurso),
        "sequencia_ate": fim.checked_sub(1).map(|i| concursos[i].concurso),
        "ultimos": trecho(pares, recentes),
        "maior": trecho(pares, &concursos[fim_trecho.saturating_sub(COLUNAS)..fim_trecho]),
    })
}

/// As dezenas que cada par gerou em cada concurso, na ordem dos pares.
fn trecho(pares: &[Par], concursos: &[Concurso]) -> Vec<Value> {
    concursos
        .iter()
        .map(|c| {
            let geradas = geradas(pares, c);
            json!({
                "concurso": c.concurso,
                "data": c.data,
                "sorteadas": c.dezenas,
                "acertos": acertos(&geradas, c),
                "geradas": geradas,
            })
        })
        .collect()
}

fn geradas(pares: &[Par], c: &Concurso) -> Vec<u8> {
    pares.iter().map(|p| p.dezena(c.concurso)).collect()
}

/// Dezenas sorteadas que o bilhete tinha. No mesclado, dois pares podem gerar a
/// mesma dezena em um concurso passado, e ela conta uma vez só.
fn acertos(geradas: &[u8], c: &Concurso) -> usize {
    c.dezenas.iter().filter(|d| geradas.contains(d)).count()
}

/// Quantos concursos deram de 0 a 6 acertos.
fn distribuir(pares: &[Par], concursos: &[Concurso]) -> [u32; 7] {
    let mut d = [0; 7];
    for c in concursos {
        d[acertos(&geradas(pares, c), c)] += 1;
    }
    d
}

fn media(distribuicao: &[u32; 7]) -> f64 {
    let soma: u32 = (0..).zip(distribuicao).map(|(k, n)| k * n).sum();
    f64::from(soma) / f64::from(distribuicao.iter().sum::<u32>().max(1))
}

/// Índice do primeiro concurso da maior sequência do par.
fn inicio_da_sequencia(p: &Par, concursos: &[Concurso]) -> usize {
    let mut seguidos = 0;
    for (i, c) in concursos.iter().enumerate() {
        let certa = c.dezenas.contains(&p.dezena(c.concurso));
        seguidos = if certa { seguidos + 1 } else { 0 };
        if seguidos == p.sequencia && certa {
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
        assert_eq!(Comando::ler("dezenas 15"), Some(Comando::Dezenas(15)));
        assert_eq!(Comando::ler("gpu 25"), Some(Comando::Gpu(25)));
        assert_eq!(Comando::ler("modo mesclado"), Some(Comando::Mesclado(true)));
        assert_eq!(Comando::ler("modo seed"), Some(Comando::Mesclado(false)));
        assert_eq!(Comando::ler("ver-mesclado"), Some(Comando::VerMesclado));
        assert_eq!(Comando::ler("premio 5"), Some(Comando::Premio(5)));
        assert_eq!(Comando::ler("premio 8"), None);
        assert_eq!(Comando::ler("comuns 30"), Some(Comando::Comuns(30)));
        assert_eq!(Comando::ler("comuns 0"), None);
        assert_eq!(Comando::ler("comuns 101"), None);
        assert_eq!(Comando::ler("ver x"), None);
        assert_eq!(Comando::ler("sair"), None);
    }

    #[test]
    fn dezena_repetida_conta_um_acerto_so() {
        let c = Concurso { concurso: 1, data: String::new(), dezenas: [1, 2, 3, 4, 5, 6] };
        assert_eq!(acertos(&[1, 2, 3, 3, 3, 40], &c), 3);
        assert_eq!(acertos(&[1, 2, 3, 3, 4, 40], &c), 4);
        assert_eq!(acertos(&[6, 5, 4, 3, 2, 1], &c), 6);
    }

    #[test]
    fn premios_batem_com_a_nota_da_seed() {
        let cs = carregar(None).unwrap();
        for dezenas in [6, 20] {
            let n = avaliar(42, &cs, dezenas);
            let pares: Vec<Par> = n
                .posicoes
                .iter()
                .map(|&posicao| Par { seed: 42, posicao, acertos: 0, sequencia: 0 })
                .collect();
            let d = distribuir(&pares, &cs);
            assert_eq!(d, n.distribuicao);
            assert_eq!(media(&d), f64::from(n.total) / cs.len() as f64);
        }
    }

    /// O trecho mostrado contém a maior sequência inteira, na mesma posição.
    fn confere_a_maior_sequencia(d: &Value) {
        let i = d["recorde"].as_u64().unwrap() as usize;
        let certas = d["maior"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| {
                (d["sequencia_de"].as_u64()..=d["sequencia_ate"].as_u64())
                    .contains(&c["concurso"].as_u64())
            })
            .filter(|c| c["sorteadas"].as_array().unwrap().contains(&c["geradas"][i]))
            .count();
        assert_eq!(Some(certas as u64), d["linhas"][i]["sequencia"].as_u64());
    }

    #[test]
    fn mostra_maquinas_ligadas_e_as_que_ja_entregaram() {
        let pasta = std::env::temp_dir().join(format!("buscador-frota-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pasta);
        let mut b = Busca::abrir(carregar(None).unwrap(), &Default::default(), &pasta).unwrap();
        assert!(maquinas(&b).is_empty());
        let unida = |faixa, segundos| faixas::Unida {
            faixa,
            ate: 0,
            salvas: 10,
            descartadas: 990,
            segundos,
        };
        b.estado.unidas = vec![unida(1, 10.0), unida(2, 5.0)];
        let anotada = r#"{"em":5,"maquinas":[{"faixa":2,"tipo":"a"},{"faixa":3,"tipo":"b"}]}"#;
        std::fs::write(pasta.join("maquinas.json"), anotada).unwrap();
        b.receber().unwrap();
        let ms = maquinas(&b);
        let resumo: Vec<_> =
            ms.iter().map(|m| (m["faixa"].as_u64(), m["ligada"] == true, m["por_segundo"].as_f64())).collect();
        assert_eq!(
            resumo,
            [(Some(3), true, None), (Some(2), true, Some(200.0)), (Some(1), false, Some(100.0))]
        );
        assert!(b.frota.as_ref().unwrap().idade() > 1_000_000);
        drop(b);
        std::fs::remove_dir_all(pasta).unwrap();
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
        tx.send(Comando::Pronta).unwrap();
        tx.send(Comando::Nucleos(1)).unwrap();
        tx.send(Comando::Gpu(0)).unwrap();
        // Sem a placa, o processador não pode ficar desligado.
        tx.send(Comando::Nucleos(0)).unwrap();
        esperar(&|m| m["uso_gpu"] == 0 && m["nucleos"].as_u64() > Some(1));
        tx.send(Comando::Nucleos(1)).unwrap();
        let m = esperar(&|m| m["avaliadas"].as_u64() > Some(0));
        let seed = m["ranking"][0]["seed"].as_u64().unwrap();
        tx.send(Comando::Ver(seed)).unwrap();
        let d = esperar(&|m| m["tipo"] == "bilhete");
        let linhas = d["linhas"].as_array().unwrap();
        let soma: u64 = linhas.iter().map(|l| l["acertos"].as_u64().unwrap()).sum();
        assert_eq!(Some(soma), m["ranking"][0]["total"].as_u64());
        confere_a_maior_sequencia(&d);
        // Um bilhete maior usa outro ranking e não perde o que já foi avaliado.
        tx.send(Comando::Dezenas(15)).unwrap();
        let maior = esperar(&|m| m["dezenas"] == 15);
        assert!(maior["avaliadas"].as_u64() >= m["avaliadas"].as_u64());
        assert_eq!(maior["ranking"][0]["posicoes"].as_array().unwrap().len(), 15);
        assert!(maior["ranking"][0]["total"].as_u64() > m["ranking"][0]["total"].as_u64());

        // Os prêmios já estavam sendo contados.
        tx.send(Comando::Premio(3)).unwrap();
        let m = esperar(&|m| m["por_premio"] == true && m["ranking"][0]["ganho"].is_u64());
        assert_eq!(m["faixas"], 3);
        let p = &m["ranking"][0];
        assert!(p["ha"].is_u64());
        let valor = |i: usize| p["premios"][i].as_u64().unwrap() * VALORES[i];
        assert_eq!(p["ganho"].as_u64(), Some(valor(0) + valor(1)));
        tx.send(Comando::Premio(0)).unwrap();
        let m = esperar(&|m| m["por_premio"] == false);

        // Os bilhetes das dezenas mais comuns saem dos rankings, em qualquer tela.
        assert_eq!(m["comuns"]["todos"]["linhas"], 200);
        tx.send(Comando::Comuns(30)).unwrap();
        let m = esperar(&|m| m["seeds_comuns"] == 30);
        let c = &m["comuns"];
        assert_eq!(c["todos"]["linhas"], 60);
        let cs = carregar(None).unwrap();
        let concurso = m["proximo"].as_u64().unwrap() as u32;
        let topo = m["ranking"].as_array().unwrap().iter().take(30);
        let seeds = topo.map(|l| l["seed"].as_u64().unwrap());
        let bilhetes: Vec<_> = seeds.map(|s| avaliar(s, &cs, 15).bilhete(concurso)).collect();
        assert_eq!(c["acertos"]["linhas"], bilhetes.len());
        assert_eq!(c["acertos"]["dezenas"].as_array().unwrap().len(), 15);
        for x in c["acertos"]["dezenas"].as_array().unwrap() {
            let d = x[0].as_u64().unwrap() as u8;
            let vezes = bilhetes.iter().filter(|b| b.contains(&d)).count();
            assert_eq!(x[1], vezes);
        }

        // O mesclado tem 15 dezenas diferentes, das posições marcadas no ranking.
        tx.send(Comando::Mesclado(true)).unwrap();
        let m = esperar(&|m| m["mesclado"] == true);
        let usadas: Vec<&Value> =
            m["ranking"].as_array().unwrap().iter().filter(|p| p["no_bilhete"] == true).collect();
        assert_eq!(usadas.len(), 15);
        tx.send(Comando::VerMesclado).unwrap();
        let d = esperar(&|m| m["tipo"] == "bilhete" && m["mesclado"] == true);
        let mut dezenas: Vec<u64> =
            d["linhas"].as_array().unwrap().iter().map(|l| l["dezena"].as_u64().unwrap()).collect();
        dezenas.sort_unstable();
        dezenas.dedup();
        assert_eq!(dezenas.len(), 15);
        confere_a_maior_sequencia(&d);

        tx.send(Comando::Parar).unwrap();
        let parado = esperar(&|m| m["rodando"] == false);
        assert!(mensagens.recv_timeout(Duration::from_millis(500)).is_err());
        assert_eq!(estado::ler(&pasta).unwrap().unwrap().seeds_comuns, 30);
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
