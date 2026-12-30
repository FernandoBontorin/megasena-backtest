//! O filtro rápido: acha, em um lote, as seeds que valem uma análise completa.
//!
//! Uma seed passa se ela ou uma de suas posições entra em algum ranking, ou se uma das 6 melhores posições
//! acertou concursos seguidos o bastante. As ideias que deixam isso rápido:
//!
//! - Uma tabela na memória guarda, para cada concurso e embaralhamento, as
//!   posições que acertariam, um bit por posição. Avaliar um concurso é uma
//!   leitura e um giro de bits.
//! - Os acertos das 60 posições são contados juntos, em 12 planos de bits,
//!   somando 16 concursos por vez (contador de Harley-Seal).
//! - As sequências saem de ANDs que reaproveitam as anteriores: 1, 3, 9 e 10
//!   concursos seguidos, em vez de testar cada sequência do começo.
//! - Os prêmios precisam de uma segunda passada, porque dependem das melhores
//!   posições. Ela conta os 15 tamanhos de bilhete juntos (`Faixas`).
//! - Com AVX2, cada thread avalia 4 seeds por vez, em blocos de concursos que
//!   cabem no cache.
//!
//! O resultado é o mesmo com AVX2, sem AVX2 e na GPU (`gpu`).

pub use crate::avaliacao::TAMANHOS;
use crate::avaliacao::{ganho, pesos, Concurso, Faixas, COMBINACOES, MAIOR_BILHETE, MENOR_BILHETE};
use crate::sorteio::{chave, escolher, sal, BASE, BASES, POSICOES, TODAS};
use std::sync::atomic::{AtomicU64, Ordering};

pub const MAIOR_SEQUENCIA: u32 = 30;
/// Contadores de 12 bits.
pub const MAXIMO_CONCURSOS: usize = 4095;
const PLANOS: usize = 12;
const PEDACO: u64 = 64;

/// Total mínimo para entrar no ranking de cada tamanho de bilhete e, no fim, os
/// acertos mínimos de uma posição sozinha.
pub type Cortes = [u32; TAMANHOS + 1];

/// O que uma seed precisa ter para passar, além da sequência da tabela.
#[derive(Clone)]
pub struct Filtro {
    pub cortes: Cortes,
    pub premios: Limites,
}

/// Para cada tamanho de bilhete e combinação de faixas, quanto valem 4, 5 e 6
/// acertos e o ganho mínimo para passar.
pub type Limites = [[[u64; 4]; COMBINACOES]; TAMANHOS];

/// `minimo` recebe o tamanho do bilhete e a combinação de faixas.
pub fn limites(minimo: impl Fn(usize, usize) -> u64) -> Limites {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let (dezenas, combinacao) = (i + MENOR_BILHETE, j + 1);
            let [a, b, c] = pesos(dezenas, combinacao);
            [a, b, c, minimo(dezenas, combinacao)]
        })
    })
}

fn passa_por_premio(faixas: &Faixas, limites: &Limites) -> bool {
    let por_tamanho = faixas.por_tamanho();
    limites.iter().zip(por_tamanho).any(|(l, f)| l.iter().any(|l| ganho(f, l) >= l[3]))
}

/// As 20 melhores posições de uma seed.
#[derive(Clone, Copy)]
struct Melhores {
    mascara: u64,
    /// O bit da colocação de cada posição, ou 0.
    colocacao: [u32; POSICOES],
}

impl Melhores {
    const NENHUMA: Self = Melhores { mascara: 0, colocacao: [0; POSICOES] };

    #[inline(always)]
    fn colocacoes(&self, acertos: u64) -> u32 {
        let (mut m, mut c) = (acertos & self.mascara, 0);
        while m != 0 {
            c |= self.colocacao[m.trailing_zeros() as usize];
            m &= m - 1;
        }
        c
    }
}

#[derive(Clone)]
pub struct Tabela {
    /// `BASES` máscaras por concurso.
    pub mascaras: Vec<u64>,
    pub sais: Vec<u32>,
    /// Concursos seguidos na mesma posição para a seed passar.
    pub sequencia: u32,
}

