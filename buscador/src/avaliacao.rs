//! Nota de uma seed contra os concursos já sorteados.

use crate::sorteio::{dezenas_por_posicao, posicao_das_dezenas, POSICOES};
use serde::Deserialize;
use std::cmp::Ordering;

#[derive(Deserialize, Clone)]
pub struct Concurso {
    pub concurso: u32,
    pub data: String,
    pub dezenas: [u8; 6],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Nota {
    pub seed: u64,
    /// Posições do bilhete (1 a 60), as mesmas em todos os concursos.
    pub posicoes: Vec<u8>,
    /// Soma das dezenas acertadas em todos os concursos.
    pub total: u32,
    /// Acertos de cada posição do bilhete, na ordem de `posicoes`.
    pub acertos: Vec<u32>,
    /// Maior número de concursos seguidos que cada posição acertou.
    pub sequencias: Vec<u32>,
    /// A maior de `sequencias`: uma única posição acertando sem falhar.
    /// Acertos que pulam de uma posição para outra não contam.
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

    /// A posição que fez a maior sequência.
    pub fn posicao_da_sequencia(&self) -> u8 {
        let i = self.sequencias.iter().position(|&s| s == self.sequencia);
        i.map_or(0, |i| self.posicoes[i])
    }

    pub fn bilhete(&self, concurso: u32) -> Vec<u8> {
        let d = dezenas_por_posicao(self.seed, concurso);
        let mut b: Vec<u8> = self.posicoes.iter().map(|&p| d[p as usize - 1]).collect();
        b.sort_unstable();
        b
    }
}

/// Uma posição de uma seed, avaliada sozinha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Par {
    pub seed: u64,
    /// De 1 a 60.
    pub posicao: u8,
    /// Concursos em que a posição caiu em uma dezena sorteada.
    pub acertos: u32,
    /// Maior número de concursos seguidos que ela acertou.
    pub sequencia: u32,
}

impl Par {
    /// Melhor par primeiro: acertos, depois sequência.
    pub fn ordem(&self, outro: &Par) -> Ordering {
        (outro.acertos, outro.sequencia)
            .cmp(&(self.acertos, self.sequencia))
            .then((self.seed, self.posicao).cmp(&(outro.seed, outro.posicao)))
    }

    pub fn dezena(&self, concurso: u32) -> u8 {
        dezenas_por_posicao(self.seed, concurso)[self.posicao as usize - 1]
    }
}

/// O bilhete com as melhores posições de todas as seeds: desce pelo ranking de
/// pares e pega a dezena que cada um gera no concurso, pulando as repetidas.
/// Devolve os índices usados do ranking.
pub fn mesclar(pares: &[Par], dezenas: usize, concurso: u32) -> Vec<usize> {
    let mut usadas = 0u64;
    let mut escolhidos = Vec::with_capacity(dezenas);
    for (i, p) in pares.iter().enumerate() {
        let bit = 1 << p.dezena(concurso);
        if escolhidos.len() < dezenas && usadas & bit == 0 {
            usadas |= bit;
            escolhidos.push(i);
        }
    }
    escolhidos
}

/// O bilhete com as dezenas que mais aparecem em `linhas`, e em quantas linhas
/// cada uma está. Cada linha vem com a colocação dela no ranking: no empate,
/// vence a dezena da linha mais bem colocada e, se ainda empatar, a menor.
pub fn mais_comuns<'a>(
    linhas: impl IntoIterator<Item = (usize, &'a [u8])>,
    dezenas: usize,
) -> Vec<(u8, u32)> {
    let mut contagem = [(0u32, usize::MAX); 61];
    for (lugar, linha) in linhas {
        for &d in linha {
            let (vezes, melhor) = &mut contagem[d as usize];
            *vezes += 1;
            *melhor = lugar.min(*melhor);
        }
    }
    let mut ordem: Vec<u8> = (1..=60).filter(|&d| contagem[d as usize].0 > 0).collect();
    ordem.sort_unstable_by_key(|&d| {
        let (vezes, melhor) = contagem[d as usize];
        (std::cmp::Reverse(vezes), melhor, d)
    });
    ordem.truncate(dezenas);
    ordem.into_iter().map(|d| (d, contagem[d as usize].0)).collect()
}

