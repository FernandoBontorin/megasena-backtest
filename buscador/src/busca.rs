//! A busca em si, usada pela linha de comando e pela janela.

use crate::avaliacao::{
    ganho, pesos, Analise, Concurso, Nota, Par, Premiada, COMBINACOES, MENOR_BILHETE,
};
use crate::estado::{
    nucleos, somar_partes, Config, Estado, Pares, Pasta, Premios, TAMANHO_RANKING,
};
use crate::faixas::{self, Frota, Parte};
use crate::gpu::{self, Gpu};
use crate::motor::{self, Filtro, Tabela, MAIOR_SEQUENCIA, MAXIMO_CONCURSOS, TAMANHOS};
use crate::sorteio;
use std::cell::LazyCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub type Falha = Box<dyn Error + Send + Sync>;

/// Seeds comparadas entre GPU e CPU ao ligar a GPU.
const CONFERENCIA: u64 = 1 << 14;
/// Tempo que um lote deve levar.
const SEGUNDOS_POR_LOTE: f64 = 0.15;
/// Intervalo para procurar resultados de outras máquinas.
const ENTRE_RECEBIMENTOS: Duration = Duration::from_secs(10);
const DADOS: &str = "assets/megasena.json";
const PROGRESSO: &str = "dados-seeds-v3";

impl Default for Config {
    fn default() -> Self {
        Config { versao: sorteio::VERSAO, sequencia: 10, reserva: 0 }
    }
}

/// Pastas de onde procurar os arquivos: a do programa e, só se não houver nada
/// lá, a atual. Assim, um pacote extraído nunca mexe na busca de outra pasta.
fn partidas() -> impl Iterator<Item = PathBuf> {
    [std::env::current_exe(), std::env::current_dir()].into_iter().flatten()
}

/// A pasta mais próxima com `alvo`, subindo a partir de `partida`.
fn subir(partida: &Path, alvo: &str) -> Option<PathBuf> {
    partida.ancestors().find(|p| p.join(alvo).exists()).map(Path::to_path_buf)
}

/// A pasta com os concursos: a do programa distribuído ou a do projeto.
pub fn raiz() -> Option<PathBuf> {
    partidas().find_map(|p| subir(&p, DADOS))
}

/// O progresso que já existe mais perto do programa. Assim, uma versão nova em
/// `dist` continua a busca que está na raiz do projeto. Sem nenhum, começa ao
/// lado dos concursos.
pub fn pasta_padrao() -> PathBuf {
    let achada = partidas().find_map(|p| progresso_perto(&p));
    achada.unwrap_or_else(|| PathBuf::from(PROGRESSO))
}

fn progresso_perto(partida: &Path) -> Option<PathBuf> {
    subir(partida, PROGRESSO).or_else(|| subir(partida, DADOS)).map(|p| p.join(PROGRESSO))
}

