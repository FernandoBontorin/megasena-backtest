use buscador::avaliacao::{
    avaliar, conferir, mesclar, preco, Concurso, Nota, COMBINACOES, MAIOR_BILHETE, MENOR_BILHETE,
};
use buscador::busca::{
    carregar, pasta_padrao, refazer_pares, refazer_premiadas, refazer_rankings, separar, Busca, Falha,
};
use buscador::estado::{self, Config, Estado};
use buscador::sorteio;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const AJUDA: &str = "\
Busca seeds cujas posições fixas acertam mais dezenas da Mega-Sena.

Uso:
  buscador [buscar] [opções]            busca sem parar (Ctrl+C encerra)
  buscador ranking [opções]             mostra as melhores seeds salvas
  buscador mesclado [opções]            bilhete com as melhores posições de
                                        todas as seeds
  buscador ver SEED [opções]            detalha uma seed e o próximo bilhete
  buscador numero SEED CONCURSO POSICAO devolve a dezena (posição de 1 a 60)

Opções:
  --dezenas N   tamanho do bilhete mostrado, de 6 a 20. A busca mantém um
                ranking para cada tamanho, então mudar não recomeça nada
  --premio F    ordena pelos prêmios ganhos nas faixas F, como quadra,quina
                ou sena. Use nao para voltar às dezenas acertadas. Com ele, a busca
                anda na metade da velocidade
  --gpu N       uso da placa de vídeo, de 0 (desligada) a 100% (padrão 100)
  --threads N   núcleos do processador em uso; 0 deixa só a placa (padrão:
                metade). A placa e o processador trabalham juntos
  --sequencia N concursos seguidos acertados pela mesma posição para salvar a
                seed, de 1 a 30 (padrão 10)
  --reserva N   deixa os últimos N concursos fora da busca, para testar (padrão 0)
  --lotes N     para depois de N lotes (padrão: não para)
  --pasta DIR   onde salvar o progresso (padrão dados-seeds-v3, no projeto)
  --dados ARQ   JSON dos concursos (padrão assets/megasena.json)";

const ENTRE_GRAVACOES: Duration = Duration::from_secs(3);
/// Mais seeds que isso em um terminal só encheria a tela.
const LINHAS_DO_RANKING: usize = 20;

struct Opcoes {
    posicionais: Vec<String>,
    dezenas: Option<usize>,
    /// Combinação de faixas, ou 0 para ordenar pelas dezenas acertadas.
    premio: Option<usize>,
    gpu: Option<u32>,
    sequencia: Option<u32>,
    reserva: Option<usize>,
    threads: Option<usize>,
    lotes: Option<u64>,
    pasta: PathBuf,
    dados: Option<PathBuf>,
}

fn ler_opcoes() -> Result<Opcoes, Falha> {
    let mut o = Opcoes {
        posicionais: Vec::new(),
        dezenas: None,
        premio: None,
        gpu: None,
        sequencia: None,
        reserva: None,
        threads: None,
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
            "--premio" => o.premio = Some(ler_faixas(&v)?),
            "--gpu" => o.gpu = Some(v.parse().map_err(invalido)?),
            "--sequencia" => o.sequencia = Some(v.parse().map_err(invalido)?),
            "--reserva" => o.reserva = Some(v.parse().map_err(invalido)?),
            "--threads" => o.threads = Some(v.parse().map_err(invalido)?),
            "--lotes" => o.lotes = Some(v.parse().map_err(invalido)?),
            "--pasta" => o.pasta = v.into(),
            "--dados" => o.dados = Some(v.into()),
            _ => return Err(format!("opção desconhecida: {a}. Veja --ajuda").into()),
        }
    }
    if !(MENOR_BILHETE..=MAIOR_BILHETE).contains(&o.dezenas.unwrap_or(MENOR_BILHETE)) {
        return Err("--dezenas deve ficar entre 6 e 20".into());
    }
    if o.gpu.is_some_and(|g| g > 100) {
        return Err("--gpu deve ficar entre 0 e 100".into());
    }
    if o.gpu == Some(0) && o.threads == Some(0) {
        return Err("--gpu e --threads não podem ser 0 ao mesmo tempo".into());
    }
    Ok(o)
}

fn ler_faixas(v: &str) -> Result<usize, Falha> {
    if v == "nao" {
        return Ok(0);
    }
    v.split(',').try_fold(0, |soma, faixa| match faixa {
        "quadra" => Ok(soma | 1),
        "quina" => Ok(soma | 2),
        "sena" => Ok(soma | 4),
        _ => Err(format!("faixa desconhecida em --premio: {faixa}. Use quadra, quina e sena").into()),
    })
}

