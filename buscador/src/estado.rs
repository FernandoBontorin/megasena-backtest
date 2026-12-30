//! Progresso em disco, para fechar o programa e retomar de onde parou.
//!
//! - `estado.json`: próxima seed, totais e rankings. É trocado de uma vez só.
//! - `resultados.csv`: uma linha por seed com resultado positivo.
//!
//! O estado guarda o tamanho válido do CSV. Se o programa cair entre as duas
//! gravações, as linhas excedentes são cortadas na retomada, e o lote é refeito.

use crate::avaliacao::{Nota, COMBINACOES, MENOR_BILHETE};
use crate::motor::TAMANHOS;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const TAMANHO_RANKING: usize = 100;
const CABECALHO: &str = "seed,total_6_dezenas,sequencia,posicao_sequencia,ate_concurso\n";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Config {
    pub versao: u32,
    /// Concursos seguidos na mesma posição para salvar a seed.
    pub sequencia: u32,
    pub reserva: usize,
}

/// O ranking de pares (seed, posição). Ele surgiu depois dos outros: as seeds de
/// `revisto` a `rever_ate` já foram avaliadas, mas ainda não para ele.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Pares {
    pub ranking: Vec<(u64, u8)>,
    pub revisto: u64,
    pub rever_ate: u64,
}

/// Os rankings por prêmios de um tamanho de bilhete. Eles só são calculados
/// enquanto estão na tela, então podem ter pulado partes da busca.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Premios {
    /// Um por combinação de faixas, de 1 a 7.
    pub rankings: [Vec<u64>; COMBINACOES],
    /// Seeds abaixo desta já contam, menos as de `rever`.
    pub visto_ate: u64,
    /// Partes puladas, do começo ao fim (sem incluir o fim).
    pub rever: Vec<(u64, u64)>,
}

#[derive(Serialize, Deserialize)]
pub struct Estado {
    pub config: Config,
    /// Tamanho do bilhete mostrado. Mudar não afeta a busca.
    pub dezenas: usize,
    /// Uso da placa de vídeo, de 0 (desligada) a 100%.
    pub uso_gpu: u32,
    /// Núcleos do processador em uso. 0 deixa a busca só na placa.
    pub nucleos: usize,
    pub ate_concurso: u32,
    pub proxima_seed: u64,
    pub salvas: u64,
    pub descartadas: u64,
    pub segundos: f64,
    pub bytes_resultados: u64,
    /// As melhores seeds para cada tamanho de bilhete, de 6 a 20 dezenas. As
    /// notas são refeitas na abertura.
    pub rankings: Vec<Vec<u64>>,
    /// `None` em uma busca da versão 3.0.
    #[serde(default)]
    pub pares: Option<Pares>,
    /// Mostra o bilhete com as melhores posições de todas as seeds, em vez do
    /// bilhete de uma seed só.
    #[serde(default)]
    pub mesclado: bool,
    /// Ordena as seeds pelos prêmios ganhos, em vez das dezenas acertadas.
    #[serde(default)]
    pub por_premio: bool,
    /// Faixas somadas: 1 quadra, 2 quina, 4 sena, ou a soma delas.
    #[serde(default = "todas_as_faixas")]
    pub faixas: usize,
    /// Um por tamanho de bilhete, ou vazio em uma busca anterior à versão 3.3.
    #[serde(default)]
    pub premios: Vec<Premios>,
}

fn todas_as_faixas() -> usize {
    COMBINACOES
}

pub struct Pasta {
    caminho: PathBuf,
    resultados: File,
    _trava: File,
}

/// Núcleos do processador.
pub fn nucleos() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