pub fn carregar(dados: Option<&Path>) -> Result<Vec<Concurso>, Falha> {
    let caminho = match dados {
        Some(p) => p.to_path_buf(),
        None => raiz()
            .ok_or("não encontrei assets/megasena.json. Mantenha a pasta assets ao lado do programa ou use --dados")?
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
    /// Seeds avaliadas quando nem todos os rankings eram calculados.
    rever: Vec<(u64, u64)>,
    /// Para cada tamanho de bilhete, um ranking por combinação de faixas.
    premiadas: Vec<[Vec<Premiada>; COMBINACOES]>,
    descobertas: Descobertas,
    analise: Analise,
    pasta: Pasta,
    pendentes: Vec<Nota>,
    /// Resultados de faixas que não puderam ser unidos, e por quê.
    pub recusadas: Vec<String>,
    /// As máquinas ligadas, na última vez que alguém conferiu.
    pub frota: Option<Frota>,
    recebido: Option<Instant>,
    /// As cópias já tratadas, para não ler de novo as que não mudaram.
    tratadas: HashMap<PathBuf, (SystemTime, Option<String>)>,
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

/// Uma seed que passou no filtro, com a nota de cada ranking em que pode entrar.
struct Candidata {
    seed: u64,
    pares: Vec<Par>,
    /// Índice do tamanho do bilhete e nota.
    acertos: Vec<(usize, Nota)>,
    /// Índices do tamanho do bilhete e da combinação de faixas.
    premiadas: Vec<(usize, usize, Premiada)>,
    /// A nota de 6 dezenas, se a seed vai para o arquivo.
    positiva: Option<Nota>,
}

/// O que a análise de uma seed consulta. A placa não pode ir para outra thread.
struct Consulta<'a> {
    concursos: &'a [Concurso],
    sequencia: u32,
    rankings: &'a [Vec<Nota>],
    pares: &'a [Par],
    premiadas: &'a [[Vec<Premiada>; COMBINACOES]],
}

impl Consulta<'_> {
    /// Só os rankings em que a seed ainda pode entrar.
    fn candidata(&self, a: &mut Analise, seed: u64, nova: bool) -> Candidata {
        let concursos = self.concursos;
        a.analisar(seed, concursos);
        let faixas = a.faixas();
        let mut c = Candidata {
            seed,
            pares: a.pares(corte(self.pares, |p| p.acertos)).collect(),
            acertos: Vec::new(),
            premiadas: Vec::new(),
            positiva: None,
        };
        for i in 0..TAMANHOS {
            let dezenas = i + MENOR_BILHETE;
            let total = a.total(dezenas);
            // A nota é cara, e quase sempre a seed só entra em alguns tamanhos.
            let nota = LazyCell::new(|| a.nota(dezenas, concursos));
            if total >= corte(&self.rankings[i], |n| n.total) {
                c.acertos.push((i, nota.clone()));
            }
            for (j, r) in self.premiadas[i].iter().enumerate() {
                let ganho = ganho(faixas[i], &pesos(dezenas, j + 1));
                // Muitas seeds empatam no ganho, e o total já elimina quase todas.
                if ganho > 0 && (ganho, total) >= corte(r, |p| (p.ganho, p.nota.total)) {
                    c.premiadas.push((i, j, Premiada { ganho, nota: nota.clone() }));
                }
            }
        }
        if nova {
            let n = a.nota(MENOR_BILHETE, concursos);
            c.positiva = (n.sequencia >= self.sequencia).then_some(n);
        }
        c
    }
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
        let rever = estado.por_rever();
        let pares = estado.pares.take().unwrap_or_default();
        estado.premios.resize(TAMANHOS, Premios::default());
        let premiadas = refazer_premiadas(&estado.premios, concursos);
        let mut b = Busca {
            premiadas,
            descobertas: HashMap::new(),
            tabela: Tabela::nova(concursos, config.sequencia),
            rankings: refazer_rankings(&estado.rankings, concursos),
            rever,
            pares: refazer_pares(&pares.ranking, concursos),
            todos,
            estado,
            recalculada,
            falha_da_gpu: None,
            gpu: None,
            analise: Analise::default(),
            pasta,
            pendentes: Vec::new(),
            recusadas: Vec::new(),
            frota: None,
            recebido: None,
            tratadas: HashMap::new(),
        };
        b.usar(b.estado.uso_gpu, b.estado.nucleos);
        Ok(b)
    }

    /// Abre a pasta de uma faixa, em uma máquina extra.
    pub fn abrir_faixa(
        todos: Vec<Concurso>,
        config: &Config,
        pasta: &Path,
        faixa: u32,
    ) -> Result<Self, Falha> {
        let (inicio, _) = faixas::intervalo(faixa)
            .ok_or_else(|| format!("a faixa deve ficar entre 1 e {}", faixas::QUANTAS))?;
        let mut b = Self::abrir(todos, config, pasta)?;
        if b.estado.faixa.is_none() && b.estado.proxima_seed == 0 {
            b.estado.faixa = Some(faixa);
            b.estado.proxima_seed = inicio;
        }
        if b.estado.faixa != Some(faixa) {
            return Err("a pasta tem outra busca. Escolha outra com --pasta".into());
        }
        Ok(b)
    }

    /// Não há mais seeds para avaliar nesta pasta.
    pub fn terminou(&self) -> bool {
        self.por_rever() == 0 && self.estado.proxima_seed >= self.estado.limite()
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

    /// Seeds já avaliadas que ainda não contam em todos os rankings.
    pub fn por_rever(&self) -> u64 {
        somar_partes(&self.rever)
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
        // O dobro do que a seed 0 ganhou só deixa passar algumas.
        let ganhos = self.analise.faixas();
        let premios = motor::limites(|dezenas, combinacao| {
            2 * ganho(ganhos[dezenas - MENOR_BILHETE], &pesos(dezenas, combinacao)) + 1
        });
        // Um filtro para cada metade do cálculo: um não pode esconder o outro.
        for filtro in [
            Filtro { cortes, premios: motor::limites(|_, _| u64::MAX) },
            Filtro { cortes: [u32::MAX; TAMANHOS + 1], premios },
        ] {
            let cpu = motor::filtrar(&self.tabela, &filtro, 0, CONFERENCIA, nucleos().div_ceil(2));
            if gpu.filtrar(&filtro, 0, CONFERENCIA)? != cpu {
                return Err(format!("{} calculou resultados diferentes do processador", gpu.nome));
            }
        }
        Ok(gpu)
    }

    /// Quantas seeds avaliar por vez, dada a velocidade do último lote.
    pub fn proximo_lote(&self, por_segundo: f64) -> u64 {
        ((por_segundo * SEGUNDOS_POR_LOTE) as u64).clamp(4096, 1 << 24)
    }

    /// Avalia as próximas seeds em todos os rankings. O resultado só vai para o
    /// disco em `salvar`.
    ///
    /// Enquanto houver seeds para rever, a maior parte do lote é para elas.
    pub fn avancar(&mut self, seeds: u64) -> Result<Lote, Falha> {
        let relogio = Instant::now();
        let mut faltam = self.por_rever().min(seeds / 4 * 3);
        if self.terminou() {
            return Err("todas as seeds foram avaliadas".into());
        }
        let livres = self.estado.limite().saturating_sub(self.estado.proxima_seed);
        let novas = (seeds - faltam).min(livres);
        let seeds = faltam + novas;
        let fim = self.estado.proxima_seed + novas;

        let mut na_gpu = 0;
        while faltam > 0 {
            let (a, ate) = self.rever[0];
            let b = self.fim_da_parte(a, ate.min(a + faltam));
            na_gpu += self.avaliar_parte(a, b, false);
            faltam -= b - a;
            self.rever[0].0 = b;
            if b == ate {
                self.rever.remove(0);
            }
        }
        while self.estado.proxima_seed < fim {
            let a = self.estado.proxima_seed;
            let b = self.fim_da_parte(a, fim);
            na_gpu += self.avaliar_parte(a, b, true);
            self.estado.proxima_seed = b;
        }
        let segundos = relogio.elapsed().as_secs_f64();
        self.estado.segundos += segundos;
        Ok(Lote { por_segundo: seeds as f64 / segundos, na_gpu: na_gpu as f64 / segundos })
    }

    /// No começo quase toda seed entra em um ranking. Com partes pequenas, os
    /// cortes sobem logo, e poucas precisam da análise completa.
    fn fim_da_parte(&self, inicio: u64, ate: u64) -> u64 {
        let completas = self.estado.avaliadas().saturating_sub(self.por_rever());
        inicio.saturating_add(completas.clamp(1024, gpu::MAXIMO)).min(ate)
    }

    /// As seeds revistas (`novas` falso) já contam nos totais e no arquivo.
    /// Devolve quantas seeds a GPU avaliou.
    fn avaliar_parte(&mut self, inicio: u64, fim: u64, novas: bool) -> u64 {
        let filtro = self.filtro();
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
        let mut salvas = 0;
        let agora = Instant::now();
        for c in self.analisar_todas(&passaram, novas) {
            for p in c.pares {
                if oferecer(&mut self.pares, p, Par::ordem) {
                    self.descobertas.insert((Ranking::Pares, c.seed, p.posicao), agora);
                }
            }
            for (i, nota) in c.acertos {
                if oferecer(&mut self.rankings[i], nota, Nota::ordem) {
                    let ranking = Ranking::Acertos(i + MENOR_BILHETE);
                    self.descobertas.insert((ranking, c.seed, 0), agora);
                }
            }
            for (i, j, premiada) in c.premiadas {
                if oferecer(&mut self.premiadas[i][j], premiada, Premiada::ordem) {
                    let ranking = Ranking::Premios(i + MENOR_BILHETE, j + 1);
                    self.descobertas.insert((ranking, c.seed, 0), agora);
                }
            }
            if let Some(n) = c.positiva {
                self.pendentes.push(n);
                salvas += 1;
            }
        }
        if novas {
            self.estado.salvas += salvas;
            self.estado.descartadas += fim - inicio - salvas;
        }
        if self.descobertas.len() > MAXIMO_DESCOBERTAS {
            self.esquecer_as_que_sairam();
        }
        na_gpu
    }

    /// A análise completa das seeds que passaram no filtro, na mesma ordem. No
    /// começo de uma busca ou de uma revisão são muitas, então os núcleos dividem.
    fn analisar_todas(&self, seeds: &[u64], novas: bool) -> Vec<Candidata> {
        let consulta = Consulta {
            concursos: self.concursos(),
            sequencia: self.tabela.sequencia,
            rankings: &self.rankings,
            pares: &self.pares,
            premiadas: &self.premiadas,
        };
        let analisar = &|seeds: &[u64]| {
            let mut a = Analise::default();
            seeds.iter().map(|&s| consulta.candidata(&mut a, s, novas)).collect::<Vec<_>>()
        };
        let por_nucleo = seeds.len().div_ceil(self.estado.nucleos.max(1));
        if por_nucleo < 8 {
            return analisar(seeds);
        }
        std::thread::scope(|s| {
            let trabalhos: Vec<_> =
                seeds.chunks(por_nucleo).map(|p| s.spawn(move || analisar(p))).collect();
            trabalhos.into_iter().flat_map(|t| t.join().expect("thread de análise falhou")).collect()
        })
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

    /// O mínimo para entrar em cada ranking.
    fn filtro(&self) -> Filtro {
        let cortes = std::array::from_fn(|i| match self.rankings.get(i) {
            Some(r) => corte(r, |n| n.total),
            None => corte(&self.pares, |p| p.acertos),
        });
        let premios = motor::limites(|dezenas, combinacao| {
            minimo_de_premio(&self.premiadas[dezenas - MENOR_BILHETE][combinacao - 1])
        });
        Filtro { cortes, premios }
    }

    /// Depois de um erro aqui, descarte a busca e abra outra: o disco tem a
    /// última versão completa.
    pub fn salvar(&mut self) -> Result<(), Falha> {
        if self.recebido.is_none_or(|r| r.elapsed() >= ENTRE_RECEBIMENTOS) {
            self.receber()?;
        }
        self.estado.rankings =
            self.rankings.iter().map(|r| r.iter().map(|n| n.seed).collect()).collect();
        let pares = self.pares.iter().map(|p| (p.seed, p.posicao)).collect();
        self.estado.pares = Some(Pares::novo(pares));
        self.estado.premios = self
            .premiadas
            .iter()
            .map(|r| Premios::novo(r.each_ref().map(|r| r.iter().map(|p| p.nota.seed).collect())))
            .collect();
        self.estado.rever = Some(self.rever.clone());
        self.pasta.salvar(&self.pendentes, &mut self.estado)?;
        self.pendentes.clear();
        Ok(())
    }

    /// Une o que há de novo na pasta `receber`. Como em `avancar`, só vale depois
    /// de `salvar`, que grava os rankings e a lista de unidas de uma vez só.
    /// Devolve quantas faixas trouxeram algo.
    pub fn receber(&mut self) -> Result<usize, Falha> {
        self.recebido = Some(Instant::now());
        self.frota = Frota::ler(self.pasta.caminho());
        // Uma máquina extra só entrega: quem une é o computador principal.
        let Ok(pastas) = std::fs::read_dir(self.pasta.caminho().join(faixas::RECEBER)) else {
            return Ok(0);
        };
        if self.estado.faixa.is_some() {
            return Ok(0);
        }
        let mut pastas: Vec<PathBuf> = pastas.flatten().map(|p| p.path()).collect();
        pastas.sort_unstable();
        let mut tratadas = HashMap::new();
        let mut unidas = 0;
        for p in pastas {
            let Ok(mudou) = std::fs::metadata(p.join("estado.json")).and_then(|m| m.modified()) else {
                continue;
            };
            if let Some(t) = self.tratadas.remove(&p).filter(|t| t.0 == mudou) {
                tratadas.insert(p, t);
                continue;
            }
            let motivo = match Parte::ler(&p, &self.estado.config, self.estado.ate_concurso) {
                Ok(None) => continue,
                Ok(Some(parte)) => {
                    unidas += usize::from(self.unir(&parte)?);
                    None
                }
                Err(e) => Some(format!("{}: {e}", p.file_name().unwrap_or_default().display())),
            };
            tratadas.insert(p, (mudou, motivo));
        }
        self.tratadas = tratadas;
        self.recusadas = self.tratadas.values().filter_map(|t| t.1.clone()).collect();
        self.recusadas.sort_unstable();
        Ok(unidas)
    }

    /// Devolve se havia algo novo. As notas são recalculadas aqui.
    fn unir(&mut self, parte: &Parte) -> Result<bool, Falha> {
        let nova = &parte.unida;
        let antes = self.estado.unidas.iter().position(|u| u.faixa == nova.faixa);
        let (ate, salvas, descartadas) = antes
            .map(|i| &self.estado.unidas[i])
            .map_or((0, 0, 0), |u| (u.ate, u.salvas, u.descartadas));
        if nova.ate <= ate {
            return Ok(false);
        }
        let mut linhas = String::new();
        parte.percorrer(|seed, linha| {
            if seed >= ate {
                linhas.push_str(linha);
            }
            if linhas.len() >= 1 << 20 {
                self.pasta.anexar(&linhas, &mut self.estado).map_err(|e| e.to_string())?;
                linhas.clear();
            }
            Ok(())
        })?;
        self.pasta.anexar(&linhas, &mut self.estado)?;

        let concursos = &self.todos[..self.todos.len() - self.estado.config.reserva];
        let agora = Instant::now();
        let pares = parte.estado.pares.as_ref().map_or(&[][..], |p| &p.ranking);
        for p in refazer_pares(pares, concursos) {
            if oferecer(&mut self.pares, p, Par::ordem) {
                self.descobertas.insert((Ranking::Pares, p.seed, p.posicao), agora);
            }
        }
        for (i, r) in refazer_rankings(&parte.estado.rankings, concursos).into_iter().enumerate() {
            for n in r {
                let chave = (Ranking::Acertos(i + MENOR_BILHETE), n.seed, 0);
                if oferecer(&mut self.rankings[i], n, Nota::ordem) {
                    self.descobertas.insert(chave, agora);
                }
            }
        }
        let premiadas = refazer_premiadas(&parte.estado.premios, concursos);
        for (i, combinacoes) in premiadas.into_iter().enumerate() {
            for (j, r) in combinacoes.into_iter().enumerate() {
                for p in r {
                    let chave = (Ranking::Premios(i + MENOR_BILHETE, j + 1), p.nota.seed, 0);
                    if oferecer(&mut self.premiadas[i][j], p, Premiada::ordem) {
                        self.descobertas.insert(chave, agora);
                    }
                }
            }
        }
        // A busca é sempre a mesma, então a cópia nova contém a anterior.
        self.estado.salvas += nova.salvas.saturating_sub(salvas);
        self.estado.descartadas += nova.descartadas.saturating_sub(descartadas);
        match antes {
            Some(i) => self.estado.unidas[i] = nova.clone(),
            None => self.estado.unidas.push(nova.clone()),
        }
        Ok(true)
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

/// E para os rankings por prêmios, por tamanho de bilhete e combinação de faixas.
/// São mais de 10 mil notas, então cada tamanho usa um núcleo.
pub fn refazer_premiadas(
    salvos: &[Premios],
    concursos: &[Concurso],
) -> Vec<[Vec<Premiada>; COMBINACOES]> {
    let refazer = &|dezenas: usize, p: &Premios| {
        let mut a = Analise::default();
        // A mesma seed costuma estar em várias combinações.
        let mut notas: HashMap<u64, Nota> = HashMap::new();
        let mut i = 0;
        p.rankings.each_ref().map(|seeds| {
            i += 1;
            let mut r = Vec::new();
            for &s in seeds {
                let nota = notas.entry(s).or_insert_with(|| {
                    a.analisar(s, concursos);
                    a.nota(dezenas, concursos)
                });
                let p = Premiada::nova(nota.clone(), i);
                if p.ganho > 0 {
                    oferecer(&mut r, p, Premiada::ordem);
                }
            }
            r
        })
    };
    std::thread::scope(|s| {
        let trabalhos: Vec<_> = salvos
            .iter()
            .enumerate()
            .map(|(i, p)| s.spawn(move || refazer(i + MENOR_BILHETE, p)))
            .collect();
        trabalhos.into_iter().map(|t| t.join().expect("thread de notas falhou")).collect()
    })
}

/// Quem não ganhou nada não entra, mesmo com lugar sobrando.
fn minimo_de_premio(ranking: &[Premiada]) -> u64 {
    corte(ranking, |p| p.ganho).max(1)
}

/// Valor mínimo para entrar no ranking. Um empate ainda pode entrar.
fn corte<T, V: Default>(ranking: &[T], valor: impl Fn(&T) -> V) -> V {
    if ranking.len() < TAMANHO_RANKING { V::default() } else { valor(&ranking[TAMANHO_RANKING - 1]) }
}

/// Devolve se entrou. Uma seed revista que já está no ranking não entra de novo.
fn oferecer<T>(ranking: &mut Vec<T>, novo: T, ordem: impl Fn(&T, &T) -> Ordering) -> bool {
    let i = ranking.partition_point(|x| ordem(x, &novo).is_lt());
    if i >= TAMANHO_RANKING || ranking.get(i).is_some_and(|x| ordem(x, &novo).is_eq()) {
        return false;
    }
    ranking.insert(i, novo);
    ranking.truncate(TAMANHO_RANKING);
    true
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::avaliacao::avaliar;
    use crate::motor::testes::concursos;

    #[test]
    fn versao_nova_acha_o_progresso_existente() {
        let base = std::env::temp_dir().join(format!("buscador-perto-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let pacote = base.join("dist").join("v9");
        std::fs::create_dir_all(pacote.join("assets")).unwrap();
        std::fs::write(pacote.join(DADOS), "[]").unwrap();
        let exe = pacote.join("buscador.exe");
        // Sozinho, o pacote cria a pasta dentro dele. No projeto, usa a da raiz.
        assert_eq!(progresso_perto(&exe), Some(pacote.join(PROGRESSO)));
        std::fs::create_dir_all(base.join(PROGRESSO)).unwrap();
        assert_eq!(progresso_perto(&exe), Some(base.join(PROGRESSO)));
        std::fs::remove_dir_all(base).unwrap();
    }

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
        assert_eq!(retomada.premiadas, inteira.premiadas);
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

    fn copiar(de: &Path, para: &Path) {
        std::fs::create_dir_all(para).unwrap();
        for a in ["estado.json", "resultados.csv"] {
            std::fs::copy(de.join(a), para.join(a)).unwrap();
        }
    }

    /// Unir faixas dá o mesmo que uma busca exaustiva em todas as seeds, e cópias
    /// repetidas ou mais novas da mesma faixa não contam duas vezes.
    #[test]
    fn faixas_unidas_batem_com_uma_busca_unica() {
        let base = std::env::temp_dir().join(format!("buscador-faixas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let config = Config { sequencia: 3, ..Config::default() };
        let cs = concursos(200);
        let principal = base.join("principal");
        let abrir = || Busca::abrir(cs.clone(), &config, &principal).unwrap();
        let avancar_faixa = |faixa: u32, seeds: u64| {
            let p = base.join(format!("maquina-{faixa}"));
            let mut b = Busca::abrir_faixa(cs.clone(), &config, &p, faixa).unwrap();
            b.avancar(seeds).unwrap();
            b.salvar().unwrap();
            drop(b);
            copiar(&p, &principal.join("receber").join(format!("faixa-{faixa}")));
        };

        let mut b = abrir();
        b.avancar(2_500).unwrap();
        avancar_faixa(3, 1_000);
        b.receber().unwrap();
        b.salvar().unwrap();
        assert_eq!(b.estado.avaliadas(), 3_500);
        // A mesma cópia, com a busca aberta e depois de abrir de novo.
        assert_eq!(b.receber().unwrap(), 0);
        drop(b);
        let mut b = abrir();
        assert_eq!(b.receber().unwrap(), 0);
        // A faixa 3 andou mais, a 7 chegou, e a busca principal também andou.
        b.avancar(500).unwrap();
        avancar_faixa(3, 1_500);
        avancar_faixa(7, 2_000);
        assert_eq!(b.receber().unwrap(), 2);
        b.avancar(500).unwrap();
        // Uma unida que não foi salva é unida de novo na próxima abertura.
        drop(b);
        let mut b = abrir();
        assert_eq!((b.estado.proxima_seed, b.estado.avaliadas()), (2_500, 3_500));
        assert_eq!(b.receber().unwrap(), 2);
        b.avancar(1_000).unwrap();
        b.salvar().unwrap();
        assert!(b.recusadas.is_empty(), "{:?}", b.recusadas);
        assert_eq!((b.estado.proxima_seed, b.estado.avaliadas()), (3_500, 8_000));
        assert_eq!(b.estado.de_fora(), 4_500);
        drop(b);

        let mut b = abrir();
        let (f3, f7) = (faixas::intervalo(3).unwrap().0, faixas::intervalo(7).unwrap().0);
        let seeds: Vec<u64> = (0..3_500).chain(f3..f3 + 2_500).chain(f7..f7 + 2_000).collect();
        for dezenas in MENOR_BILHETE..MENOR_BILHETE + TAMANHOS {
            let mut notas: Vec<Nota> = seeds.iter().map(|&s| avaliar(s, &cs, dezenas)).collect();
            notas.sort_unstable_by(Nota::ordem);
            b.estado.dezenas = dezenas;
            assert_eq!(b.ranking(), &notas[..TAMANHO_RANKING], "{dezenas}");
            for f in 1..=COMBINACOES {
                let mut premiadas: Vec<Premiada> = notas
                    .iter()
                    .map(|n| Premiada::nova(n.clone(), f))
                    .filter(|p| p.ganho > 0)
                    .collect();
                premiadas.sort_unstable_by(Premiada::ordem);
                premiadas.truncate(TAMANHO_RANKING);
                b.estado.faixas = f;
                assert_eq!(b.premiadas(), premiadas, "{dezenas} {f}");
            }
        }
        let mut a = Analise::default();
        let mut pares = Vec::new();
        let mut salvas = Vec::new();
        for &s in &seeds {
            a.analisar(s, &cs);
            pares.extend(a.pares(0));
            if a.nota(6, &cs).sequencia >= 3 {
                salvas.push(s);
            }
        }
        pares.sort_unstable_by(Par::ordem);
        assert_eq!(b.pares(), &pares[..TAMANHO_RANKING]);
        let csv = std::fs::read_to_string(principal.join("resultados.csv")).unwrap();
        let mut linhas: Vec<u64> =
            csv.lines().skip(1).map(|l| l.split_once(',').unwrap().0.parse().unwrap()).collect();
        linhas.sort_unstable();
        assert_eq!(linhas, salvas);
        assert_eq!(b.estado.salvas, salvas.len() as u64);
        drop(b);
        std::fs::remove_dir_all(base).unwrap();
    }

    /// O que chega de fora é conferido antes de mudar qualquer coisa.
    #[test]
    fn recusa_resultado_adulterado_e_espera_copia_incompleta() {
        let base = std::env::temp_dir().join(format!("buscador-recusa-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let config = Config { sequencia: 3, ..Config::default() };
        let cs = concursos(200);
        let maquina = base.join("maquina");
        let mut f = Busca::abrir_faixa(cs.clone(), &config, &maquina, 1).unwrap();
        f.avancar(1_000).unwrap();
        f.salvar().unwrap();
        drop(f);
        // A pasta de uma faixa não serve para outra.
        assert!(Busca::abrir_faixa(cs.clone(), &config, &maquina, 2).is_err());

        let mut b = Busca::abrir(cs.clone(), &config, &base.join("principal")).unwrap();
        let chegada = base.join("principal").join("receber").join("faixa-1");
        let ler = |a: &str| std::fs::read_to_string(maquina.join(a)).unwrap();
        let (estado, csv) = (ler("estado.json"), ler("resultados.csv"));
        let json: serde_json::Value = serde_json::from_str(&estado).unwrap();
        let inicio = faixas::INICIO;
        let mudar = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut j = json.clone();
            f(&mut j);
            j.to_string()
        };
        let ruins = [
            (mudar(&|j| j["rankings"][0][0] = 5.into()), csv.clone()),
            (mudar(&|j| j["premios"][2]["rankings"][0][0] = (inicio + 1_000).into()), csv.clone()),
            (mudar(&|j| j["pares"]["ranking"][0][1] = 61.into()), csv.clone()),
            (mudar(&|j| j["descartadas"] = u64::MAX.into()), csv.clone()),
            (mudar(&|j| j["faixa"] = 2.into()), csv.clone()),
            (mudar(&|j| j["faixa"] = serde_json::Value::Null), csv.clone()),
            (mudar(&|j| j["ate_concurso"] = 100_000.into()), csv.clone()),
            (mudar(&|j| j["config"]["sequencia"] = 4.into()), csv.clone()),
            ("{\"faixa\": \"<script>\"}".into(), csv.clone()),
            (estado.clone(), csv.replacen(&inicio.to_string()[..4], "=cmd", 1)),
            (estado.clone(), csv.replace(&inicio.to_string()[..4], "2000")),
        ];
        std::fs::create_dir_all(&chegada).unwrap();
        for (i, (estado, csv)) in ruins.iter().enumerate() {
            b.tratadas.clear();
            std::fs::write(chegada.join("resultados.csv"), csv).unwrap();
            std::fs::write(chegada.join("estado.json"), estado).unwrap();
            assert_eq!(b.receber().unwrap(), 0, "caso {i}");
            assert_eq!(b.recusadas.len(), 1, "caso {i}");
            assert_eq!((b.estado.avaliadas(), b.pares.len()), (0, 0), "caso {i}");
        }
        // Metade de um arquivo não é erro: a cópia pode estar no meio.
        for (estado, csv) in [(&estado[..estado.len() / 2], &csv[..]), (&estado, &csv[..csv.len() / 2])] {
            b.tratadas.clear();
            std::fs::write(chegada.join("resultados.csv"), csv).unwrap();
            std::fs::write(chegada.join("estado.json"), estado).unwrap();
            assert_eq!(b.receber().unwrap(), 0);
            assert!(b.recusadas.is_empty());
        }
        copiar(&maquina, &chegada);
        assert_eq!(b.receber().unwrap(), 1);
        assert_eq!(b.estado.avaliadas(), 1_000);
        drop(b);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_busca_para_no_fim_da_faixa() {
        let base = std::env::temp_dir().join(format!("buscador-fim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mut b =
            Busca::abrir_faixa(concursos(50), &Config::default(), &base, 1).unwrap();
        let fim = faixas::intervalo(1).unwrap().1;
        b.estado.proxima_seed = fim - 100;
        b.avancar(5_000).unwrap();
        assert_eq!(b.estado.proxima_seed, fim);
        assert!(b.terminou() && b.avancar(1).is_err());
        drop(b);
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
        json.as_object_mut().unwrap().retain(|k, _| !["pares", "mesclado", "premios", "rever"].contains(&k.as_str()));
        std::fs::write(&arquivo, json.to_string()).unwrap();

        // Fecha no meio da revisão e retoma.
        for seeds in [20_000, 30_000, 90_000] {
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
        assert_eq!(revista.premiadas, nova.premiadas);
        assert_eq!(revista.rankings, nova.rankings);
        assert_eq!(revista.estado.salvas, nova.estado.salvas);
        assert_eq!(revista.estado.descartadas, nova.estado.descartadas);
        let csv = |p: &Path| std::fs::read_to_string(p.join("resultados.csv")).unwrap();
        assert_eq!(csv(&a), csv(&b));
        drop((revista, nova));
        std::fs::remove_dir_all(base).unwrap();
    }

    /// Os rankings por prêmios de todos os tamanhos são os de uma busca exaustiva,
    /// sem depender da tela, mesmo que parte das seeds seja revista.
    #[test]
    fn premios_batem_com_a_busca_exaustiva() {
        let base = std::env::temp_dir().join(format!("buscador-premios-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let config = Config { sequencia: 3, ..Config::default() };
        let cs = concursos(200);
        let abrir = || Busca::abrir(cs.clone(), &config, &base).unwrap();

        let mut b = abrir();
        b.avancar(5_000).unwrap();
        // Como na versão 3.4: só um tamanho em dia, e outro com uma parte pulada.
        b.salvar().unwrap();
        drop(b);
        let arquivo = base.join("estado.json");
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&arquivo).unwrap()).unwrap();
        json.as_object_mut().unwrap().remove("rever");
        for (i, p) in json["premios"].as_array_mut().unwrap().iter_mut().enumerate() {
            p["visto_ate"] = if i < 2 { 5_000 } else { 4_000 }.into();
            p["rever"] = serde_json::json!(if i == 1 { vec![(1_000, 3_000)] } else { vec![] });
        }
        std::fs::write(&arquivo, json.to_string()).unwrap();

        let mut b = abrir();
        assert_eq!(b.por_rever(), 3_000);
        b.usar(0, 2);
        b.avancar(2_000).unwrap();
        assert_eq!(b.por_rever(), 1_500);
        b.salvar().unwrap();
        drop(b);
        let mut b = abrir();
        b.usar(100, 2);
        b.avancar(2_500).unwrap();
        assert_eq!((b.por_rever(), b.estado.proxima_seed), (0, 6_500));
        b.salvar().unwrap();
        // Só o que entrou nesta abertura tem hora.
        let com_hora = |b: &Busca| {
            let rs = &b.premiadas[3][COMBINACOES - 1];
            let ranking = Ranking::Premios(9, COMBINACOES);
            rs.iter().filter(|p| b.descoberta(ranking, p.nota.seed, 0).is_some()).count()
        };
        assert!(com_hora(&b) > 0);
        drop(b);

        let mut b = abrir();
        assert_eq!(com_hora(&b), 0);
        for dezenas in MENOR_BILHETE..MENOR_BILHETE + TAMANHOS {
            let notas: Vec<Nota> = (0..6_500).map(|s| avaliar(s, &cs, dezenas)).collect();
            for faixas in 1..=COMBINACOES {
                let mut todas: Vec<Premiada> = notas
                    .iter()
                    .map(|n| Premiada::nova(n.clone(), faixas))
                    .filter(|p| p.ganho > 0)
                    .collect();
                todas.sort_unstable_by(Premiada::ordem);
                todas.truncate(TAMANHO_RANKING);
                (b.estado.dezenas, b.estado.faixas) = (dezenas, faixas);
                assert_eq!(b.premiadas(), todas, "{dezenas} {faixas}");
            }
        }
        drop(b);
        std::fs::remove_dir_all(base).unwrap();
    }
}