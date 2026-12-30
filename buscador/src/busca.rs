//! A busca em si, usada pela linha de comando e pela janela.

use crate::avaliacao::{Analise, Concurso, Nota, Par, Premiada, COMBINACOES, MENOR_BILHETE};
use crate::estado::{nucleos, Config, Estado, Pares, Pasta, Premios, TAMANHO_RANKING};
use crate::gpu::{self, Gpu};
use crate::motor::{self, CortesPremio, Filtro, Tabela, MAIOR_SEQUENCIA, MAXIMO_CONCURSOS, TAMANHOS};
use crate::sorteio;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::error::Error;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub type Falha = Box<dyn Error + Send + Sync>;

/// Seeds comparadas entre GPU e CPU ao ligar a GPU.
const CONFERENCIA: u64 = 1 << 14;
/// Tempo que um lote deve levar.
const SEGUNDOS_POR_LOTE: f64 = 0.15;
const DADOS: &str = "assets/megasena.json";

impl Default for Config {
    fn default() -> Self {
        Config { versao: sorteio::VERSAO, sequencia: 10, reserva: 0 }
    }
}

/// A pasta do projeto, procurada a partir da pasta atual e do executável.
pub fn raiz() -> Option<PathBuf> {
    let partidas = [std::env::current_dir().ok(), std::env::current_exe().ok()];
    partidas
        .iter()
        .flatten()
        .flat_map(|p| p.ancestors())
        .find(|p| p.join(DADOS).is_file())
        .map(Path::to_path_buf)
}

pub fn pasta_padrao() -> PathBuf {
    raiz().unwrap_or_default().join("dados-seeds-v3")
}

pub fn carregar(dados: Option<&Path>) -> Result<Vec<Concurso>, Falha> {
    let caminho = match dados {
        Some(p) => p.to_path_buf(),
        None => raiz()
            .ok_or("não encontrei assets/megasena.json. Mantenha o programa na pasta do projeto ou use --dados")?
            .join(DADOS),
    };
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
pub fn separar(todos: &[Concurso], reserva: usize) -> Result<(&[Concurso], &[Concurso]), Falha> {
    if reserva >= todos.len() {
        return Err("--reserva não pode incluir todos os concursos".into());
    }
    Ok(todos.split_at(todos.len() - reserva))
}

pub struct Busca {
    pub todos: Vec<Concurso>,
    pub estado: Estado,
    /// O arquivo de concursos mudou desde a última vez, e o ranking foi refeito.
    pub recalculada: bool,
    /// Por que a GPU não está em uso, se ela falhou.
    pub falha_da_gpu: Option<String>,
    gpu: Option<Gpu>,
    tabela: Tabela,
    /// Um ranking para cada tamanho de bilhete.
    rankings: Vec<Vec<Nota>>,
    /// As melhores posições entre todas as seeds.
    pares: Vec<Par>,
    /// Seeds avaliadas antes de existir o ranking de pares, ainda por rever.
    rever: Range<u64>,
    /// Para cada tamanho de bilhete, um ranking por combinação de faixas.
    premiadas: Vec<[Vec<Premiada>; COMBINACOES]>,
    descobertas: Descobertas,
    analise: Analise,
    pasta: Pasta,
    pendentes: Vec<Nota>,
}

/// Identifica um ranking.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ranking {
    /// Dezenas acertadas, para um tamanho de bilhete.
    Acertos(usize),
    Pares,
    /// Tamanho do bilhete e combinação de faixas.
    Premios(usize, usize),
}

/// Quando cada linha entrou em cada ranking: (ranking, seed, posição). Só para
/// mostrar na tela, então fica na memória e se perde ao fechar.
type Descobertas = HashMap<(Ranking, u64, u8), Instant>;
/// Acima disto, as linhas que já saíram dos rankings são esquecidas.
const MAXIMO_DESCOBERTAS: usize = 50_000;

/// Para quais rankings uma parte da busca vale.
#[derive(Clone, Copy)]
struct Alvo {
    /// Seeds novas: contam nos totais e em todos os rankings de acertos.
    novas: bool,
    pares: bool,
    premios: bool,
}

/// Seeds por segundo de um lote.
pub struct Lote {
    pub por_segundo: f64,
    pub na_gpu: f64,
}

