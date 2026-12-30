//! Divisão da busca entre computadores.
//!
//! O computador principal começa na seed 0. Cada máquina extra recebe uma faixa
//! numerada, longe dali, e devolve a pasta de progresso dela, que é copiada para
//! `receber` na pasta principal. Só o computador principal une os resultados.
//!
//! Cada lista guarda as 100 melhores. As 100 melhores de tudo estão sempre entre
//! as 100 melhores de cada faixa, então unir as listas dá o mesmo resultado de
//! uma busca única.
//!
//! Nada do que chega é aceito sem conferir: as notas são recalculadas aqui, e
//! toda seed precisa ser da faixa informada.

use crate::estado::{self, Config, Estado, CABECALHO, TAMANHO_RANKING};
use crate::motor::TAMANHOS;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Onde a primeira faixa começa. A busca principal só chegaria aqui depois de
/// anos, e para antes.
pub const INICIO: u64 = 1_000_000_000_000_000;
/// Uma faixa dura horas até em uma placa muito rápida. O que sobrar dela não faz
/// falta: ninguém vai esgotar as seeds.
pub const TAMANHO: u64 = 5_000_000_000_000;
/// A última termina antes de 2^53, o maior inteiro exato na página da janela.
pub const QUANTAS: u32 = 1600;
/// Pasta, dentro da principal, onde os resultados das faixas são copiados.
pub const RECEBER: &str = "receber";
const ENTREGUES: &str = "faixas.json";

/// As seeds da faixa, do começo ao fim (sem incluir o fim).
pub fn intervalo(faixa: u32) -> Option<(u64, u64)> {
    (1..=QUANTAS).contains(&faixa).then(|| {
        let inicio = INICIO + u64::from(faixa - 1) * TAMANHO;
        (inicio, inicio + TAMANHO)
    })
}

/// O que já foi unido de uma faixa. Uma cópia mais nova dela só acrescenta a
/// diferença, então nada conta duas vezes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Unida {
    pub faixa: u32,
    /// Próxima seed que a faixa ia avaliar.
    pub ate: u64,
    pub salvas: u64,
    pub descartadas: u64,
    pub segundos: f64,
}

/// Uma faixa reservada para uma máquina.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entregue {
    pub faixa: u32,
    /// Segundos desde 1970.
    pub em: u64,
}