pub fn ler(pasta: &Path) -> io::Result<Option<Estado>> {
    match fs::read(pasta.join("estado.json")) {
        Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| {
            io::Error::other(format!(
                "não consegui ler estado.json ({e}). Ele pode ser de uma versão antiga. \
                 Use outra pasta com --pasta; nada foi apagado"
            ))
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl Pasta {
    /// Abre a pasta com exclusividade e devolve o estado salvo ou um novo.
    pub fn abrir(caminho: &Path, config: &Config, ate_concurso: u32) -> io::Result<(Self, Estado)> {
        fs::create_dir_all(caminho)?;
        let trava = File::create(caminho.join("em-uso.lock"))?;
        match trava.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::other("outra busca já está usando esta pasta"))
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }

        let salvo = ler(caminho)?;
        if let Some(e) = &salvo {
            if e.config != *config {
                return Err(io::Error::other(format!(
                    "a pasta tem uma busca com outra configuração ({:?}). \
                     Use as mesmas opções ou escolha outra pasta com --pasta",
                    e.config
                )));
            }
        }

        let arquivo = caminho.join("resultados.csv");
        if salvo.is_none() && fs::metadata(&arquivo).is_ok_and(|m| m.len() > CABECALHO.len() as u64) {
            return Err(io::Error::other(
                "há um resultados.csv sem estado.json. Mova o arquivo ou use outra --pasta",
            ));
        }
        let resultados = OpenOptions::new().create(true).append(true).open(&arquivo)?;
        let mut estado = salvo.unwrap_or(Estado {
            config: config.clone(),
            dezenas: MENOR_BILHETE,
            uso_gpu: 100,
            nucleos: nucleos().div_ceil(2),
            ate_concurso,
            proxima_seed: 0,
            salvas: 0,
            descartadas: 0,
            segundos: 0.0,
            bytes_resultados: 0,
            rankings: vec![Vec::new(); TAMANHOS],
            pares: None,
            mesclado: false,
            por_premio: false,
            faixas: todas_as_faixas(),
            premios: Vec::new(),
        });
        let tamanho = resultados.metadata()?.len();
        if tamanho > estado.bytes_resultados {
            // O modo append do Windows não permite encurtar o arquivo.
            OpenOptions::new()
                .write(true)
                .open(&arquivo)?
                .set_len(estado.bytes_resultados)?;
        } else if tamanho < estado.bytes_resultados {
            eprintln!("Aviso: resultados.csv está menor que o esperado. A busca continua.");
            estado.bytes_resultados = tamanho;
        }
        let mut pasta = Pasta { caminho: caminho.to_path_buf(), resultados, _trava: trava };
        if estado.bytes_resultados == 0 {
            pasta.anexar(CABECALHO, &mut estado)?;
        }
        Ok((pasta, estado))
    }

    fn anexar(&mut self, texto: &str, estado: &mut Estado) -> io::Result<()> {
        self.resultados.write_all(texto.as_bytes())?;
        estado.bytes_resultados += texto.len() as u64;
        Ok(())
    }

    /// Grava um lote já somado em `estado`. `positivas` vem em ordem de seed.
    pub fn salvar(&mut self, positivas: &[Nota], estado: &mut Estado) -> io::Result<()> {
        let mut linhas = String::with_capacity(positivas.len() * 40);
        for n in positivas {
            linhas.push_str(&format!(
                "{},{},{},{},{}\n",
                n.seed,
                n.total,
                n.sequencia,
                n.posicao_da_sequencia(),
                estado.ate_concurso
            ));
        }
        self.anexar(&linhas, estado)?;
        self.resultados.sync_data()?;

        let temporario = self.caminho.join("estado.json.tmp");
        let mut f = File::create(&temporario)?;
        f.write_all(&serde_json::to_vec(estado)?)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&temporario, self.caminho.join("estado.json"))
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn config() -> Config {
        Config { versao: 1, sequencia: 6, reserva: 0 }
    }

    fn nota(seed: u64) -> Nota {
        Nota {
            seed,
            posicoes: vec![1, 2, 3, 4, 5, 6],
            total: 10,
            acertos: vec![5, 1, 1, 1, 1, 1],
            sequencias: vec![1, 2, 1, 1, 1, 1],
            sequencia: 2,
            melhor: 5,
            melhor_concurso: 7,
            distribuicao: [0; 7],
        }
    }

    fn pasta(nome: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("buscador-{nome}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn retoma_e_corta_lote_incompleto() {
        let p = pasta("retoma");
        let (mut d, mut e) = Pasta::abrir(&p, &config(), 9).unwrap();
        e.proxima_seed = 100;
        d.salvar(&[nota(1), nota(2)], &mut e).unwrap();
        // Simula queda: linhas gravadas sem o estado correspondente.
        d.resultados.write_all(b"3,10,2,5").unwrap();
        drop(d);

        let (mut d, mut e) = Pasta::abrir(&p, &config(), 9).unwrap();
        assert_eq!(e.proxima_seed, 100);
        d.salvar(&[nota(3)], &mut e).unwrap();
        drop(d);
        let csv = fs::read_to_string(p.join("resultados.csv")).unwrap();
        let linhas: Vec<&str> = csv.lines().collect();
        assert_eq!(linhas[1..], ["1,10,2,2,9", "2,10,2,2,9", "3,10,2,2,9"]);
        fs::remove_dir_all(p).unwrap();
    }

    #[test]
    fn estado_antigo_e_recusado_sem_apagar() {
        let p = pasta("antigo");
        fs::create_dir_all(&p).unwrap();
        let antigo = r#"{"config":{"versao":1,"dezenas":6,"sequencia":6,"reserva":0},"ate_concurso":9,"proxima_seed":1,"salvas":0,"descartadas":1,"segundos":1.0,"bytes_resultados":0,"ranking":[]}"#;
        fs::write(p.join("estado.json"), antigo).unwrap();
        fs::write(p.join("resultados.csv"), "dados antigos").unwrap();
        assert!(Pasta::abrir(&p, &config(), 9).is_err());
        assert_eq!(fs::read_to_string(p.join("estado.json")).unwrap(), antigo);
        assert_eq!(fs::read_to_string(p.join("resultados.csv")).unwrap(), "dados antigos");
        fs::remove_dir_all(p).unwrap();
    }

    #[test]
    fn recusa_segunda_instancia_e_outra_configuracao() {
        let p = pasta("trava");
        let (mut d, mut e) = Pasta::abrir(&p, &config(), 9).unwrap();
        d.salvar(&[], &mut e).unwrap();
        assert!(Pasta::abrir(&p, &config(), 9).is_err());
        drop(d);
        let outra = Config { sequencia: 7, ..config() };
        assert!(Pasta::abrir(&p, &outra, 9).is_err());
        assert!(Pasta::abrir(&p, &config(), 9).is_ok());
        fs::remove_dir_all(p).unwrap();
    }
}