impl Busca {
    /// Abre com o uso de GPU e CPU da última vez. Sem GPU, segue só na CPU.
    pub fn abrir(todos: Vec<Concurso>, config: &Config, pasta: &Path) -> Result<Self, Falha> {
        if !(1..=MAIOR_SEQUENCIA).contains(&config.sequencia) {
            return Err(format!("a sequência deve ficar entre 1 e {MAIOR_SEQUENCIA}").into());
        }
        let (concursos, _) = separar(&todos, config.reserva)?;
        if concursos.len() > MAXIMO_CONCURSOS {
            return Err(format!("o buscador aceita até {MAXIMO_CONCURSOS} concursos").into());
        }
        let ate = concursos.last().ok_or("sem concursos")?.concurso;
        let (pasta, mut estado) = Pasta::abrir(pasta, config, ate)?;
        let recalculada = estado.ate_concurso != ate;
        estado.ate_concurso = ate;
        let pares = estado
            .pares
            .take()
            .unwrap_or(Pares { rever_ate: estado.proxima_seed, ..Pares::default() });
        estado.premios.resize(TAMANHOS, Premios::default());
        let premiadas = estado
            .premios
            .iter()
            .enumerate()
            .map(|(i, p)| refazer_premiadas(&p.rankings, i + MENOR_BILHETE, concursos))
            .collect();
        let mut b = Busca {
            premiadas,
            descobertas: HashMap::new(),
            tabela: Tabela::nova(concursos, config.sequencia),
            rankings: refazer_rankings(&estado.rankings, concursos),
            rever: pares.revisto..pares.rever_ate,
            pares: refazer_pares(&pares.ranking, concursos),
            todos,
            estado,
            recalculada,
            falha_da_gpu: None,
            gpu: None,
            analise: Analise::default(),
            pasta,
            pendentes: Vec::new(),
        };
        b.usar(b.estado.uso_gpu, b.estado.nucleos);
        Ok(b)
    }

    pub fn concursos(&self) -> &[Concurso] {
        &self.todos[..self.todos.len() - self.estado.config.reserva]
    }

    /// As melhores seeds para o tamanho de bilhete em `estado.dezenas`.
    pub fn ranking(&self) -> &[Nota] {
        &self.rankings[self.estado.dezenas - MENOR_BILHETE]
    }

    /// As melhores posições entre todas as seeds avaliadas.
    pub fn pares(&self) -> &[Par] {
        &self.pares
    }

    /// Seeds já avaliadas que ainda não contam no ranking de pares.
    pub fn por_rever(&self) -> u64 {
        self.rever.end - self.rever.start
    }

    /// As seeds que mais ganharam nas faixas de `estado.faixas`.
    pub fn premiadas(&self) -> &[Premiada] {
        &self.premiadas[self.estado.dezenas - MENOR_BILHETE][self.estado.faixas - 1]
    }

    /// Quando a linha entrou no ranking, se foi depois de abrir o programa. A
    /// posição só importa no ranking de pares; nos outros é 0.
    pub fn descoberta(&self, ranking: Ranking, seed: u64, posicao: u8) -> Option<Instant> {
        self.descobertas.get(&(ranking, seed, posicao)).copied()
    }

    /// Contar prêmios quase dobra o trabalho, então só com o ranking na tela.
    pub fn contando_premios(&self) -> bool {
        self.estado.por_premio && !self.estado.mesclado
    }

    /// Seeds já avaliadas que ainda não contam nos rankings por prêmios do
    /// tamanho de bilhete atual.
    pub fn premios_por_rever(&self) -> u64 {
        let p = &self.estado.premios[self.estado.dezenas - MENOR_BILHETE];
        p.rever.iter().map(|(a, b)| b - a).sum::<u64>() + self.estado.proxima_seed - p.visto_ate
    }

    pub fn gpu(&self) -> Option<&str> {
        self.gpu.as_ref().map(|g| g.nome.as_str())
    }

    /// Define o uso da GPU, em %, e os núcleos da CPU. Os dois trabalham juntos,
    /// e 0 desliga. Se nada ficasse ligado, a CPU assume com metade dos núcleos.
    pub fn usar(&mut self, uso_gpu: u32, nucleos_em_uso: usize) {
        self.falha_da_gpu = None;
        self.estado.uso_gpu = uso_gpu.min(100);
        self.estado.nucleos = nucleos_em_uso.min(nucleos());
        if uso_gpu == 0 {
            self.gpu = None;
        } else if self.gpu.is_none() {
            match self.abrir_gpu() {
                Ok(g) => self.gpu = Some(g),
                Err(e) => self.falha_da_gpu = Some(e),
            }
        }
        self.garantir_cpu();
    }