impl Tabela {
    pub fn nova(concursos: &[Concurso], sequencia: u32) -> Self {
        let mut mascaras = Vec::with_capacity(concursos.len() * BASES);
        for c in concursos {
            mascaras.extend(
                BASE.iter()
                    .map(|b| c.dezenas.iter().fold(0u64, |m, &d| m | 1 << b[d as usize - 1])),
            );
        }
        let sais = concursos.iter().map(|c| sal(c.concurso)).collect();
        Tabela { mascaras, sais, sequencia }
    }
}

/// Seeds de `inicio..fim` que passam no filtro, em ordem.
pub fn filtrar(t: &Tabela, filtro: &Filtro, inicio: u64, fim: u64, threads: usize) -> Vec<u64> {
    let (mut seeds, ()) = dividir(t, filtro, inicio, fim, threads, |_| ());
    seeds.sort_unstable();
    seeds
}

/// Filtra em `threads` núcleos enquanto `junto` trabalha na thread atual. Todos
/// tiram suas seeds da mesma fila, que é o número da próxima seed livre, então
/// cada um faz o quanto consegue. As seeds voltam fora de ordem.
pub fn dividir<R>(
    t: &Tabela,
    filtro: &Filtro,
    inicio: u64,
    fim: u64,
    threads: usize,
    junto: impl FnOnce(&AtomicU64) -> R,
) -> (Vec<u64>, R) {
    let fila = AtomicU64::new(inicio);
    std::thread::scope(|s| {
        let trabalhos: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut passaram = Vec::new();
                    loop {
                        let a = fila.fetch_add(PEDACO, Ordering::Relaxed);
                        if a >= fim {
                            return passaram;
                        }
                        pedaco(t, filtro, a, (a + PEDACO).min(fim), &mut passaram);
                    }
                })
            })
            .collect();
        let r = junto(&fila);
        let seeds =
            trabalhos.into_iter().flat_map(|t| t.join().expect("thread de busca falhou")).collect();
        (seeds, r)
    })
}
fn pedaco(t: &Tabela, filtro: &Filtro, inicio: u64, fim: u64, passaram: &mut Vec<u64>) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("popcnt") {
        // SAFETY: o processador tem as instruções pedidas.
        return unsafe { avx2::pedaco(t, filtro, inicio, fim, passaram) };
    }
    simples(t, filtro, inicio, fim, passaram);
}

/// A posição (de 0 a 59) acertou concursos seguidos o bastante? Uma sequência de
/// L concursos sempre passa por um múltiplo de L, então basta partir deles.
pub fn posicao_tem_sequencia(t: &Tabela, seed: u64, posicao: u32) -> bool {
    let c = chave(seed);
    let certa = |i: usize| {
        let (k, giro) = escolher(c, t.sais[i]);
        let m = t.mascaras[i * BASES + k];
        (m << giro | m >> (POSICOES as u32 - giro)) >> posicao & 1 == 1
    };
    let l = t.sequencia as usize;
    (0..t.sais.len()).step_by(l).filter(|&i| certa(i)).any(|i| {
        let antes = (0..i).rev().take_while(|&j| certa(j)).take(l).count();
        let depois = (i + 1..t.sais.len()).take_while(|&j| certa(j)).take(l).count();
        antes + 1 + depois >= l
    })
}

