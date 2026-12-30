//! A busca em si, usada pela linha de comando e pela janela.

use crate::avaliacao::{avaliar, Concurso, Nota};
use crate::estado::{Config, Estado, Pasta, TAMANHO_RANKING};
use crate::sorteio;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

pub type Falha = Box<dyn Error + Send + Sync>;

const PEDACO: u64 = 256;
const DADOS: &str = "assets/megasena.json";

impl Default for Config {
    fn default() -> Self {
        Config { versao: sorteio::VERSAO, dezenas: 6, sequencia: 6, reserva: 0 }
    }
}

/// Todos os núcleos menos um, para o computador continuar utilizável.
pub fn threads_padrao() -> usize {
    nucleos().saturating_sub(1).max(1)
}

pub fn nucleos() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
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
    raiz().unwrap_or_default().join("dados-seeds")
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
    pasta: Pasta,
    pendentes: Vec<Nota>,
}

pub struct Lote {
    pub por_segundo: f64,
    pub nova_melhor: bool,
}

impl Busca {
    pub fn abrir(todos: Vec<Concurso>, config: &Config, pasta: &Path) -> Result<Self, Falha> {
        let (concursos, _) = separar(&todos, config.reserva)?;
        let ate = concursos.last().ok_or("sem concursos")?.concurso;
        let (pasta, mut estado) = Pasta::abrir(pasta, config, ate)?;
        let recalculada = estado.ate_concurso != ate;
        if recalculada {
            let mut m = Vec::new();
            for n in &mut estado.ranking {
                *n = avaliar(n.seed, concursos, config.dezenas, &mut m);
            }
            cortar(&mut estado.ranking);
            estado.ate_concurso = ate;
        }
        Ok(Busca { todos, estado, recalculada, pasta, pendentes: Vec::new() })
    }

    pub fn concursos(&self) -> &[Concurso] {
        &self.todos[..self.todos.len() - self.estado.config.reserva]
    }

    /// Avalia as próximas seeds. O resultado só vai para o disco em `salvar`.
    pub fn avancar(&mut self, seeds: u64, threads: usize) -> Result<Lote, Falha> {
        let relogio = Instant::now();
        let inicio = self.estado.proxima_seed;
        let fim = inicio.checked_add(seeds).ok_or("todas as seeds foram avaliadas")?;
        let (positivas, melhores) =
            avaliar_lote(inicio, fim, self.concursos(), &self.estado.config, threads);

        let e = &mut self.estado;
        let campea = e.ranking.first().map(|n| n.seed);
        e.ranking.extend(melhores);
        cortar(&mut e.ranking);
        e.proxima_seed = fim;
        e.salvas += positivas.len() as u64;
        e.descartadas += seeds - positivas.len() as u64;
        let segundos = relogio.elapsed().as_secs_f64();
        e.segundos += segundos;
        self.pendentes.extend(positivas);
        Ok(Lote {
            por_segundo: seeds as f64 / segundos,
            nova_melhor: self.estado.ranking.first().map(|n| n.seed) != campea,
        })
    }

    /// Depois de um erro aqui, descarte a busca e abra outra: o disco tem a
    /// última versão completa.
    pub fn salvar(&mut self) -> Result<(), Falha> {
        self.pasta.salvar(&self.pendentes, &mut self.estado)?;
        self.pendentes.clear();
        Ok(())
    }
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

#[cfg(test)]
mod testes {
    use super::*;

    fn concursos() -> Vec<Concurso> {
        (1..=200)
            .map(|c| Concurso {
                concurso: c,
                data: String::new(),
                dezenas: std::array::from_fn(|i| ((c as usize * 7 + i * 10) % 60) as u8 + 1),
            })
            .collect()
    }

    #[test]
    fn tamanho_do_lote_e_pausas_nao_mudam_o_resultado() {
        let base = std::env::temp_dir().join(format!("buscador-lotes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let config = Config { sequencia: 3, ..Config::default() };

        // Um lote grande, contra lotes pequenos com fechamento no meio.
        let (a, b) = (base.join("a"), base.join("b"));
        let mut inteira = Busca::abrir(concursos(), &config, &a).unwrap();
        inteira.avancar(3000, 3).unwrap();
        inteira.salvar().unwrap();
        for _ in 0..3 {
            let mut parcial = Busca::abrir(concursos(), &config, &b).unwrap();
            parcial.avancar(700, 2).unwrap();
            parcial.avancar(300, 1).unwrap();
            parcial.salvar().unwrap();
            // Não salvo: a próxima abertura refaz.
            parcial.avancar(500, 2).unwrap();
        }
        let retomada = Busca::abrir(concursos(), &config, &b).unwrap();
        assert_eq!(retomada.estado.proxima_seed, 3000);
        assert_eq!(retomada.estado.ranking, inteira.estado.ranking);
        assert_eq!(retomada.estado.salvas, inteira.estado.salvas);
        assert!(inteira.estado.salvas > 0 && inteira.estado.descartadas > 0);
        let csv = |p: &Path| std::fs::read_to_string(p.join("resultados.csv")).unwrap();
        assert_eq!(csv(&a), csv(&b));
        drop((inteira, retomada));
        std::fs::remove_dir_all(base).unwrap();
    }
}
