//! A busca em si, usada pela linha de comando e pela janela.

use crate::avaliacao::{Analise, Concurso, Nota, MENOR_BILHETE};
use crate::estado::{nucleos, Config, Estado, Pasta, TAMANHO_RANKING};
use crate::gpu::{self, Gpu};
use crate::motor::{self, Cortes, Tabela, MAIOR_SEQUENCIA, MAXIMO_CONCURSOS, TAMANHOS};
use crate::sorteio;
use std::error::Error;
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
    analise: Analise,
    pasta: Pasta,
    pendentes: Vec<Nota>,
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
        let mut b = Busca {
            tabela: Tabela::nova(concursos, config.sequencia),
            rankings: refazer_rankings(&estado.rankings, concursos),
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
        let cortes = std::array::from_fn(|i| self.analise.total(i + MENOR_BILHETE) + 20);
        let cpu = motor::filtrar(&self.tabela, &cortes, 0, CONFERENCIA, nucleos().div_ceil(2));
        if gpu.filtrar(&cortes, 0, CONFERENCIA)? != cpu {
            return Err(format!("{} calculou resultados diferentes do processador", gpu.nome));
        }
        Ok(gpu)
    }
    /// Quantas seeds avaliar por vez, dada a velocidade do último lote.
    pub fn proximo_lote(&self, por_segundo: f64) -> u64 {
        ((por_segundo * SEGUNDOS_POR_LOTE) as u64).clamp(4096, 1 << 24)
    }

    /// Avalia as próximas seeds. O resultado só vai para o disco em `salvar`.
    pub fn avancar(&mut self, seeds: u64) -> Result<Lote, Falha> {
        let relogio = Instant::now();
        let inicio = self.estado.proxima_seed;
        let fim = inicio.checked_add(seeds).ok_or("todas as seeds foram avaliadas")?;
        let (mut a, mut na_gpu) = (inicio, 0);
        while a < fim {
            // No começo quase toda seed entra no ranking. Com partes pequenas,
            // os cortes sobem logo, e poucas precisam da análise completa.
            let b = a.saturating_add(a.clamp(1024, gpu::MAXIMO)).min(fim);
            na_gpu += self.avaliar_parte(a, b);
            a = b;
        }
        let segundos = relogio.elapsed().as_secs_f64();
        self.estado.segundos += segundos;
        Ok(Lote { por_segundo: seeds as f64 / segundos, na_gpu: na_gpu as f64 / segundos })
    }

    /// Devolve quantas seeds a GPU avaliou.
    fn avaliar_parte(&mut self, inicio: u64, fim: u64) -> u64 {
        let cortes = self.cortes();
        let (uso, threads) = (self.estado.uso_gpu, self.estado.nucleos);
        let gpu = &mut self.gpu;
        let (mut passaram, r) =
            motor::dividir(&self.tabela, &cortes, inicio, fim, threads, |fila| {
                gpu.as_mut().map(|g| g.trabalhar(&cortes, inicio, fim, fila, uso))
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
                passaram = motor::filtrar(&self.tabela, &cortes, inicio, fim, n);
                0
            }
        };
        passaram.sort_unstable();
        // A análise completa decide. O filtro só evita fazê-la para todas.
        let concursos = &self.todos[..self.todos.len() - self.estado.config.reserva];
        let mut salvas = 0;
        for seed in passaram {
            self.analise.analisar(seed, concursos);
            for (i, r) in self.rankings.iter_mut().enumerate() {
                let dezenas = i + MENOR_BILHETE;
                if self.analise.total(dezenas) >= corte(r) {
                    oferecer(r, self.analise.nota(dezenas, concursos));
                }
            }
            let n = self.analise.nota(MENOR_BILHETE, concursos);
            if n.sequencia >= self.tabela.sequencia {
                self.pendentes.push(n);
                salvas += 1;
            }
        }
        self.estado.proxima_seed = fim;
        self.estado.salvas += salvas;
        self.estado.descartadas += fim - inicio - salvas;
        na_gpu
    }

    fn cortes(&self) -> Cortes {
        std::array::from_fn(|i| corte(&self.rankings[i]))
    }

    /// Depois de um erro aqui, descarte a busca e abra outra: o disco tem a
    /// última versão completa.
    pub fn salvar(&mut self) -> Result<(), Falha> {
        self.estado.rankings =
            self.rankings.iter().map(|r| r.iter().map(|n| n.seed).collect()).collect();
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
                oferecer(&mut r, a.nota(i + MENOR_BILHETE, concursos));
            }
            r
        })
        .collect()
}

/// Total mínimo para entrar no ranking. Um empate ainda pode entrar.
fn corte(ranking: &[Nota]) -> u32 {
    if ranking.len() < TAMANHO_RANKING { 0 } else { ranking[TAMANHO_RANKING - 1].total }
}

fn oferecer(ranking: &mut Vec<Nota>, nota: Nota) {
    let i = ranking.partition_point(|n| n.ordem(&nota).is_lt());
    if i < TAMANHO_RANKING {
        ranking.insert(i, nota);
        ranking.truncate(TAMANHO_RANKING);
    }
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
        drop((inteira, retomada));
        std::fs::remove_dir_all(base).unwrap();
    }
}