    fn garantir_cpu(&mut self) {
        if self.gpu.is_none() && self.estado.nucleos == 0 {
            self.estado.nucleos = nucleos().div_ceil(2);
        }
    }

    /// Só aceita a placa se ela der o mesmo resultado da CPU em um lote de teste.
    fn abrir_gpu(&mut self) -> Result<Gpu, String> {
        let mut gpu = Gpu::abrir(&self.tabela)?;
        // Cortes no meio da distribuição, para haver seeds dos dois lados.
        self.analise.analisar(0, &self.todos[..self.tabela.sais.len()]);
        let mut cortes = [0; TAMANHOS + 1];
        for (i, c) in cortes.iter_mut().enumerate() {
            *c = 20 + if i < TAMANHOS {
                self.analise.total(i + MENOR_BILHETE)
            } else {
                self.analise.pares(0).next().map_or(0, |p| p.acertos)
            };
        }
        let nota = self.analise.nota(9, &self.todos[..self.tabela.sais.len()]);
        let premio = CortesPremio::novo(9, |i| 2 * Premiada::nova(nota.clone(), i + 1).ganho + 1);
        let filtro = Filtro { cortes, premio: Some(premio) };
        // Os dois cálculos da placa são conferidos.
        let sem_premio = Filtro { cortes, premio: None };
        let conferidas = nucleos().div_ceil(2);
        if gpu.filtrar(&sem_premio, 0, CONFERENCIA)?
            != motor::filtrar(&self.tabela, &sem_premio, 0, CONFERENCIA, conferidas)
        {
            return Err(format!("{} calculou resultados diferentes do processador", gpu.nome));
        }
        let cpu = motor::filtrar(&self.tabela, &filtro, 0, CONFERENCIA, nucleos().div_ceil(2));
        if gpu.filtrar(&filtro, 0, CONFERENCIA)? != cpu {
            return Err(format!("{} calculou resultados diferentes do processador", gpu.nome));
        }
        Ok(gpu)
    }

    /// Quantas seeds avaliar por vez, dada a velocidade do último lote.
    pub fn proximo_lote(&self, por_segundo: f64) -> u64 {
        ((por_segundo * SEGUNDOS_POR_LOTE) as u64).clamp(4096, 1 << 24)
    }

    /// Avalia as próximas seeds. O resultado só vai para o disco em `salvar`.
    ///
    /// Enquanto houver seeds para rever, parte do lote é para elas.
    pub fn avancar(&mut self, seeds: u64) -> Result<Lote, Falha> {
        let relogio = Instant::now();
        let premios = self.contando_premios();
        let tamanho = self.estado.dezenas - MENOR_BILHETE;
        if premios {
            // O que foi avaliado com este ranking fora da tela fica para rever.
            let (p, proxima) = (&mut self.estado.premios[tamanho], self.estado.proxima_seed);
            if p.visto_ate < proxima {
                p.rever.push((p.visto_ate, proxima));
                p.visto_ate = proxima;
            }
        }
        let dos_premios = if premios { self.premios_por_rever().min(seeds / 4 * 3) } else { 0 };
        let dos_pares = self.por_rever().min((seeds - dos_premios) / 2);
        let novas = seeds - dos_premios - dos_pares;
        let fim = self.estado.proxima_seed.checked_add(novas).ok_or("todas as seeds foram avaliadas")?;

        let mut na_gpu = 0;
        let mut faltam = dos_premios;
        while faltam > 0 {
            let (a, ate) = self.estado.premios[tamanho].rever[0];
            let b = self.fim_da_parte(a, ate.min(a + faltam));
            na_gpu += self.avaliar_parte(a, b, Alvo { novas: false, pares: false, premios: true });
            faltam -= b - a;
            let rever = &mut self.estado.premios[tamanho].rever;
            rever[0].0 = b;
            if b == ate {
                rever.remove(0);
            }
        }
        let ate = self.rever.start + dos_pares;
        while self.rever.start < ate {
            let a = self.rever.start;
            let b = self.fim_da_parte(a, ate);
            na_gpu += self.avaliar_parte(a, b, Alvo { novas: false, pares: true, premios: false });
            self.rever.start = b;
        }
        while self.estado.proxima_seed < fim {
            let a = self.estado.proxima_seed;
            let b = self.fim_da_parte(a, fim);
            na_gpu += self.avaliar_parte(a, b, Alvo { novas: true, pares: true, premios });
            self.estado.proxima_seed = b;
            if premios {
                self.estado.premios[tamanho].visto_ate = b;
            }
        }        let segundos = relogio.elapsed().as_secs_f64();
        self.estado.segundos += segundos;
        Ok(Lote { por_segundo: seeds as f64 / segundos, na_gpu: na_gpu as f64 / segundos })
    }