fn reais(centavos: u64) -> String {
    format!("{},{:02}", centavos / 100, centavos % 100)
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
    println!("  custo do bilhete      R$ {},00", preco(n.posicoes.len()));
    Ok(())
}

fn buscar(o: &Opcoes) -> Result<(), Falha> {
    let padrao = Config::default();
    let config = Config {
        versao: sorteio::VERSAO,
        sequencia: o.sequencia.unwrap_or(padrao.sequencia),
        reserva: o.reserva.unwrap_or(padrao.reserva),
    };
    let mut b = Busca::abrir(carregar(o.dados.as_deref())?, &config, &o.pasta)?;
    if o.gpu.is_some() || o.threads.is_some() {
        b.usar(o.gpu.unwrap_or(b.estado.uso_gpu), o.threads.unwrap_or(b.estado.nucleos));
    }
    if let Some(d) = o.dezenas {
        b.estado.dezenas = d;
    }
    if let Some(faixas) = o.premio {
        b.estado.por_premio = faixas > 0;
        b.estado.mesclado = false;
        if faixas > 0 {
            b.estado.faixas = faixas;
        }
    }
    if let Some(e) = b.falha_da_gpu.take() {
        println!("Sem placa de vídeo ({e}). A busca vai usar só o processador.");
    }

    if b.estado.proxima_seed > 0 {
        println!("Retomando da seed {} ({} salvas).", b.estado.proxima_seed, b.estado.salvas);
    }
    if b.recalculada {
        println!("Os concursos mudaram, e o ranking foi recalculado.");
    }
    println!(
        "Buscando com {} em {} concursos. Ctrl+C encerra; o progresso fica em {}.\n",
        motores(&b),
        b.concursos().len(),
        o.pasta.display()
    );
    let mut campea = b.ranking().first().map(|n| n.seed);
    if let Some(n) = b.ranking().first() {
        mostrar(n, &b.todos, config.reserva)?;
    }

    let mut lotes = 0;
    let mut por_segundo = 0.0;
    let mut gravado = Instant::now();
    while o.lotes.is_none_or(|max| lotes < max) {
        let lote = b.avancar(b.proximo_lote(por_segundo))?;
        por_segundo = lote.por_segundo;
        lotes += 1;
        if let Some(e) = b.falha_da_gpu.take() {
            println!("\nA placa de vídeo parou ({e}). A busca continua no processador.");
        }
        if gravado.elapsed() < ENTRE_GRAVACOES && o.lotes != Some(lotes) {
            continue;
        }
        b.salvar()?;
        gravado = Instant::now();
        if let Some(n) = b.ranking().first().filter(|n| Some(n.seed) != campea) {
            println!("\r{:<78}\rNova melhor seed", "");
            mostrar(n, &b.todos, config.reserva)?;
            campea = Some(n.seed);
        }
        resumo(&b.estado, por_segundo);
    }
    println!();
    Ok(())
}

/// O que está em uso, como "NVIDIA GeForce RTX 2070 (100%) e 6 núcleos".
fn motores(b: &Busca) -> String {
    let gpu = b.gpu().map(|g| format!("{g} ({}%)", b.estado.uso_gpu));
    let cpu = Some(b.estado.nucleos).filter(|&n| n > 0).map(|n| format!("{n} núcleos"));
    [gpu, cpu].into_iter().flatten().collect::<Vec<_>>().join(" e ")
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
    let todos = carregar(o.dados.as_deref())?;
    let (busca, _) = separar(&todos, e.config.reserva)?;
    let dezenas = o.dezenas.unwrap_or(e.dezenas);
    println!(
        "{} seeds avaliadas em {:.1} h, {} salvas, {} descartadas. Concursos até {}.",
        e.proxima_seed, e.segundos / 3600.0, e.salvas, e.descartadas, e.ate_concurso
    );
    println!("Bilhetes de {dezenas} dezenas, R$ {},00 cada.\n", preco(dezenas));
    let faixas = o.premio.unwrap_or(if e.por_premio { e.faixas } else { 0 });
    if (1..=COMBINACOES).contains(&faixas) {
        return ranking_por_premio(&e, faixas, dezenas, busca);
    }
    println!("  # {:>16} {:>8} {:>10} {:>7}  posições", "seed", "dezenas", "sequência", "melhor");
    let rankings = refazer_rankings(&e.rankings, busca);
    for (i, n) in rankings[dezenas - MENOR_BILHETE].iter().take(LINHAS_DO_RANKING).enumerate() {
        println!(
            "{:>3} {:>16} {:>8} {:>10} {:>7}  {}",
            i + 1, n.seed, n.total, n.sequencia, n.melhor, lista(&n.posicoes)
        );
    }
    Ok(())
}

