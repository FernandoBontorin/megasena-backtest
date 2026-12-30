use buscador::avaliacao::{avaliar, conferir, Concurso, Nota};
use buscador::busca::{carregar, pasta_padrao, separar, threads_padrao, Busca, Falha};
use buscador::estado::{self, Config, Estado};
use buscador::sorteio;
use std::path::PathBuf;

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
  --pasta DIR   onde salvar o progresso (padrão dados-seeds, no projeto)
  --dados ARQ   JSON dos concursos (padrão assets/megasena.json)";

const LOTE_POR_THREAD: u64 = 4096;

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

fn ler_opcoes() -> Result<Opcoes, Falha> {
    let mut o = Opcoes {
        posicionais: Vec::new(),
        dezenas: None,
        sequencia: 6,
        reserva: None,
        threads: threads_padrao(),
        lotes: None,
        pasta: pasta_padrao(),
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

fn lista(v: &[u8]) -> String {
    v.iter().map(|d| format!("{d:02}")).collect::<Vec<_>>().join(" ")
}

fn mostrar(n: &Nota, todos: &[Concurso], reserva: usize) -> Result<(), Falha> {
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

fn buscar(o: &Opcoes) -> Result<(), Falha> {
    let reserva = o.reserva.unwrap_or(0);
    let config = Config {
        versao: sorteio::VERSAO,
        dezenas: o.dezenas.unwrap_or(6),
        sequencia: o.sequencia,
        reserva,
    };
    let mut b = Busca::abrir(carregar(o.dados.as_deref())?, &config, &o.pasta)?;

    if b.estado.proxima_seed > 0 {
        println!("Retomando da seed {} ({} salvas).", b.estado.proxima_seed, b.estado.salvas);
    }
    if b.recalculada {
        println!("Os concursos mudaram, e o ranking foi recalculado.");
    }
    println!(
        "Buscando com {} threads em {} concursos. Ctrl+C encerra; o progresso fica em {}.\n",
        o.threads,
        b.concursos().len(),
        o.pasta.display()
    );
    if let Some(n) = b.estado.ranking.first() {
        mostrar(n, &b.todos, reserva)?;
    }

    let mut lotes = 0;
    while o.lotes.is_none_or(|max| lotes < max) {
        let lote = b.avancar(LOTE_POR_THREAD * o.threads as u64, o.threads)?;
        b.salvar()?;
        if let Some(n) = b.estado.ranking.first().filter(|_| lote.nova_melhor) {
            println!("\r{:<78}\rNova melhor seed", "");
            mostrar(n, &b.todos, reserva)?;
        }
        resumo(&b.estado, lote.por_segundo);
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

fn ranking(o: &Opcoes) -> Result<(), Falha> {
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

fn ver(o: &Opcoes) -> Result<(), Falha> {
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

fn argumento<T: std::str::FromStr>(o: &Opcoes, i: usize, nome: &str) -> Result<T, Falha> {
    let v = o.posicionais.get(i).ok_or(format!("falta {nome}. Veja --ajuda"))?;
    v.parse().map_err(|_| format!("{nome} inválido: {v}").into())
}

fn numero(o: &Opcoes) -> Result<(), Falha> {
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
