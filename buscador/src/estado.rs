//! Progresso em disco, para fechar o programa e retomar de onde parou.
//!
//! - `estado.json`: próxima seed, totais e rankings. É trocado de uma vez só.
//! - `resultados.csv`: uma linha por seed com resultado positivo.
//!
//! O estado guarda o tamanho válido do CSV. Se o programa cair entre as duas
//! gravações, as linhas excedentes são cortadas na retomada, e o lote é refeito.

use crate::avaliacao::{Nota, COMBINACOES, MENOR_BILHETE};
use crate::faixas::{self, Unida};
use crate::motor::TAMANHOS;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const TAMANHO_RANKING: usize = 100;
pub(crate) const CABECALHO: &str = "seed,total_6_dezenas,sequencia,posicao_sequencia,ate_concurso\n";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Config {
    pub versao: u32,
    /// Concursos seguidos na mesma posição para salvar a seed.
    pub sequencia: u32,
    pub reserva: usize,
}

/// O ranking de pares (seed, posição).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Pares {
    pub ranking: Vec<(u64, u8)>,
    // Até a versão 3.4, as seeds deste intervalo ainda não contavam aqui.
    #[serde(default, skip_serializing)]
    revisto: u64,
    #[serde(default, skip_serializing)]
    rever_ate: u64,
}

impl Pares {
    pub fn novo(ranking: Vec<(u64, u8)>) -> Self {
        Pares { ranking, ..Pares::default() }
    }
}

/// Os rankings por prêmios de um tamanho de bilhete.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Premios {
    /// Um por combinação de faixas, de 1 a 7.
    pub rankings: [Vec<u64>; COMBINACOES],
    // Até a versão 3.4, cada tamanho só era calculado enquanto estava na tela.
    #[serde(default, skip_serializing)]
    visto_ate: u64,
    #[serde(default, skip_serializing)]
    rever: Vec<(u64, u64)>,
}

impl Premios {
    pub fn novo(rankings: [Vec<u64>; COMBINACOES]) -> Self {
        Premios { rankings, ..Premios::default() }
    }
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
    /// Quantas seeds do topo de cada ranking contam nos bilhetes das dezenas
    /// mais comuns.
    #[serde(default = "ranking_inteiro")]
    pub seeds_comuns: usize,
    /// Um por tamanho de bilhete, ou vazio em uma busca anterior à versão 3.3.
    #[serde(default)]
    pub premios: Vec<Premios>,
    /// Seeds abaixo de `proxima_seed` que ainda não contam em todos os rankings,
    /// do começo ao fim (sem incluir o fim). `None` até a versão 3.4.
    #[serde(default)]
    pub rever: Option<Vec<(u64, u64)>>,
    /// A faixa que esta pasta avalia, em uma máquina extra. Veja `faixas`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faixa: Option<u32>,
    /// Faixas de outras máquinas que já contam nos totais e nos rankings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unidas: Vec<Unida>,
}

impl Estado {
    /// Seeds avaliadas, com as das faixas unidas.
    pub fn avaliadas(&self) -> u64 {
        self.salvas + self.descartadas
    }

    /// Onde a busca desta pasta para.
    pub fn limite(&self) -> u64 {
        self.faixa.and_then(faixas::intervalo).map_or(faixas::INICIO, |(_, fim)| fim)
    }

    /// Seeds avaliadas em outras máquinas.
    pub fn de_fora(&self) -> u64 {
        self.unidas.iter().map(|u| u.salvas + u.descartadas).sum()
    }