/// Uma das 6 melhores posições da seed acertou concursos seguidos o bastante?
pub fn tem_sequencia(t: &Tabela, seed: u64) -> bool {
    let c = chave(seed);
    let mut ms: Vec<u64> = t
        .sais
        .iter()
        .zip(t.mascaras.chunks_exact(BASES))
        .map(|(&s, linha)| {
            let (k, giro) = escolher(c, s);
            (linha[k] << giro | linha[k] >> (POSICOES as u32 - giro)) & TODAS
        })
        .collect();
    // Quase todas as suspeitas caem aqui, sem precisar contar os acertos.
    let originais = ms.clone();
    let mut tem = 1;
    while tem < t.sequencia as usize {
        let passo = tem.min(t.sequencia as usize - tem);
        if ms.len() <= passo {
            return false;
        }
        for i in 0..ms.len() - passo {
            ms[i] &= ms[i + passo];
        }
        ms.truncate(ms.len() - passo);
        tem += passo;
    }
    let seguidos = ms.iter().fold(0, |s, m| s | m);
    if seguidos == 0 {
        return false;
    }
    let mut acertos = [0; POSICOES];
    for mut m in originais {
        while m != 0 {
            acertos[m.trailing_zeros() as usize] += 1;
            m &= m - 1;
        }
    }
    let mut ordem: [usize; POSICOES] = std::array::from_fn(|p| p);
    ordem.sort_unstable_by_key(|&p| (std::cmp::Reverse(acertos[p]), p));
    ordem[..MENOR_BILHETE].iter().any(|&p| seguidos >> p & 1 == 1)
}

/// Uma seed por vez, para processadores sem AVX2.
fn simples(t: &Tabela, filtro: &Filtro, inicio: u64, fim: u64, passaram: &mut Vec<u64>) {
    let mut ms = Vec::with_capacity(t.sais.len());
    for seed in inicio..fim {
        let c = chave(seed);
        let mut planos = [0u64; PLANOS];
        ms.clear();
        for (&s, linha) in t.sais.iter().zip(t.mascaras.chunks_exact(BASES)) {
            let (k, giro) = escolher(c, s);
            let m = (linha[k] << giro | linha[k] >> (POSICOES as u32 - giro)) & TODAS;
            ms.push(m);
            let mut vai_um = m;
            for p in &mut planos {
                (*p, vai_um) = (*p ^ vai_um, *p & vai_um);
                if vai_um == 0 {
                    break;
                }
            }
        }
        let seguidos = ms
            .windows(t.sequencia as usize)
            .fold(0, |s, w| s | w.iter().fold(TODAS, |x, m| x & m));
        let passou = passa(&planos, seguidos, &filtro.cortes).is_none_or(|melhores| {
            let mut faixas = Faixas::default();
            ms.iter().for_each(|&m| faixas.somar(melhores.colocacoes(m)));
            passa_por_premio(&faixas, &filtro.premios)
        });
        if passou {
            passaram.push(seed);
        }
    }
}

/// Extrai as melhores posições dos planos de bits e compara com os cortes. Se a
/// seed ainda não passou, devolve as posições para contar os prêmios.
#[inline(always)]
fn passa(planos: &[u64; PLANOS], seguidos: u64, cortes: &Cortes) -> Option<Melhores> {
    let (mut livres, mut total) = (TODAS, 0);
    let mut melhores = Melhores::NENHUMA;
    for k in 1..=MAIOR_BILHETE {
        let mut s = livres;
        for (j, p) in planos.iter().enumerate().rev() {
            if s & p != 0 {
                s &= p;
                total += 1 << j;
            }
        }
        livres ^= s & s.wrapping_neg();
        melhores.colocacao[s.trailing_zeros() as usize] = 1 << (k - 1);
        // A primeira extraída é a melhor posição da seed.
        if k == 1 && total >= cortes[TAMANHOS] {
            return None;
        }
        if k == MENOR_BILHETE && seguidos & (TODAS ^ livres) != 0 {
            return None;
        }
        if k >= MENOR_BILHETE && total >= cortes[k - MENOR_BILHETE] {
            return None;
        }
    }
    melhores.mascara = TODAS ^ livres;
    Some(melhores)
}

#[cfg(target_arch = "x86_64")]
mod avx2 {
    use super::*;
    use std::arch::x86_64::*;

    /// Concursos por bloco. É múltiplo de 16.
    const BLOCO: usize = 128;
    const ANTES: usize = MAIOR_SEQUENCIA as usize - 1;

    /// Quatro seeds em andamento.
    struct Grupo {
        a: __m128i,
        b: __m128i,
        planos: [__m256i; PLANOS],
        seguidos: __m256i,
        /// Últimos concursos do bloco anterior, para as sequências que cruzam blocos.
        antes: [__m256i; ANTES],
    }