    /// No começo quase toda seed entra em um ranking. Com partes pequenas, os
    /// cortes sobem logo, e poucas precisam da análise completa. Vale o
    /// ranking que viu menos seeds.
    fn fim_da_parte(&self, inicio: u64, ate: u64) -> u64 {
        let mut vistas = self.estado.proxima_seed - self.por_rever();
        if self.contando_premios() {
            vistas = vistas.min(self.estado.proxima_seed - self.premios_por_rever());
        }
        inicio.saturating_add(vistas.clamp(1024, gpu::MAXIMO)).min(ate)
    }

    /// Devolve quantas seeds a GPU avaliou.
    fn avaliar_parte(&mut self, inicio: u64, fim: u64, alvo: Alvo) -> u64 {
        let filtro = self.filtro(alvo);
        let (uso, threads) = (self.estado.uso_gpu, self.estado.nucleos);
        let gpu = &mut self.gpu;
        let (mut passaram, r) =
            motor::dividir(&self.tabela, &filtro, inicio, fim, threads, |fila| {
                gpu.as_mut().map(|g| g.trabalhar(&filtro, inicio, fim, fila, uso))
            });
        let na_gpu = match r {
            None => 0,
            Some(Ok((v, avaliadas))) => {
                passaram.extend(v);
                avaliadas
            }
            Some(Err(e)) => {
                // Não dá para saber o que a placa terminou: refaz tudo na CPU.
                self.gpu = None;
                self.falha_da_gpu = Some(e);
                self.garantir_cpu();
                let n = self.estado.nucleos;
                passaram = motor::filtrar(&self.tabela, &filtro, inicio, fim, n);
                0
            }
        };
        passaram.sort_unstable();
        // A análise completa decide. O filtro só evita fazê-la para todas.
        let concursos = &self.todos[..self.todos.len() - self.estado.config.reserva];
        let mut salvas = 0;
        let agora = Instant::now();
        let descobertas = &mut self.descobertas;
        for seed in passaram {
            self.analise.analisar(seed, concursos);
            if alvo.pares {
                for p in self.analise.pares(filtro.cortes[TAMANHOS]) {
                    if oferecer(&mut self.pares, p, Par::ordem) {
                        descobertas.insert((Ranking::Pares, seed, p.posicao), agora);
                    }
                }
            }
            if alvo.premios {
                let dezenas = self.estado.dezenas;
                let nota = self.analise.nota(dezenas, concursos);
                for (i, r) in self.premiadas[dezenas - MENOR_BILHETE].iter_mut().enumerate() {
                    let p = Premiada::nova(nota.clone(), i + 1);
                    if p.ganho > 0 && oferecer(r, p, Premiada::ordem) {
                        descobertas.insert((Ranking::Premios(dezenas, i + 1), seed, 0), agora);
                    }
                }
            }
            if !alvo.novas {
                continue;
            }
            for (i, r) in self.rankings.iter_mut().enumerate() {
                let dezenas = i + MENOR_BILHETE;
                if self.analise.total(dezenas) >= corte(r, |n| n.total) {
                    if oferecer(r, self.analise.nota(dezenas, concursos), Nota::ordem) {
                        descobertas.insert((Ranking::Acertos(dezenas), seed, 0), agora);
                    }
                }
            }
            let n = self.analise.nota(MENOR_BILHETE, concursos);
            if n.sequencia >= self.tabela.sequencia {
                self.pendentes.push(n);
                salvas += 1;
            }
        }
        if alvo.novas {
            self.estado.salvas += salvas;
            self.estado.descartadas += fim - inicio - salvas;
        }
        if self.descobertas.len() > MAXIMO_DESCOBERTAS {
            self.esquecer_as_que_sairam();
        }
        na_gpu
    }

