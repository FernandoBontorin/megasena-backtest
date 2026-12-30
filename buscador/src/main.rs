mod avaliacao;
mod estado;
mod sorteio;

use avaliacao::{avaliar, conferir, Concurso, Nota};
use estado::{Config, Estado, Pasta, TAMANHO_RANKING};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const AJUDA: &str = "\
Busca seeds cujas posições fixas acertam mais dezenas da Mega-Sena.

Uso:
  buscador [buscar] [opções]            busca sem parar (Ctrl+C encerra)
  buscador ranking [opções]             mostra as melhores seeds salvas
  buscador ver SEED [opções]            detalha uma seed e o próximo bilhete
  buscador numero SEED CONCURSO POSICAO devolve a dezena (posição de 1 a 60)

Opções:
  --dezenas N   posições no bilhete, de 6 a 20 (padrão 6)
  --sequencia N concursos seguidos acertados pela mesma posição para salvar a
                seed (padrão 6)
  --reserva N   deixa os últimos N concursos fora da busca, para testar (padrão 0)
  --threads N   núcleos em uso (padrão: todos menos um)
  --lotes N     para depois de N lotes (padrão: não para)
  --pasta DIR   onde salvar o progresso (padrão dados-seeds)
  --dados ARQ   JSON dos concursos (padrão assets/megasena.json)";

const LOTE_POR_THREAD: u64 = 4096;
const PEDACO: u64 = 256;

struct Opcoes {
    posicionais: Vec<String>,
    dezenas: Option<usize>,
    sequencia: u32,
    reserva: Option<usize>,
    threads: usize,
    lotes: Option<u64>,
    pasta: PathBuf,
    dados: Option<PathBuf>,
}

fn ler_opcoes() -> Result<Opcoes, Box<dyn Error>> {
    let nucleos = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut o = Opcoes {
        posicionais: Vec::new(),
        dezenas: None,
        sequencia: 6,
        reserva: None,
        threads: nucleos.saturating_sub(1).max(1),
        lotes: None,
        pasta: "dados-seeds".into(),
        dados: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--ajuda" || a == "--help" || a == "-h" {
            println!("{AJUDA}");
            std::process::exit(0);
        }
        if !a.starts_with("--") {
            o.posicionais.push(a);
            continue;
        }
        let v = args.next().ok_or(format!("falta o valor de {a}"))?;
        let invalido = |_| format!("valor inválido em {a}: {v}");
        match a.as_str() {
            "--dezenas" => o.dezenas = Some(v.parse().map_err(invalido)?),
            "--sequencia" => o.sequencia = v.parse().map_err(invalido)?,
            "--reserva" => o.reserva = Some(v.parse().map_err(invalido)?),
            "--threads" => o.threads = v.parse().map_err(invalido)?,
            "--lotes" => o.lotes = Some(v.parse().map_err(invalido)?),
            "--pasta" => o.pasta = v.into(),
            "--dados" => o.dados = Some(v.into()),
            _ => return Err(format!("opção desconhecida: {a}. Veja --ajuda").into()),
        }
    }
    if !(6..=20).contains(&o.dezenas.unwrap_or(6)) {
        return Err("--dezenas deve ficar entre 6 e 20".into());
    }
    if o.sequencia == 0 || o.threads == 0 {
        return Err("--sequencia e --threads devem ser maiores que 0".into());
    }
    Ok(o)
}

fn carregar(dados: Option<&Path>) -> Result<Vec<Concurso>, Box<dyn Error>> {
    let padroes = [Path::new("assets/megasena.json"), Path::new("../assets/megasena.json")];
    let caminho = dados
        .or_else(|| padroes.into_iter().find(|p| p.exists()))
        .ok_or("assets/megasena.json não encontrado. Rode na raiz do projeto ou use --dados")?;
    let concursos: Vec<Concurso> = serde_json::from_slice(&std::fs::read(caminho)?)?;
    if concursos.is_empty() {
        return Err("o arquivo não tem concursos".into());
    }
    for c in &concursos {
        if c.dezenas.iter().any(|d| !(1..=60).contains(d)) {
            return Err(format!("dezena inválida no concurso {}", c.concurso).into());
        }
    }
    Ok(concursos)
}

/// Separa os concursos da busca dos reservados para teste.
fn separar(todos: &[Concurso], reserva: usize) -> Result<(&[Concurso], &[Concurso]), Box<dyn Error>> {
    if reserva >= todos.len() {
        return Err("--reserva não pode incluir todos os concursos".into());
    }
    Ok(todos.split_at(todos.len() - reserva))
}

fn lista(v: &[u8]) -> String {
    v.iter().map(|d| format!("{d:02}")).collect::<Vec<_>>().join(" ")
}

