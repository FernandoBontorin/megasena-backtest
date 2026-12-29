//! Nota de uma seed contra os concursos já sorteados.

use crate::sorteio::{dezenas_por_posicao, posicao_das_dezenas, POSICOES};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Deserialize, Clone)]
pub struct Concurso {
    pub concurso: u32,
    pub data: String,
    pub dezenas: [u8; 6],
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Nota {
    pub seed: u64,
    /// Posições do bilhete (1 a 60), as mesmas em todos os concursos.
    pub posicoes: Vec<u8>,
    /// Soma das dezenas acertadas em todos os concursos.
    pub total: u32,
    /// Maior sequência de concursos seguidos com pelo menos um acerto.
    pub sequencia: u32,
    /// Maior número de acertos em um único concurso, e qual foi ele.
    pub melhor: u8,
    pub melhor_concurso: u32,
    /// Quantos concursos tiveram 0, 1, ... 6 acertos.
    pub distribuicao: [u32; 7],
}

impl Nota {
    /// Melhor seed primeiro: total, depois sequência, depois melhor concurso.
    pub fn ordem(&self, outra: &Nota) -> Ordering {
        (outra.total, outra.sequencia, outra.melhor)
            .cmp(&(self.total, self.sequencia, self.melhor))
            .then(self.seed.cmp(&outra.seed))
    }

    pub fn bilhete(&self, concurso: u32) -> Vec<u8> {
        let d = dezenas_por_posicao(self.seed, concurso);
        let mut b: Vec<u8> = self.posicoes.iter().map(|&p| d[p as usize - 1]).collect();
        b.sort_unstable();
        b
    }
}

/// Avalia uma seed. As posições do bilhete são as `dezenas` posições que mais
/// caíram em números sorteados. `mascaras` é memória de trabalho reutilizada.
pub fn avaliar(seed: u64, concursos: &[Concurso], dezenas: usize, mascaras: &mut Vec<u64>) -> Nota {
    let mut acertos = [0u32; POSICOES];
    mascaras.clear();
    for c in concursos {
        let posicoes = posicao_das_dezenas(seed, c.concurso);
        let mut m = 0u64;
        for &d in &c.dezenas {
            let p = posicoes[d as usize - 1] as usize;
            m |= 1 << p;
            acertos[p] += 1;
        }
        mascaras.push(m);
    }

    let mut ordem: [u8; POSICOES] = std::array::from_fn(|i| i as u8);
    ordem.sort_unstable_by_key(|&p| (std::cmp::Reverse(acertos[p as usize]), p));
    let mut escolhidas = ordem[..dezenas].to_vec();
    escolhidas.sort_unstable();
    let bilhete: u64 = escolhidas.iter().map(|&p| 1u64 << p).sum();

    let mut nota = Nota {
        seed,
        total: escolhidas.iter().map(|&p| acertos[p as usize]).sum(),
        posicoes: escolhidas.iter().map(|p| p + 1).collect(),
        sequencia: 0,
        melhor: 0,
        melhor_concurso: 0,
        distribuicao: [0; 7],
    };
    let mut seguidos = 0;
    for (m, c) in mascaras.iter().zip(concursos) {
        let k = (m & bilhete).count_ones() as u8;
        nota.distribuicao[k as usize] += 1;
        seguidos = if k > 0 { seguidos + 1 } else { 0 };
        nota.sequencia = nota.sequencia.max(seguidos);
        if k > nota.melhor {
            nota.melhor = k;
            nota.melhor_concurso = c.concurso;
        }
    }
    nota
}

/// Acertos do bilhete já escolhido em concursos que não entraram na busca.
pub fn conferir(nota: &Nota, concursos: &[Concurso]) -> u32 {
    concursos
        .iter()
        .map(|c| {
            let b = nota.bilhete(c.concurso);
            c.dezenas.iter().filter(|d| b.contains(d)).count() as u32
        })
        .sum()
}

#[cfg(test)]
mod testes {
    use super::*;

    fn concursos(n: u32) -> Vec<Concurso> {
        (1..=n)
            .map(|c| Concurso {
                concurso: c,
                data: String::new(),
                dezenas: std::array::from_fn(|i| ((c as usize * 7 + i * 10) % 60) as u8 + 1),
            })
            .collect()
    }

    #[test]
    fn nota_bate_com_a_conferencia_direta() {
        let cs = concursos(300);
        for seed in 0..20 {
            for dezenas in [6, 9, 20] {
                let n = avaliar(seed, &cs, dezenas, &mut Vec::new());
                assert_eq!(n.posicoes.len(), dezenas);
                assert_eq!(n.total, conferir(&n, &cs));
                assert_eq!(n.distribuicao.iter().sum::<u32>(), 300);
                let soma: u32 = (0..7).map(|k| k * n.distribuicao[k as usize]).sum();
                assert_eq!(n.total, soma);
            }
        }
    }

    #[test]
    fn escolhe_as_melhores_posicoes() {
        let cs = concursos(100);
        let n = avaliar(5, &cs, 6, &mut Vec::new());
        let mut por_posicao: Vec<u32> = (0..60)
            .map(|p| {
                cs.iter()
                    .filter(|c| c.dezenas.contains(&dezenas_por_posicao(5, c.concurso)[p]))
                    .count() as u32
            })
            .collect();
        por_posicao.sort_unstable_by(|a, b| b.cmp(a));
        assert_eq!(n.total, por_posicao[..6].iter().sum::<u32>());
    }

    #[test]
    fn melhor_seed_vem_primeiro() {
        let cs = concursos(100);
        let mut v: Vec<Nota> = (0..50).map(|s| avaliar(s, &cs, 6, &mut Vec::new())).collect();
        v.sort_by(Nota::ordem);
        assert!(v.windows(2).all(|p| p[0].total >= p[1].total));
    }
}