/// Tamanhos de bilhete aceitos pela Caixa.
pub const MENOR_BILHETE: usize = 6;
pub const MAIOR_BILHETE: usize = 20;
pub const TAMANHOS: usize = MAIOR_BILHETE - MENOR_BILHETE + 1;
/// Preço de seis dezenas em reais (Caixa, dezembro de 2026).
pub const PRECO_BASE: u64 = 6;

/// Custo do bilhete em reais: uma aposta mínima por combinação de 6 dezenas.
pub fn preco(dezenas: usize) -> u64 {
    let n = dezenas as u64;
    n * (n - 1) * (n - 2) * (n - 3) * (n - 4) * (n - 5) / 720 * PRECO_BASE
}

/// Quadra, quina e sena.
pub const FAIXAS: usize = 3;
/// Combinações de faixas que um ranking pode somar: um bit por faixa, de 1 (só
/// quadra) a 7 (as três).
pub const COMBINACOES: usize = 7;
/// Prêmio mediano por ganhador, em centavos: 287 concursos comuns, sem os
/// especiais, de 04/01/2025 a 15/12/2026.
pub const VALORES: [u64; FAIXAS] = [96_114, 4_393_293, 4_791_888_756];

/// Quadras, quinas e senas que um bilhete ganha em um concurso com `acertos`.
/// Um bilhete com mais de 6 dezenas são várias apostas, e várias podem ganhar.
pub fn premios(dezenas: usize, acertos: usize) -> [u64; FAIXAS] {
    let fora = (dezenas - acertos) as u64;
    match acertos {
        4 => [fora * (fora - 1) / 2, 0, 0],
        5 => [5 * fora * (fora - 1) / 2, fora, 0],
        6 => [15 * (fora * fora.saturating_sub(1) / 2), 6 * fora, 1],
        _ => [0; FAIXAS],
    }
}

/// Quanto vale um concurso com 4, 5 e 6 acertos, somando só algumas faixas.
pub fn pesos(dezenas: usize, combinacao: usize) -> [u64; 3] {
    [4, 5, 6].map(|acertos| {
        let p = premios(dezenas, acertos);
        (0..FAIXAS).filter(|i| combinacao >> i & 1 == 1).map(|i| p[i] * VALORES[i]).sum()
    })
}

/// Centavos ganhos, dados os concursos com 4, 5 e 6 acertos e quanto vale cada um.
pub fn ganho(concursos: [u32; 3], pesos: &[u64]) -> u64 {
    concursos.iter().zip(pesos).map(|(&n, peso)| u64::from(n) * peso).sum()
}

/// Conta, de uma vez, os concursos com 4, 5 e 6 acertos em todos os tamanhos de
/// bilhete.
///
/// O bilhete de cada tamanho contém o do tamanho anterior. Então, em um
/// concurso, se a quarta melhor posição que acertou é a 11ª da seed, os bilhetes
/// de 11 dezenas em diante fizeram pelo menos 4 acertos. Basta contar em que
/// colocação ficaram a quarta, a quinta e a sexta.
#[derive(Clone, Copy, Default)]
pub struct Faixas([[u32; 3]; TAMANHOS]);

impl Faixas {
    /// `colocacoes` tem um bit para cada uma das 20 melhores posições que
    /// acertou o concurso, com a melhor no bit 0.
    #[inline(always)]
    pub fn somar(&mut self, colocacoes: u32) {
        let mut c = colocacoes;
        for _ in 0..3 {
            c &= c.wrapping_sub(1);
        }
        let mut j = 0;
        while c != 0 {
            let dezenas = (c.trailing_zeros() as usize + 1).max(MENOR_BILHETE);
            self.0[dezenas - MENOR_BILHETE][j] += 1;
            c &= c - 1;
            j += 1;
        }
    }