fn mostrar(n: &Nota, todos: &[Concurso], reserva: usize) -> Result<(), Box<dyn Error>> {
    let (busca, teste) = separar(todos, reserva)?;
    let k = n.posicoes.len() as f64;
    let ultimo = todos.last().ok_or("sem concursos")?;
    println!("Seed {}", n.seed);
    println!(
        "  dezenas acertadas     {} em {} concursos (ao acaso: {:.0})",
        n.total,
        busca.len(),
        busca.len() as f64 * k / 10.0
    );
    println!(
        "  maior sequência       {} concursos seguidos na posição {:02}",
        n.sequencia,
        n.posicao_da_sequencia()
    );
    println!("  melhor concurso       {} ({} acertos)", n.melhor_concurso, n.melhor);
    println!("  concursos com 0 a 6   {:?}", n.distribuicao);
    println!("  posição fixa          acertos   maior sequência");
    for ((p, a), s) in n.posicoes.iter().zip(&n.acertos).zip(&n.sequencias) {
        println!("    {p:02}                  {a:>7}   {s:>15}");
    }
    if !teste.is_empty() {
        println!(
            "  fora da busca         {} dezenas em {} concursos (ao acaso: {:.0})",
            conferir(n, teste),
            teste.len(),
            teste.len() as f64 * k / 10.0
        );
    }
    let proximo = ultimo.concurso + 1;
    println!("  bilhete para o {proximo}    {}", lista(&n.bilhete(proximo)));
    Ok(())
}

/// Avalia um lote em paralelo. Devolve as positivas em ordem e as melhores.
fn avaliar_lote(
    inicio: u64,
    fim: u64,
    concursos: &[Concurso],
    config: &Config,
    threads: usize,
) -> (Vec<Nota>, Vec<Nota>) {
    let proximo = AtomicU64::new(inicio);
    let partes: Vec<(Vec<Nota>, Vec<Nota>)> = std::thread::scope(|s| {
        let trabalhos: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut mascaras = Vec::with_capacity(concursos.len());
                    let (mut positivas, mut melhores) = (Vec::new(), Vec::new());
                    loop {
                        let a = proximo.fetch_add(PEDACO, Ordering::Relaxed);
                        if a >= fim {
                            break;
                        }
                        for seed in a..(a + PEDACO).min(fim) {
                            let n = avaliar(seed, concursos, config.dezenas, &mut mascaras);
                            if n.sequencia >= config.sequencia {
                                positivas.push(n.clone());
                            }
                            melhores.push(n);
                        }
                        cortar(&mut melhores);
                    }
                    (positivas, melhores)
                })
            })
            .collect();
        trabalhos.into_iter().map(|t| t.join().expect("thread de busca falhou")).collect()
    });
    let (mut positivas, mut melhores) = (Vec::new(), Vec::new());
    for (p, m) in partes {
        positivas.extend(p);
        melhores.extend(m);
    }
    positivas.sort_unstable_by_key(|n| n.seed);
    cortar(&mut melhores);
    (positivas, melhores)
}

fn cortar(ranking: &mut Vec<Nota>) {
    ranking.sort_unstable_by(Nota::ordem);
    ranking.truncate(TAMANHO_RANKING);
}

fn buscar(o: &Opcoes) -> Result<(), Box<dyn Error>> {
    let todos = carregar(o.dados.as_deref())?;
    let reserva = o.reserva.unwrap_or(0);
    let (concursos, _) = separar(&todos, reserva)?;
    let config = Config {
        versao: sorteio::VERSAO,
        dezenas: o.dezenas.unwrap_or(6),
        sequencia: o.sequencia,
        reserva,
    };
    let ate = concursos.last().ok_or("sem concursos")?.concurso;
    let (mut pasta, mut e) = Pasta::abrir(&o.pasta, &config, ate)?;

    if e.proxima_seed > 0 {
        println!("Retomando da seed {} ({} salvas).", e.proxima_seed, e.salvas);
    }
    if e.ate_concurso != ate {
        println!("Os concursos mudaram ({} para {ate}). Recalculando o ranking.", e.ate_concurso);
        let mut m = Vec::new();
        for n in &mut e.ranking {
            *n = avaliar(n.seed, concursos, config.dezenas, &mut m);
        }
        cortar(&mut e.ranking);
        e.ate_concurso = ate;
    }
    println!(
        "Buscando com {} threads em {} concursos. Ctrl+C encerra; o progresso fica em {}.\n",
        o.threads,
        concursos.len(),
        o.pasta.display()
    );
    if let Some(n) = e.ranking.first() {
        mostrar(n, &todos, reserva)?;
    }

    let mut lotes = 0;
    while o.lotes.is_none_or(|max| lotes < max) {
        let relogio = Instant::now();
        let inicio = e.proxima_seed;
        let fim = inicio
            .checked_add(LOTE_POR_THREAD * o.threads as u64)
            .ok_or("todas as seeds foram avaliadas")?;
        let (positivas, melhores) = avaliar_lote(inicio, fim, concursos, &config, o.threads);

        let campea = e.ranking.first().map(|n| n.seed);
        e.ranking.extend(melhores);
        cortar(&mut e.ranking);
        e.proxima_seed = fim;
        e.salvas += positivas.len() as u64;
        e.descartadas += fim - inicio - positivas.len() as u64;
        e.segundos += relogio.elapsed().as_secs_f64();
        pasta.salvar(&positivas, &mut e)?;

        if let Some(n) = e.ranking.first().filter(|n| Some(n.seed) != campea) {
            println!("\r{:<78}\rNova melhor seed", "");
            mostrar(n, &todos, reserva)?;
        }
        resumo(&e, (fim - inicio) as f64 / relogio.elapsed().as_secs_f64());
        lotes += 1;
    }
    println!();
    Ok(())
}