    #[inline(always)]
    unsafe fn somar(a: __m256i, b: __m256i, c: __m256i) -> (__m256i, __m256i) {
        let meia = _mm256_xor_si256(a, b);
        let alto = _mm256_or_si256(_mm256_and_si256(a, b), _mm256_and_si256(meia, c));
        (alto, _mm256_xor_si256(meia, c))
    }

    #[target_feature(enable = "avx2,popcnt")]
    pub unsafe fn pedaco(
        t: &Tabela,
        filtro: &Filtro,
        inicio: u64,
        fim: u64,
        passaram: &mut Vec<u64>,
    ) {
        let zero = _mm256_setzero_si256();
        let mut grupos: Vec<Grupo> = (inicio..fim)
            .step_by(4)
            .map(|s| {
                let c: [(u32, u32); 4] = std::array::from_fn(|j| chave(s.wrapping_add(j as u64)));
                Grupo {
                    a: _mm_setr_epi32(c[0].0 as i32, c[1].0 as i32, c[2].0 as i32, c[3].0 as i32),
                    b: _mm_setr_epi32(c[0].1 as i32, c[1].1 as i32, c[2].1 as i32, c[3].1 as i32),
                    planos: [zero; PLANOS],
                    seguidos: zero,
                    antes: [zero; ANTES],
                }
            })
            .collect();

        let mut ms = [zero; ANTES + BLOCO];
        for (sais, linhas) in t.sais.chunks(BLOCO).zip(t.mascaras.chunks(BLOCO * BASES)) {
            for g in &mut grupos {
                bloco(g, sais, linhas, t.sequencia as usize, &mut ms);
            }
        }

        let mut notas = Vec::with_capacity(grupos.len());
        for g in &grupos {
            let planos: [[u64; 4]; PLANOS] = std::mem::transmute(g.planos);
            let seguidos: [u64; 4] = std::mem::transmute(g.seguidos);
            let n: [Option<Melhores>; 4] = std::array::from_fn(|j| {
                passa(&std::array::from_fn(|i| planos[i][j]), seguidos[j], &filtro.cortes)
            });
            notas.push(n);
        }
        let mut faixas = vec![[Faixas::default(); 4]; grupos.len()];
        for (sais, linhas) in t.sais.chunks(BLOCO).zip(t.mascaras.chunks(BLOCO * BASES)) {
            for ((g, n), f) in grupos.iter().zip(&notas).zip(&mut faixas) {
                contar(g, n, sais, linhas, f);
            }
        }
        let passou = notas
            .iter()
            .flatten()
            .zip(faixas.iter().flatten())
            .map(|(n, f)| n.is_none() || passa_por_premio(f, &filtro.premios));
        passaram.extend((inicio..fim).zip(passou).filter(|(_, p)| *p).map(|(s, _)| s));
    }

    /// Conta os prêmios de cada seed que ainda não passou.
    #[target_feature(enable = "avx2,popcnt")]
    unsafe fn contar(
        g: &Grupo,
        melhores: &[Option<Melhores>; 4],
        sais: &[u32],
        linhas: &[u64],
        faixas: &mut [Faixas; 4],
    ) {
        let das_seeds = melhores.each_ref().map(|m| m.as_ref().map_or(0, |m| m.mascara));
        let das_seeds: __m256i = std::mem::transmute(das_seeds);
        let menos_um = _mm256_set1_epi64x(-1);
        for (&sal, linha) in sais.iter().zip(linhas.chunks_exact(BASES)) {
            let acertos = _mm256_and_si256(mascaras(g, sal, linha), das_seeds);
            // Apaga um acerto por vez. O que sobra depois de 3 é quadra ou mais.
            let tirar = |x| _mm256_and_si256(x, _mm256_add_epi64(x, menos_um));
            let x = tirar(tirar(tirar(acertos)));
            if _mm256_testz_si256(x, x) == 1 {
                continue;
            }
            let sobra: [u64; 4] = std::mem::transmute(x);
            let acertos: [u64; 4] = std::mem::transmute(acertos);
            for j in 0..4 {
                if let (true, Some(m)) = (sobra[j] != 0, &melhores[j]) {
                    faixas[j].somar(m.colocacoes(acertos[j]));
                }
            }
        }
    }