fn ranking_por_premio(
    e: &Estado,
    faixas: usize,
    dezenas: usize,
    busca: &[Concurso],
) -> Result<(), Falha> {
    let salvo = e
        .premios
        .get(dezenas - MENOR_BILHETE)
        .filter(|p| p.visto_ate > 0)
        .ok_or("este ranking ainda não existe. Rode a busca com --premio e o mesmo --dezenas")?;
    println!(
        "  # {:>16} {:>18} {:>7} {:>7} {:>6}  posições",
        "seed", "prêmios (R$)", "quadras", "quinas", "senas"
    );
    let premiadas = refazer_premiadas(&salvo.rankings, dezenas, busca);
    for (i, p) in premiadas[faixas - 1].iter().take(LINHAS_DO_RANKING).enumerate() {
        let [quadras, quinas, senas] = p.premios();
        println!(
            "{:>3} {:>16} {:>18} {quadras:>7} {quinas:>7} {senas:>6}  {}",
            i + 1, p.nota.seed, reais(p.ganho), lista(&p.nota.posicoes)
        );
    }
    let faltam = salvo.rever.iter().map(|(a, b)| b - a).sum::<u64>() + e.proxima_seed - salvo.visto_ate;
    if faltam > 0 {
        println!("\nFaltam rever {faltam} seeds para este ranking.");
    }
    Ok(())
}

fn mesclado(o: &Opcoes) -> Result<(), Falha> {
    let e = estado::ler(&o.pasta)?.ok_or("nenhuma busca salva nesta pasta")?;
    let salvos = e.pares.ok_or("esta busca é da versão 3.0. Rode a busca para criar o ranking")?;
    let todos = carregar(o.dados.as_deref())?;
    let (busca, _) = separar(&todos, e.config.reserva)?;
    let proximo = todos.last().ok_or("sem concursos")?.concurso + 1;
    let dezenas = o.dezenas.unwrap_or(e.dezenas);
    let pares = refazer_pares(&salvos.ranking, busca);
    let usados = mesclar(&pares, dezenas, proximo);

    let mut bilhete: Vec<u8> = usados.iter().map(|&i| pares[i].dezena(proximo)).collect();
    bilhete.sort_unstable();
    println!("Bilhete mesclado para o {proximo}: {}", lista(&bilhete));
    println!("Custo: R$ {},00\n", preco(dezenas));
    println!("  # dezena {:>16} {:>8} {:>8} {:>10}", "seed", "posição", "acertos", "sequência");
    for (i, p) in pares.iter().enumerate().take(usados.last().map_or(0, |i| i + 1)) {
        println!(
            "{:>3} {:>6} {:>16} {:>8} {:>8} {:>10}{}",
            i + 1,
            format!("{:02}", p.dezena(proximo)),
            p.seed,
            format!("{:02}", p.posicao),
            p.acertos,
            p.sequencia,
            if usados.contains(&i) { "" } else { "  repetida" }
        );
    }
    println!("\nAo acaso, uma posição acertaria {:.0} vezes.", busca.len() as f64 / 10.0);
    let faltam = salvos.rever_ate - salvos.revisto;
    if faltam > 0 {
        println!("Faltam rever {faltam} seeds avaliadas antes de este ranking existir.");
    }
    Ok(())
}

fn ver(o: &Opcoes) -> Result<(), Falha> {
    let seed = argumento(o, 1, "SEED")?;
    let todos = carregar(o.dados.as_deref())?;
    // Sem opções, usa a configuração da busca salva.
    let salva = estado::ler(&o.pasta)?;
    let dezenas = o.dezenas.or(salva.as_ref().map(|e| e.dezenas)).unwrap_or(MENOR_BILHETE);
    let reserva = o.reserva.or(salva.map(|e| e.config.reserva)).unwrap_or(0);
    let (busca, _) = separar(&todos, reserva)?;
    let n = avaliar(seed, busca, dezenas);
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
        Some("mesclado") => mesclado(&o),
        Some("ver") => ver(&o),
        Some("numero") => numero(&o),
        Some(c) => Err(format!("comando desconhecido: {c}. Veja --ajuda").into()),
    });
    if let Err(e) = r {
        eprintln!("Erro: {e}");
        std::process::exit(1);
    }
}