    fn esquecer_as_que_sairam(&mut self) {
        let mut atuais = Descobertas::new();
        let mut manter = |chave| {
            if let Some(&quando) = self.descobertas.get(&chave) {
                atuais.insert(chave, quando);
            }
        };
        self.pares.iter().for_each(|p| manter((Ranking::Pares, p.seed, p.posicao)));
        for i in 0..TAMANHOS {
            let dezenas = i + MENOR_BILHETE;
            self.rankings[i].iter().for_each(|n| manter((Ranking::Acertos(dezenas), n.seed, 0)));
            for (j, r) in self.premiadas[i].iter().enumerate() {
                r.iter().for_each(|p| manter((Ranking::Premios(dezenas, j + 1), p.nota.seed, 0)));
            }
        }
        self.descobertas = atuais;
    }

    /// O mínimo para entrar nos rankings do alvo. Os outros não deixam passar.
    fn filtro(&self, alvo: Alvo) -> Filtro {
        let cortes = std::array::from_fn(|i| match self.rankings.get(i) {
            Some(r) if alvo.novas => corte(r, |n| n.total),
            None if alvo.pares => corte(&self.pares, |p| p.acertos),
            _ => u32::MAX,
        });
        let dezenas = self.estado.dezenas;
        let premio = alvo.premios.then(|| {
            let rankings = &self.premiadas[dezenas - MENOR_BILHETE];
            // Quem não ganhou nada não entra, mesmo com lugar sobrando.
            CortesPremio::novo(dezenas, |i| corte(&rankings[i], |p| p.ganho).max(1))
        });
        Filtro { cortes, premio }
    }
    /// Depois de um erro aqui, descarte a busca e abra outra: o disco tem a
    /// última versão completa.
    pub fn salvar(&mut self) -> Result<(), Falha> {
        self.estado.rankings =
            self.rankings.iter().map(|r| r.iter().map(|n| n.seed).collect()).collect();
        self.estado.pares = Some(Pares {
            ranking: self.pares.iter().map(|p| (p.seed, p.posicao)).collect(),
            revisto: self.rever.start,
            rever_ate: self.rever.end,
        });
        for (p, r) in self.estado.premios.iter_mut().zip(&self.premiadas) {
            p.rankings = r.each_ref().map(|r| r.iter().map(|p| p.nota.seed).collect());
        }
        self.pasta.salvar(&self.pendentes, &mut self.estado)?;
        self.pendentes.clear();
        Ok(())
    }
}

/// As notas das seeds salvas, com os concursos atuais.
pub fn refazer_rankings(seeds: &[Vec<u64>], concursos: &[Concurso]) -> Vec<Vec<Nota>> {
    let mut a = Analise::default();
    (0..TAMANHOS)
        .map(|i| {
            let mut r = Vec::new();
            for &s in seeds.get(i).into_iter().flatten() {
                a.analisar(s, concursos);
                oferecer(&mut r, a.nota(i + MENOR_BILHETE, concursos), Nota::ordem);
            }
            r
        })
        .collect()
}

/// O mesmo para os pares salvos.
pub fn refazer_pares(pares: &[(u64, u8)], concursos: &[Concurso]) -> Vec<Par> {
    let mut a = Analise::default();
    let mut r = Vec::new();
    for &(seed, posicao) in pares {
        a.analisar(seed, concursos);
        let par = a.pares(0).find(|p| p.posicao == posicao);
        if let Some(p) = par {
            oferecer(&mut r, p, Par::ordem);
        }
    }
    r
}

/// Os rankings por prêmios de um tamanho de bilhete, com os concursos atuais.
pub fn refazer_premiadas(
    seeds: &[Vec<u64>; COMBINACOES],
    dezenas: usize,
    concursos: &[Concurso],
) -> [Vec<Premiada>; COMBINACOES] {
    let mut a = Analise::default();
    std::array::from_fn(|i| {
        let mut r = Vec::new();
        for &s in &seeds[i] {
            a.analisar(s, concursos);
            let p = Premiada::nova(a.nota(dezenas, concursos), i + 1);
            if p.ganho > 0 {
                oferecer(&mut r, p, Premiada::ordem);
            }
        }
        r
    })
}

/// Valor mínimo para entrar no ranking. Um empate ainda pode entrar.
fn corte<T, V: Default>(ranking: &[T], valor: impl Fn(&T) -> V) -> V {
    if ranking.len() < TAMANHO_RANKING { V::default() } else { valor(&ranking[TAMANHO_RANKING - 1]) }
}