    /// O que falta rever. Em uma busca antiga, é tudo o que falta em algum dos
    /// rankings: rever de novo uma seed que já está em um deles não muda nada.
    pub fn por_rever(&self) -> Vec<(u64, u64)> {
        if let Some(r) = &self.rever {
            return r.clone();
        }
        let tudo = (0, self.proxima_seed);
        let mut partes = vec![self.pares.as_ref().map_or(tudo, |p| (p.revisto, p.rever_ate))];
        if self.premios.len() < TAMANHOS {
            partes.push(tudo);
        }
        for p in &self.premios {
            partes.extend(&p.rever);
            partes.push((p.visto_ate, self.proxima_seed));
        }
        partes.retain(|(a, b)| a < b);
        partes.sort_unstable();
        let mut unidas: Vec<(u64, u64)> = Vec::new();
        for (a, b) in partes {
            match unidas.last_mut() {
                Some(u) if a <= u.1 => u.1 = u.1.max(b),
                _ => unidas.push((a, b)),
            }
        }
        unidas
    }
}

pub fn somar_partes(partes: &[(u64, u64)]) -> u64 {
    partes.iter().map(|(a, b)| b - a).sum()
}

fn todas_as_faixas() -> usize {
    COMBINACOES
}

fn ranking_inteiro() -> usize {
    TAMANHO_RANKING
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
            seeds_comuns: ranking_inteiro(),
            premios: Vec::new(),
            rever: Some(Vec::new()),
            faixa: None,
            unidas: Vec::new(),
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

    pub fn caminho(&self) -> &Path {
        &self.caminho
    }

    pub(crate) fn anexar(&mut self, texto: &str, estado: &mut Estado) -> io::Result<()> {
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

        gravar(&self.caminho.join("estado.json"), &serde_json::to_vec(estado)?)
    }
}

/// Troca o arquivo inteiro de uma vez: quem lê vê a versão antiga ou a nova.
pub(crate) fn gravar(arquivo: &Path, conteudo: &[u8]) -> io::Result<()> {
    let temporario = arquivo.with_extension("json.tmp");
    let mut f = File::create(&temporario)?;
    f.write_all(conteudo)?;
    f.sync_all()?;
    drop(f);
    trocar(&temporario, arquivo)
}

/// O Windows recusa a troca enquanto outro programa, como um antivírus ou um
/// backup, lê o arquivo. Costuma durar pouco, então insiste por até 2 segundos.
fn trocar(novo: &Path, atual: &Path) -> io::Result<()> {
    let mut tentativas = 0;
    loop {
        match fs::rename(novo, atual) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && tentativas < 40 => {
                tentativas += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            r => return r,
        }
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

    /// O Windows só libera a troca quando a leitura termina.
    #[test]
    #[cfg(windows)]
    fn salva_mesmo_com_o_estado_aberto_por_outro_programa() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = pasta("aberto");
        let (mut d, mut e) = Pasta::abrir(&p, &config(), 9).unwrap();
        d.salvar(&[], &mut e).unwrap();
        // 1 é FILE_SHARE_READ: não deixa trocar nem apagar.
        let leitor =
            OpenOptions::new().read(true).share_mode(1).open(p.join("estado.json")).unwrap();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(leitor);
        });
        e.proxima_seed = 77;
        d.salvar(&[], &mut e).unwrap();
        t.join().unwrap();
        assert_eq!(ler(&p).unwrap().unwrap().proxima_seed, 77);
        drop(d);
        fs::remove_dir_all(p).unwrap();
    }

    #[test]
    fn busca_antiga_reve_o_que_falta_em_algum_ranking() {
        let p = pasta("rever");
        let (_d, mut e) = Pasta::abrir(&p, &config(), 9).unwrap();
        assert_eq!(e.por_rever(), []);
        e.proxima_seed = 100;
        e.rever = None;
        assert_eq!(e.por_rever(), [(0, 100)]);
        // Tudo em dia, menos um tamanho com partes puladas e os pares no começo.
        e.pares = Some(Pares { revisto: 5, rever_ate: 20, ..Pares::default() });
        e.premios = vec![Premios { visto_ate: 100, ..Premios::default() }; TAMANHOS];
        e.premios[3].rever = vec![(10, 30), (50, 60)];
        e.premios[4].visto_ate = 90;
        assert_eq!(e.por_rever(), [(5, 30), (50, 60), (90, 100)]);
        assert_eq!(somar_partes(&e.por_rever()), 45);
        drop(_d);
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