    /// Concursos com exatamente 4, 5 e 6 acertos, para cada tamanho de bilhete.
    pub fn por_tamanho(&self) -> [[u32; 3]; TAMANHOS] {
        let mut ao_menos = [0; 3];
        self.0.map(|novos| {
            for (a, n) in ao_menos.iter_mut().zip(novos) {
                *a += n;
            }
            let [q, c, s] = ao_menos;
            [q - c, c - s, s]
        })
    }
}

/// Uma seed no ranking por prêmios.
#[derive(Clone, Debug, PartialEq)]
pub struct Premiada {
    /// Centavos ganhos nas faixas do ranking, em todos os concursos.
    pub ganho: u64,
    pub nota: Nota,
}

impl Premiada {
    pub fn nova(nota: Nota, combinacao: usize) -> Self {
        let [.., q, c, s] = nota.distribuicao;
        let ganho = ganho([q, c, s], &pesos(nota.posicoes.len(), combinacao));
        Premiada { ganho, nota }
    }

    /// Maior ganho primeiro. No empate, a ordem do ranking comum.
    pub fn ordem(&self, outra: &Premiada) -> Ordering {
        outra.ganho.cmp(&self.ganho).then_with(|| self.nota.ordem(&outra.nota))
    }

    /// Quadras, quinas e senas ganhas em todos os concursos.
    pub fn premios(&self) -> [u64; FAIXAS] {
        let mut soma = [0; FAIXAS];
        for acertos in 4..=6 {
            let p = premios(self.nota.posicoes.len(), acertos);
            for (s, p) in soma.iter_mut().zip(p) {
                *s += p * u64::from(self.nota.distribuicao[acertos]);
            }
        }
        soma
    }
}

/// Avalia uma seed. As posições do bilhete são as `dezenas` posições que mais
/// caíram em números sorteados.
pub fn avaliar(seed: u64, concursos: &[Concurso], dezenas: usize) -> Nota {
    let mut a = Analise::default();
    a.analisar(seed, concursos);
    a.nota(dezenas, concursos)
}

/// Os acertos de uma seed nas 60 posições. Serve para bilhetes de qualquer
/// tamanho, e a memória é reaproveitada entre seeds.
#[derive(Default)]
pub struct Analise {
    seed: u64,
    /// Um bit por posição acertada, em cada concurso.
    mascaras: Vec<u64>,
    /// Posições com mais acertos primeiro. No empate, a menor posição.
    ordem: Vec<u8>,
    acertos: Vec<u32>,
}

impl Analise {
    pub fn analisar(&mut self, seed: u64, concursos: &[Concurso]) {
        self.seed = seed;
        self.acertos.clear();
        self.acertos.resize(POSICOES, 0);
        self.mascaras.clear();
        for c in concursos {
            let posicoes = posicao_das_dezenas(seed, c.concurso);
            let mut m = 0u64;
            for &d in &c.dezenas {
                let p = posicoes[d as usize - 1];
                m |= 1 << p;
                self.acertos[p as usize] += 1;
            }
            self.mascaras.push(m);
        }
        self.ordem.clear();
        self.ordem.extend(0..POSICOES as u8);
        let acertos = &self.acertos;
        self.ordem.sort_unstable_by_key(|&p| (std::cmp::Reverse(acertos[p as usize]), p));
    }

    pub fn total(&self, dezenas: usize) -> u32 {
        self.ordem[..dezenas].iter().map(|&p| self.acertos[p as usize]).sum()
    }