    /// `sorteio::escolher` e a leitura da tabela, para as quatro seeds do grupo.
    #[inline(always)]
    unsafe fn mascaras(g: &Grupo, sal: u32, linha: &[u64]) -> __m256i {
        let c1 = _mm_set1_epi32(0x85EB_CA6Bu32 as i32);
        let c2 = _mm_set1_epi32(0xC2B2_AE35u32 as i32);
        let posicoes = _mm_set1_epi32(POSICOES as i32);
        let posicoes64 = _mm256_set1_epi64x(POSICOES as i64);
        let mut x = _mm_add_epi32(g.a, _mm_set1_epi32(sal as i32));
        x = _mm_xor_si128(x, _mm_srli_epi32(x, 16));
        x = _mm_xor_si128(_mm_mullo_epi32(x, c1), g.b);
        x = _mm_mullo_epi32(_mm_xor_si128(x, _mm_srli_epi32(x, 13)), c2);
        x = _mm_xor_si128(x, _mm_srli_epi32(x, 16));
        let giro = _mm_srli_epi32(_mm_mullo_epi32(_mm_srli_epi32(x, 8), posicoes), 24);
        let giro = _mm256_cvtepu32_epi64(giro);
        // Leituras separadas são mais rápidas que a instrução gather aqui.
        let ler = |k: i32| linha[k as u32 as usize % BASES] as i64;
        let m = _mm256_setr_epi64x(
            ler(_mm_cvtsi128_si32(x)),
            ler(_mm_extract_epi32(x, 1)),
            ler(_mm_extract_epi32(x, 2)),
            ler(_mm_extract_epi32(x, 3)),
        );
        let volta = _mm256_srlv_epi64(m, _mm256_sub_epi64(posicoes64, giro));
        let m = _mm256_or_si256(_mm256_sllv_epi64(m, giro), volta);
        _mm256_and_si256(m, _mm256_set1_epi64x(TODAS as i64))
    }

    #[target_feature(enable = "avx2,popcnt")]
    unsafe fn bloco(
        g: &mut Grupo,
        sais: &[u32],
        linhas: &[u64],
        sequencia: usize,
        ms: &mut [__m256i; ANTES + BLOCO],
    ) {
        let n = sais.len();
        // As máscaras deste bloco começam em `d`, depois das do bloco anterior.
        let d = sequencia - 1;
        ms[..d].copy_from_slice(&g.antes[..d]);

        for (i, (&sal, linha)) in sais.iter().zip(linhas.chunks_exact(BASES)).enumerate() {
            ms[d + i] = mascaras(g, sal, linha);
        }
        g.antes[..d].copy_from_slice(&ms[n..n + d]);

        // Completa com concursos vazios, que não somam nada.
        let zero = _mm256_setzero_si256();
        let cheio = n.next_multiple_of(16);
        ms[d + n..d + cheio].fill(zero);
        let p = &mut g.planos;
        for m in ms[d..d + cheio].chunks_exact(16) {
            let mut quatro = |j: usize| {
                let (t1, um) = somar(p[0], m[j], m[j + 1]);
                let (t2, um) = somar(um, m[j + 2], m[j + 3]);
                let (f, dois) = somar(p[1], t1, t2);
                (p[0], p[1]) = (um, dois);
                f
            };
            let f = [quatro(0), quatro(4), quatro(8), quatro(12)];
            let (e1, q) = somar(p[2], f[0], f[1]);
            let (e2, q) = somar(q, f[2], f[3]);
            let (mut vai_um, oito) = somar(p[3], e1, e2);
            (p[2], p[3]) = (q, oito);
            for p in &mut p[4..] {
                let c = _mm256_and_si256(*p, vai_um);
                *p = _mm256_xor_si256(*p, vai_um);
                vai_um = c;
            }
        }

        // ms[i] passa a dizer quais posições acertaram os últimos `tem` concursos.
        let mut tem = 1;
        while tem < sequencia {
            let passo = tem.min(sequencia - tem);
            for i in (passo..d + n).rev() {
                ms[i] = _mm256_and_si256(ms[i], ms[i - passo]);
            }
            tem += passo;
        }
        for m in &ms[d..d + n] {
            g.seguidos = _mm256_or_si256(g.seguidos, *m);
        }
    }
}