pub fn entregues(pasta: &Path) -> io::Result<Vec<Entregue>> {
    match fs::read(pasta.join(ENTREGUES)) {
        Ok(b) => serde_json::from_slice(&b)
            .map_err(|e| io::Error::other(format!("não consegui ler {ENTREGUES}: {e}"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Reserva faixas nunca usadas. Fica fora de `estado.json` para funcionar com a
/// busca aberta.
pub fn separar(pasta: &Path, quantas: u32) -> io::Result<Vec<u32>> {
    let mut lista = entregues(pasta)?;
    let unidas = estado::ler(pasta)?.map(|e| e.unidas).unwrap_or_default();
    let usadas = lista.iter().map(|e| e.faixa).chain(unidas.iter().map(|u| u.faixa));
    let ultima = usadas.max().unwrap_or(0);
    if quantas == 0 || quantas > QUANTAS.saturating_sub(ultima) {
        return Err(io::Error::other(format!(
            "peça de 1 a {} faixas",
            QUANTAS.saturating_sub(ultima)
        )));
    }
    let novas: Vec<u32> = (ultima + 1..=ultima + quantas).collect();
    let em = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    lista.extend(novas.iter().map(|&faixa| Entregue { faixa, em }));
    fs::create_dir_all(pasta)?;
    estado::gravar(&pasta.join(ENTREGUES), &serde_json::to_vec(&lista)?)?;
    Ok(novas)
}

/// As máquinas ligadas, anotadas por scripts/nuvem.py. Só para mostrar na tela.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Frota {
    /// Segundos desde 1970.
    pub em: u64,
    pub maquinas: Vec<Maquina>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Maquina {
    pub faixa: u32,
    pub tipo: String,
}

impl Frota {
    pub fn ler(pasta: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(pasta.join("maquinas.json")).ok()?).ok()
    }

    /// Há quantos segundos foi anotada.
    pub fn idade(&self) -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()).saturating_sub(self.em)
    }
}

/// O resultado de uma faixa, já conferido.
pub struct Parte {
    pub unida: Unida,
    pub estado: Estado,
    resultados: PathBuf,
}

impl Parte {
    /// `None` se a cópia da pasta ainda não terminou.
    pub fn ler(pasta: &Path, config: &Config, ate_concurso: u32) -> Result<Option<Self>, String> {
        let bytes = match fs::read(pasta.join("estado.json")) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let estado: Estado = match serde_json::from_slice(&bytes) {
            Ok(e) => e,
            Err(e) if e.is_eof() => return Ok(None),
            Err(e) => return Err(format!("estado.json inválido ({e})")),
        };
        let resultados = pasta.join("resultados.csv");
        if fs::metadata(&resultados).map_or(0, |m| m.len()) < estado.bytes_resultados {
            return Ok(None);
        }
        let parte = Self::conferir(estado, resultados, config, ate_concurso)?;
        let mut linhas = 0;
        parte.percorrer(|_, _| {
            linhas += 1;
            Ok(())
        })?;
        if linhas != parte.unida.salvas {
            return Err("resultados.csv não bate com o total de salvas".into());
        }
        Ok(Some(parte))
    }

    fn conferir(
        estado: Estado,
        resultados: PathBuf,
        config: &Config,
        ate_concurso: u32,
    ) -> Result<Self, String> {
        let faixa = estado.faixa.ok_or("não é o resultado de uma faixa")?;
        let (inicio, fim) = intervalo(faixa).ok_or("número de faixa inválido")?;
        if estado.config != *config {
            return Err("a busca foi feita com outras opções".into());
        }
        if estado.ate_concurso > ate_concurso {
            return Err(format!(
                "usou concursos até o {}, e aqui eles vão até o {ate_concurso}. Atualize os concursos",
                estado.ate_concurso
            ));
        }
        let ate = estado.proxima_seed;
        if !(inicio..=fim).contains(&ate)
            || estado.salvas.checked_add(estado.descartadas) != Some(ate - inicio)
            || estado.rever.as_ref().is_none_or(|r| !r.is_empty())
        {
            return Err("os totais não batem com a faixa".into());
        }
        let pares = estado.pares.as_ref().map_or(&[][..], |p| &p.ranking);
        let listas = || {
            let premios = estado.premios.iter().flat_map(|p| &p.rankings);
            estado.rankings.iter().chain(premios)
        };
        let da_faixa = |s: &u64| (inicio..ate).contains(s);
        if estado.rankings.len() > TAMANHOS
            || estado.premios.len() > TAMANHOS
            || pares.len() > TAMANHO_RANKING
            || listas().any(|l| l.len() > TAMANHO_RANKING)
            || !listas().flatten().all(da_faixa)
            || !pares.iter().all(|(s, p)| da_faixa(s) && (1..=60).contains(p))
        {
            return Err("há seeds que não são da faixa".into());
        }
        let unida = Unida {
            faixa,
            ate,
            salvas: estado.salvas,
            descartadas: estado.descartadas,
            segundos: estado.segundos,
        };
        Ok(Parte { unida, estado, resultados })
    }

    /// Passa por cada linha de resultados.csv, com a seed dela. A linha é refeita
    /// a partir dos números, para nenhum outro texto entrar.
    pub fn percorrer(
        &self,
        mut linha: impl FnMut(u64, &str) -> Result<(), String>,
    ) -> Result<(), String> {
        let arquivo = File::open(&self.resultados).map_err(|e| e.to_string())?;
        let mut leitor = BufReader::new(arquivo.take(self.estado.bytes_resultados));
        let mut texto = String::new();
        let invalido = "resultados.csv inválido";
        let mut proxima = intervalo(self.unida.faixa).ok_or(invalido)?.0;
        let mut primeira = true;
        loop {
            texto.clear();
            // Uma linha de verdade tem menos de 100 letras.
            let n = (&mut leitor).take(200).read_line(&mut texto).map_err(|_| invalido)?;
            if n == 0 {
                return Ok(());
            }
            if std::mem::take(&mut primeira) {
                if texto != CABECALHO {
                    return Err(invalido.into());
                }
                continue;
            }
            let mut campos = [0u64; 5];
            let mut partes = texto.strip_suffix('\n').ok_or(invalido)?.split(',');
            for c in &mut campos {
                *c = partes.next().and_then(|p| p.parse().ok()).ok_or(invalido)?;
            }
            if partes.next().is_some() || campos[0] < proxima || campos[0] >= self.unida.ate {
                return Err(invalido.into());
            }
            proxima = campos[0] + 1;
            let [seed, total, sequencia, posicao, concurso] = campos;
            linha(seed, &format!("{seed},{total},{sequencia},{posicao},{concurso}\n"))?;
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn faixas_nao_se_cruzam_nem_se_repetem() {
        assert_eq!(intervalo(0), None);
        assert_eq!(intervalo(1), Some((INICIO, INICIO + TAMANHO)));
        for f in 1..QUANTAS {
            assert_eq!(intervalo(f).unwrap().1, intervalo(f + 1).unwrap().0);
        }
        assert!(intervalo(QUANTAS).unwrap().1 < 1 << 53);
        assert_eq!(intervalo(QUANTAS + 1), None);

        let p = std::env::temp_dir().join(format!("buscador-separar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        assert_eq!(separar(&p, 2).unwrap(), [1, 2]);
        assert_eq!(separar(&p, 1).unwrap(), [3]);
        assert!(separar(&p, 0).is_err() && separar(&p, QUANTAS).is_err());
        assert_eq!(entregues(&p).unwrap().len(), 3);
        fs::remove_dir_all(p).unwrap();
    }
}