    /// Os pares desta seed com pelo menos `corte` acertos, os melhores primeiro.
    pub fn pares(&self, corte: u32) -> impl Iterator<Item = Par> + '_ {
        self.ordem
            .iter()
            .map(|&p| (p, self.acertos[p as usize]))
            .take_while(move |&(_, acertos)| acertos >= corte)
            .map(|(p, acertos)| Par {
                seed: self.seed,
                posicao: p + 1,
                acertos,
                sequencia: maior_sequencia(&self.mascaras, p),
            })
    }

    /// O mesmo que a `distribuicao` de `nota`, para todos os tamanhos juntos.
    pub fn faixas(&self) -> [[u32; 3]; TAMANHOS] {
        let mut colocacao = [0u32; POSICOES];
        for (i, &p) in self.ordem[..MAIOR_BILHETE].iter().enumerate() {
            colocacao[p as usize] = 1 << i;
        }
        let mut faixas = Faixas::default();
        for &m in &self.mascaras {
            let (mut m, mut c) = (m, 0);
            while m != 0 {
                c |= colocacao[m.trailing_zeros() as usize];
                m &= m - 1;
            }
            faixas.somar(c);
        }
        faixas.por_tamanho()
    }

    pub fn nota(&self, dezenas: usize, concursos: &[Concurso]) -> Nota {
        let mut escolhidas = self.ordem[..dezenas].to_vec();
        escolhidas.sort_unstable();
        let bilhete: u64 = escolhidas.iter().map(|&p| 1u64 << p).sum();
        let mut nota = Nota {
            seed: self.seed,
            total: self.total(dezenas),
            posicoes: escolhidas.iter().map(|p| p + 1).collect(),
            acertos: escolhidas.iter().map(|&p| self.acertos[p as usize]).collect(),
            sequencias: escolhidas.iter().map(|&p| maior_sequencia(&self.mascaras, p)).collect(),
            sequencia: 0,
            melhor: 0,
            melhor_concurso: 0,
            distribuicao: [0; 7],
        };
        nota.sequencia = nota.sequencias.iter().copied().max().unwrap_or(0);
        for (m, c) in self.mascaras.iter().zip(concursos) {
            let k = (m & bilhete).count_ones() as u8;
            nota.distribuicao[k as usize] += 1;
            if k > nota.melhor {
                nota.melhor = k;
                nota.melhor_concurso = c.concurso;
            }
        }
        nota
    }
}
/// Maior número de concursos seguidos em que a posição caiu em dezena sorteada.
fn maior_sequencia(mascaras: &[u64], posicao: u8) -> u32 {
    let (mut maior, mut atual) = (0, 0);
    for m in mascaras {
        atual = if m >> posicao & 1 == 1 { atual + 1 } else { 0 };
        maior = maior.max(atual);
    }
    maior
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
                let n = avaliar(seed, &cs, dezenas);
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
        let n = avaliar(5, &cs, 6);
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
    fn sequencia_so_conta_a_mesma_posicao() {
        // As posições 0 e 1 se revezam: sempre há acerto, mas nunca na mesma.
        let alternadas = [0b01, 0b10, 0b01, 0b10];
        assert_eq!(maior_sequencia(&alternadas, 0), 1);
        assert_eq!(maior_sequencia(&alternadas, 1), 1);
        assert_eq!(maior_sequencia(&[0b01, 0b11, 0b01, 0b10, 0b01], 0), 3);
        assert_eq!(maior_sequencia(&[], 0), 0);
    }

    #[test]
    fn sequencias_batem_com_a_conferencia_direta() {
        let cs = concursos(400);
        for seed in 0..20 {
            let n = avaliar(seed, &cs, 6);
            for (i, &p) in n.posicoes.iter().enumerate() {
                let certos: Vec<bool> = cs
                    .iter()
                    .map(|c| c.dezenas.contains(&dezenas_por_posicao(seed, c.concurso)[p as usize - 1]))
                    .collect();
                assert_eq!(n.acertos[i] as usize, certos.iter().filter(|&&c| c).count());
                let maior = certos.split(|&c| !c).map(<[bool]>::len).max().unwrap();
                assert_eq!(n.sequencias[i] as usize, maior);
            }
            assert_eq!(n.acertos.iter().sum::<u32>(), n.total);
            assert_eq!(Some(&n.sequencia), n.sequencias.iter().max());
        }
    }

    #[test]
    fn bilhete_mesclado_pula_dezenas_repetidas() {
        let concurso = 3100;
        let par = |seed, dezena: u8| {
            let d = dezenas_por_posicao(seed, concurso);
            let i = d.iter().position(|&x| x == dezena).unwrap();
            Par { seed, posicao: i as u8 + 1, acertos: 0, sequencia: 0 }
        };
        // Três seeds geram a mesma dezena, e uma seed entra com duas posições.
        let pares = [(1, 10), (2, 10), (3, 25), (4, 10), (1, 7), (5, 25), (6, 60), (7, 1)]
            .map(|(s, d)| par(s, d));
        assert_eq!(mesclar(&pares, 4, concurso), [0, 2, 4, 6]);
        assert_eq!(mesclar(&pares, 20, concurso), [0, 2, 4, 6, 7]);
        assert_eq!(pares[2].dezena(concurso), 25);
    }

    #[test]
    fn mais_comuns_conta_linhas_e_desempata_pela_colocacao() {
        let linhas: [&[u8]; 4] = [&[9, 5], &[5, 7], &[7, 3], &[60, 5]];
        let com_lugar = || linhas.iter().copied().enumerate();
        assert_eq!(mais_comuns(com_lugar(), 6), [(5, 3), (7, 2), (9, 1), (3, 1), (60, 1)]);
        assert_eq!(mais_comuns(com_lugar(), 2), [(5, 3), (7, 2)]);
        // Na mesma colocação, a menor.
        assert_eq!(mais_comuns([(0, &[8u8, 2][..])], 1), [(2, 1)]);
        assert_eq!(mais_comuns([], 6), []);
    }

    #[test]
    fn faixas_batem_com_a_nota_de_cada_tamanho() {
        let cs = concursos(400);
        let mut a = Analise::default();
        let mut vistas = [0; 3];
        for seed in 0..30 {
            a.analisar(seed, &cs);
            for (i, f) in a.faixas().iter().enumerate() {
                assert_eq!(f[..], a.nota(i + MENOR_BILHETE, &cs).distribuicao[4..]);
                (0..3).for_each(|j| vistas[j] += f[j]);
            }
        }
        assert!(vistas.iter().all(|&v| v > 0));
    }

    #[test]
    fn premios_batem_com_a_contagem_das_apostas() {
        // Enumera as apostas de 6 dezenas dentro do bilhete.
        for dezenas in [6usize, 7, 9, 12] {
            for acertos in 0..=6 {
                let mut soma = [0; FAIXAS];
                for aposta in (0u32..1 << dezenas).filter(|a| a.count_ones() == 6) {
                    let certas = (aposta & ((1 << acertos) - 1)).count_ones() as usize;
                    if certas >= 4 {
                        soma[certas - 4] += 1;
                    }
                }
                assert_eq!(premios(dezenas, acertos), soma, "{dezenas} {acertos}");
            }
        }
        assert_eq!(pesos(6, 7), VALORES);
        assert_eq!(pesos(7, 1), [3 * VALORES[0], 5 * VALORES[0], 0]);
    }

    #[test]
    fn precos_da_tabela_da_caixa() {
        let tabela = [(6, 6), (7, 42), (8, 168), (15, 30_030), (20, 232_560)];
        assert!(tabela.iter().all(|&(n, reais)| preco(n) == reais));
    }

    #[test]
    fn melhor_seed_vem_primeiro() {
        let cs = concursos(100);
        let mut v: Vec<Nota> = (0..50).map(|s| avaliar(s, &cs, 6)).collect();
        v.sort_by(Nota::ordem);
        assert!(v.windows(2).all(|p| p[0].total >= p[1].total));
    }
}