fn resumo(e: &Estado, por_segundo: f64) {
    use std::io::Write;
    print!(
        "\r{} seeds avaliadas, {} salvas, {} descartadas, {:.0} por segundo   ",
        e.proxima_seed, e.salvas, e.descartadas, por_segundo
    );
    let _ = std::io::stdout().flush();
}

fn ranking(o: &Opcoes) -> Result<(), Box<dyn Error>> {
    let e = estado::ler(&o.pasta)?.ok_or("nenhuma busca salva nesta pasta")?;
    println!(
        "{} seeds avaliadas em {:.1} h, {} salvas, {} descartadas. Concursos até {}.\n",
        e.proxima_seed, e.segundos / 3600.0, e.salvas, e.descartadas, e.ate_concurso
    );
    println!("  # {:>14} {:>8} {:>10} {:>7}  posições", "seed", "dezenas", "sequência", "melhor");
    for (i, n) in e.ranking.iter().take(20).enumerate() {
        println!(
            "{:>3} {:>14} {:>8} {:>10} {:>7}  {}",
            i + 1, n.seed, n.total, n.sequencia, n.melhor, lista(&n.posicoes)
        );
    }
    Ok(())
}

fn ver(o: &Opcoes) -> Result<(), Box<dyn Error>> {
    let seed = argumento(o, 1, "SEED")?;
    let todos = carregar(o.dados.as_deref())?;
    // Sem opções, usa a configuração da busca salva.
    let salva = estado::ler(&o.pasta)?.map(|e| e.config);
    let dezenas = o.dezenas.or(salva.as_ref().map(|c| c.dezenas)).unwrap_or(6);
    let reserva = o.reserva.or(salva.map(|c| c.reserva)).unwrap_or(0);
    let (busca, _) = separar(&todos, reserva)?;
    let n = avaliar(seed, busca, dezenas, &mut Vec::new());
    mostrar(&n, &todos, reserva)?;
    println!("\nÚltimos concursos:");
    for c in &todos[todos.len().saturating_sub(10)..] {
        let b = n.bilhete(c.concurso);
        let certas: Vec<u8> = c.dezenas.iter().copied().filter(|d| b.contains(d)).collect();
        println!(
            "  {} ({})  bilhete {}  sorteio {}  acertos {} [{}]",
            c.concurso, c.data, lista(&b), lista(&c.dezenas), certas.len(), lista(&certas)
        );
    }
    Ok(())
}

fn argumento<T: std::str::FromStr>(o: &Opcoes, i: usize, nome: &str) -> Result<T, Box<dyn Error>> {
    let v = o.posicionais.get(i).ok_or(format!("falta {nome}. Veja --ajuda"))?;
    v.parse().map_err(|_| format!("{nome} inválido: {v}").into())
}

fn numero(o: &Opcoes) -> Result<(), Box<dyn Error>> {
    let (seed, concurso) = (argumento(o, 1, "SEED")?, argumento(o, 2, "CONCURSO")?);
    let posicao: usize = argumento(o, 3, "POSICAO")?;
    if !(1..=60).contains(&posicao) {
        return Err("POSICAO deve ficar entre 1 e 60".into());
    }
    println!("{}", sorteio::dezenas_por_posicao(seed, concurso)[posicao - 1]);
    Ok(())
}

fn main() {
    let r = ler_opcoes().and_then(|o| match o.posicionais.first().map(String::as_str) {
        None | Some("buscar") => buscar(&o),
        Some("ranking") => ranking(&o),
        Some("ver") => ver(&o),
        Some("numero") => numero(&o),
        Some(c) => Err(format!("comando desconhecido: {c}. Veja --ajuda").into()),
    });
    if let Err(e) = r {
        eprintln!("Erro: {e}");
        std::process::exit(1);
    }
}