/// Devolve se entrou.
fn oferecer<T>(ranking: &mut Vec<T>, novo: T, ordem: impl Fn(&T, &T) -> Ordering) -> bool {
    let i = ranking.partition_point(|x| ordem(x, &novo).is_lt());
    if i < TAMANHO_RANKING {
        ranking.insert(i, novo);
        ranking.truncate(TAMANHO_RANKING);
    }
    i < TAMANHO_RANKING
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::avaliacao::avaliar;
    use crate::motor::testes::concursos;

    #[test]
    fn lotes_pausas_gpu_e_nucleos_nao_mudam_o_resultado() {
        let base = std::env::temp_dir().join(format!("buscador-lotes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let config = Config { sequencia: 3, ..Config::default() };
        let cs = concursos(200);

        // Um lote grande em um núcleo, contra lotes menores com fechamento no
        // meio, cada um com outra divisão entre GPU e CPU. Sem placa, só CPU.
        const SEEDS: u64 = 400_000;
        let (a, b) = (base.join("a"), base.join("b"));
        let mut inteira = Busca::abrir(cs.clone(), &config, &a).unwrap();
        inteira.usar(0, 1);
        inteira.avancar(SEEDS).unwrap();
        inteira.salvar().unwrap();
        for (gpu, nucleos) in [(0, 3), (100, 0), (100, 2), (30, 2)] {
            let mut parcial = Busca::abrir(cs.clone(), &config, &b).unwrap();
            parcial.usar(gpu, nucleos);
            parcial.avancar(777).unwrap();
            let lote = parcial.avancar(SEEDS / 4 - 777).unwrap();
            assert!(lote.na_gpu <= lote.por_segundo);
            assert!(gpu > 0 || lote.na_gpu == 0.0);
            parcial.salvar().unwrap();
            // Não salvo: a próxima abertura refaz.
            parcial.avancar(500).unwrap();
        }
        let retomada = Busca::abrir(cs.clone(), &config, &b).unwrap();
        assert_eq!(retomada.estado.proxima_seed, SEEDS);
        assert_eq!((retomada.estado.uso_gpu, retomada.estado.nucleos), (30, 2));
        assert_eq!(retomada.rankings, inteira.rankings);
        assert_eq!(retomada.pares, inteira.pares);
        assert_eq!(retomada.estado.salvas, inteira.estado.salvas);
        assert!(inteira.estado.salvas > 0 && inteira.estado.descartadas > 0);
        let csv = |p: &Path| std::fs::read_to_string(p.join("resultados.csv")).unwrap();
        assert_eq!(csv(&a), csv(&b));

        // Cada ranking é o que uma busca exaustiva só para aquele tamanho daria.
        let mut inteira = Busca::abrir(cs.clone(), &config, &base.join("c")).unwrap();
        inteira.avancar(12_000).unwrap();
        for dezenas in [6, 7, 13, 20] {
            let mut todas: Vec<Nota> = (0..12_000).map(|s| avaliar(s, &cs, dezenas)).collect();
            todas.sort_unstable_by(Nota::ordem);
            todas.truncate(TAMANHO_RANKING);
            inteira.estado.dezenas = dezenas;
            assert_eq!(inteira.ranking(), todas, "{dezenas} dezenas");
        }
        // E o ranking de pares é o de uma busca exaustiva em todas as posições.
        let mut a = Analise::default();
        let mut pares = Vec::new();
        for s in 0..12_000 {
            a.analisar(s, &cs);
            pares.extend(a.pares(0));
        }
        pares.sort_unstable_by(Par::ordem);
        assert_eq!(inteira.pares(), &pares[..TAMANHO_RANKING]);
        drop((inteira, retomada));
        std::fs::remove_dir_all(base).unwrap();
    }

    /// Uma busca da versão 3.0 não tem o ranking de pares. Ela continua de onde
    /// parou, e as seeds antigas são revistas sem contar de novo.
    #[test]
    fn busca_antiga_ganha_os_pares_sem_recomecar() {
        let base = std::env::temp_dir().join(format!("buscador-pares-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let config = Config { sequencia: 3, ..Config::default() };
        let cs = concursos(200);
        let (a, b) = (base.join("a"), base.join("b"));

        let mut antiga = Busca::abrir(cs.clone(), &config, &a).unwrap();
        antiga.usar(0, 2);
        antiga.avancar(50_000).unwrap();
        antiga.salvar().unwrap();
        drop(antiga);
        let arquivo = a.join("estado.json");
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&arquivo).unwrap()).unwrap();
        json.as_object_mut().unwrap().retain(|k, _| k != "pares" && k != "mesclado");
        std::fs::write(&arquivo, json.to_string()).unwrap();

        // Fecha no meio da revisão e retoma.
        for seeds in [30_000, 50_000, 60_000] {
            let mut b = Busca::abrir(cs.clone(), &config, &a).unwrap();
            assert!(b.por_rever() > 0);
            b.avancar(seeds).unwrap();
            b.salvar().unwrap();
        }
        let revista = Busca::abrir(cs.clone(), &config, &a).unwrap();
        assert_eq!(revista.por_rever(), 0);
        assert_eq!(revista.estado.proxima_seed, 140_000);

        let mut nova = Busca::abrir(cs, &config, &b).unwrap();
        nova.avancar(140_000).unwrap();
        nova.salvar().unwrap();
        assert_eq!(revista.pares, nova.pares);
        assert_eq!(revista.rankings, nova.rankings);
        assert_eq!(revista.estado.salvas, nova.estado.salvas);
        assert_eq!(revista.estado.descartadas, nova.estado.descartadas);
        let csv = |p: &Path| std::fs::read_to_string(p.join("resultados.csv")).unwrap();
        assert_eq!(csv(&a), csv(&b));
        drop((revista, nova));
        std::fs::remove_dir_all(base).unwrap();
    }

    /// Os rankings por prêmios são os de uma busca exaustiva, mesmo ligados no
    /// meio, trocando de tamanho e fechando com seeds por rever.
    #[test]
    fn premios_batem_com_a_busca_exaustiva() {
        let base = std::env::temp_dir().join(format!("buscador-premios-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let config = Config { sequencia: 3, ..Config::default() };
        let cs = concursos(200);
        let abrir = || Busca::abrir(cs.clone(), &config, &base).unwrap();

        let mut b = abrir();
        b.avancar(5_000).unwrap();
        // Uma busca da versão 3.2 não tem estes campos.
        b.salvar().unwrap();
        drop(b);
        let arquivo = base.join("estado.json");
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&arquivo).unwrap()).unwrap();
        json.as_object_mut()
            .unwrap()
            .retain(|k, _| !["premios", "por_premio", "faixas"].contains(&k.as_str()));
        std::fs::write(&arquivo, json.to_string()).unwrap();

        for (dezenas, ligado, gpu, lote) in
            [(9, true, 0, 3_000), (15, true, 100, 2_000), (9, false, 0, 1_000), (9, true, 100, 2_500)]
        {
            let mut b = abrir();
            b.usar(gpu, 2);
            b.estado.dezenas = dezenas;
            b.estado.por_premio = ligado;
            b.avancar(lote).unwrap();
            assert!(!ligado || b.premios_por_rever() > 0);
            b.salvar().unwrap();
        }
        for dezenas in [9, 15] {
            let mut b = abrir();
            b.estado.dezenas = dezenas;
            b.estado.por_premio = true;
            b.avancar(1).unwrap();
            while b.premios_por_rever() > 0 {
                b.avancar(4_000).unwrap();
            }
            b.salvar().unwrap();
            // Só o que entrou nesta abertura tem hora.
            let com_hora = |b: &Busca| {
                let ranking = Ranking::Premios(dezenas, COMBINACOES);
                let rs = &b.premiadas[dezenas - MENOR_BILHETE][COMBINACOES - 1];
                rs.iter().filter(|p| b.descoberta(ranking, p.nota.seed, 0).is_some()).count()
            };
            assert!(com_hora(&b) > 0);
            drop(b);
            let b = abrir();
            assert_eq!(com_hora(&b), 0);
            assert_eq!(b.premios_por_rever(), 0);
            for i in 0..COMBINACOES {
                let mut todas: Vec<Premiada> = (0..b.estado.proxima_seed)
                    .map(|s| Premiada::nova(avaliar(s, &cs, dezenas), i + 1))
                    .filter(|p| p.ganho > 0)
                    .collect();
                todas.sort_unstable_by(Premiada::ordem);
                todas.truncate(TAMANHO_RANKING);
                assert_eq!(b.premiadas[dezenas - MENOR_BILHETE][i], todas, "{dezenas} {i}");
            }
        }
        std::fs::remove_dir_all(base).unwrap();
    }
}