#[cfg(test)]
pub mod testes {
    use super::*;
    use crate::avaliacao::{Analise, Premiada};

    pub fn concursos(n: u32) -> Vec<Concurso> {
        (1..=n)
            .map(|c| Concurso {
                concurso: c,
                data: String::new(),
                dezenas: std::array::from_fn(|i| ((c as usize * 7 + i * 10) % 60) as u8 + 1),
            })
            .collect()
    }

    /// O filtro escrito do jeito óbvio, a partir da análise completa.
    pub fn direto(cs: &[Concurso], sequencia: u32, f: &Filtro, ini: u64, fim: u64) -> Vec<u64> {
        let cortes = &f.cortes;
        let mut a = Analise::default();
        (ini..fim)
            .filter(|&s| {
                a.analisar(s, cs);
                a.nota(6, cs).sequencia >= sequencia
                    || (6..=20).any(|n| a.total(n) >= cortes[n - 6])
                    || a.pares(cortes[TAMANHOS]).next().is_some()
                    || (6..=20).any(|d| {
                        let n = a.nota(d, cs);
                        (0..COMBINACOES).any(|i| {
                            Premiada::nova(n.clone(), i + 1).ganho >= f.premios[d - 6][i][3]
                        })
                    })
            })
            .collect()
    }

    /// Cortes que deixam passar poucas seeds por ranking, para testar cada um.
    /// Com `alvo`, só um tamanho de bilhete e uma combinação de faixas valem.
    pub fn filtro(cs: &[Concurso], amostra: u64, alvo: Option<(usize, usize)>) -> Filtro {
        let mut a = Analise::default();
        let mut maiores = [0; TAMANHOS + 1];
        let mut ganhos = [[1; COMBINACOES]; TAMANHOS];
        for s in 0..amostra {
            a.analisar(s, cs);
            for (i, m) in maiores[..TAMANHOS].iter_mut().enumerate() {
                *m = a.total(i + 6).max(*m);
                let nota = a.nota(i + 6, cs);
                for (j, g) in ganhos[i].iter_mut().enumerate() {
                    *g = Premiada::nova(nota.clone(), j + 1).ganho.max(*g);
                }
            }
            maiores[TAMANHOS] = a.pares(0).next().unwrap().acertos.max(maiores[TAMANHOS]);
        }
        let vale = |d, c| alvo.is_none_or(|a| a == (d, c));
        Filtro {
            cortes: if alvo.is_none() { maiores } else { [u32::MAX; TAMANHOS + 1] },
            premios: limites(|d, c| if vale(d, c) { ganhos[d - 6][c - 1] } else { u64::MAX }),
        }
    }

    pub const ALVOS: [Option<(usize, usize)>; 4] = [None, Some((6, 1)), Some((13, 2)), Some((20, 7))];

    #[test]
    fn filtro_bate_com_a_analise_completa() {
        // Quantidades em volta dos blocos de 16 e 128, e sequências variadas.
        for n in [40, 128, 129, 500, 1000] {
            let cs = concursos(n);
            for (i, sequencia) in [1, 2, 3, 5, 6, 9, 10, 30].into_iter().enumerate() {
                let c = filtro(&cs, 300, ALVOS[i % 4]);
                let t = Tabela::nova(&cs, sequencia);
                let esperado = direto(&cs, sequencia, &c, 7, 1010);
                assert_eq!(filtrar(&t, &c, 7, 1010, 3), esperado, "{n} {sequencia}");
                let mut v = Vec::new();
                simples(&t, &c, 7, 1010, &mut v);
                assert_eq!(v, esperado, "sem AVX2: {n} {sequencia}");
            }
        }
    }
}
